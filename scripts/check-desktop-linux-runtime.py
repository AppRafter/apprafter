#!/usr/bin/env python3
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
"""Desktop runtime ABI diagnostic (WI-636, parent WI-635).

A BUILD-TIME check, run after a build and before launching the app binary
(the Cargo workspace puts it at desktop/target/release/apprafter-desktop):

    nix develop .#desktop          # the ONLY launch environment that works
    python3 scripts/check-desktop-linux-runtime.py \
        desktop/target/release/apprafter-desktop --library-path="$LD_LIBRARY_PATH"

Without --library-path the tool performs a BARE-LAUNCH check (the binary's
default resolution only); it then does NOT validate the desktop shell's
launch environment and never claims to.

WHAT IT DOES — public ELF metadata only
---------------------------------------
  * `readelf -l -d -V` on the named binary: PT_INTERP, DT_NEEDED/RUNPATH,
    and the `.gnu.version_r` symbol-version requirements;
  * the binary's OWN interpreter as `<PT_INTERP> --list <target>`, passing
    the given --library-path through as `--library-path`. This maps and
    resolves dependencies WITHOUT transferring control (no main, no
    init_array, no PAM constructors). Exit status alone proves nothing —
    loaders can exit 0 while printing `version X not found` — so printed
    diagnostics, empty listings, spawn/timeout failures and nonzero exits
    without recognizable diagnostics are ALL treated as failures;
  * the APP's listing defines the resident provider map (soname -> the copy
    the app process would load, including the direct loader line). PAM
    module listings run with EXACTLY the same explicit launch library path
    as the app — deliberately NOT a dlopen search-order emulation. Every
    requirement of the module AND of every library the module listing
    loads is compared against the RESIDENT provider when the app loads
    that soname; a foreign resolution for an app-resident soname is a
    FAIL, and an exact version unmet by the resident provider is a FAIL
    even when the standalone listing picked a newer library with no error;
  * version comparison is EXACT definition membership (ELF binds symbol
    versions by exact name). Numeric maxima are diagnostics in the
    message only, never proof that an absent definition exists;
  * PAM discovery by default reads the app's auth stack — the FIRST
    existing service among common-auth, system-auth, login with /etc/pam.d
    priority over /usr/lib/pam.d — auth rows only, expanding
    @include/substack, marking malformed auth rows and unreadable includes
    as inconclusive. --pam-module PATH gives exact, honestly bounded
    coverage instead.

TOOL RESOLUTION AND ENVIRONMENT
-------------------------------
The only environment read is the caller's PATH, used (shutil.which) to
turn `--readelf` into an absolute path BEFORE children run. Children get a
fixed minimal env (PATH=/usr/bin:/bin, LC_ALL=C): no inherited variables,
no fake-success mode of any kind.

WHAT IT NEVER DOES
------------------
Executes the app, a PAM module, or `ldd`; calls pam_start/authenticate or
touches credentials/NSS/shadow/D-Bus; scans the store or private state.

VERDICTS: exit 0 PASS (everything evaluated and exactly satisfied),
exit 1 FAIL (missing/unresolved library or module, resident-provider
conflict, loader failure, unmet exact version), exit 3 INCONCLUSIVE
(anything unevaluable — never a pass), exit 2 usage.

SCOPE (printed with every report): static loader/ELF metadata only; real
authentication is NOT tested and a pass says nothing about a real unlock.

Unit tests (pure, mocked subprocess results, owned fixtures):
    python3 -I -B scripts/test-desktop-linux-runtime.py
"""

from __future__ import annotations

import argparse
import dataclasses
import json
import os
import re
import shutil
import subprocess
import sys
import typing

DEFAULT_PAM_SERVICES = ("common-auth", "system-auth", "login")
DEFAULT_PAM_STACK_DIRS = ("/etc/pam.d", "/usr/lib/pam.d")

# Search order for bare PAM module names (existence checks only).
PAM_MODULE_DIRS = (
    "/run/current-system/sw/lib/security",
    "/usr/lib/x86_64-linux-gnu/security",
    "/lib/x86_64-linux-gnu/security",
    "/usr/lib64/security",
    "/lib64/security",
    "/usr/lib/security",
    "/lib/security",
)

# Fixed child environment: nothing inherited, stable C-locale diagnostics.
SAFE_ENV = {"PATH": "/usr/bin:/bin", "LC_ALL": "C"}

SUBPROCESS_TIMEOUT_SECONDS = 120
MAX_INCLUDE_DEPTH = 5

EXIT_CODES = {"pass": 0, "fail": 1, "inconclusive": 3}

SCOPE_NOTE = (
    "Static ELF/loader ABI metadata only: nothing is executed (no app, no "
    "PAM module, no constructor) and PAM, authentication and credentials are "
    "never touched. A pass means the app's DT_NEEDED dependencies were "
    "resolved by the listing, and every exact symbol version required by the "
    "app, its PAM modules and the module dependencies the loader listed is "
    "defined by the provider the APP process already loads (the resident "
    "provider map). This is deliberately conservative: module listings run "
    "with the same explicit launch library path as the app, not a dlopen "
    "search-order emulation. It is NOT an authentication test and says "
    "nothing about whether a real unlock will succeed."
)

BARE_LAUNCH_NOTE = (
    "bare launch (no --library-path): checked the binary's default "
    "resolution only - this did NOT validate the desktop shell's launch "
    "environment; rerun with --library-path=\"$LD_LIBRARY_PATH\" from "
    "`nix develop .#desktop` for that"
)


class RunResult(typing.NamedTuple):
    argv: tuple
    returncode: typing.Optional[int]
    stdout: str
    stderr: str
    error: typing.Optional[str]


# ---------------------------------------------------------------------------
# Version primitives (pure)
# ---------------------------------------------------------------------------


def parse_version(text):
    """'2.42' -> (2, 42); non-numeric -> None."""
    if not text:
        return None
    parts = []
    for piece in text.strip().split("."):
        if not piece.isdigit():
            return None
        parts.append(int(piece))
    return tuple(parts)


def split_symbol_version(token):
    """'GLIBC_2.42' -> ('GLIBC', (2, 42)); 'GLIBC_PRIVATE' -> ('GLIBC', None)."""
    if "_" not in token:
        return (token, None)
    prefix, _, rest = token.partition("_")
    return (prefix, parse_version(rest))


def compare_versions(a, b):
    """Numeric, per-component; missing components count as 0. Diagnostic only."""
    width = max(len(a), len(b))
    pa = tuple(a) + (0,) * (width - len(a))
    pb = tuple(b) + (0,) * (width - len(b))
    return (pa > pb) - (pa < pb)


def version_satisfied(required_token, provided_tokens):
    """True iff the provider defines the EXACT required version token.

    ELF symbol versioning binds by exact version name: a provider defining
    only GLIBC_2.44 does NOT satisfy a GLIBC_2.43 requirement, no matter
    what numeric comparison suggests (numeric maxima are for messages).
    Tokens that cannot be interpreted (e.g. an unexpected nonnumeric
    requirement absent from the definitions) return None — the caller must
    never convert that into a pass.
    """
    if required_token in provided_tokens:
        return True
    _prefix, required = split_symbol_version(required_token)
    if required is None:
        return None
    return False


def max_token_of_prefix(required_token, provided_tokens):
    """Highest provided token with the same prefix — for failure messages."""
    prefix, _ = split_symbol_version(required_token)
    best_token, best_ver = None, None
    for token in provided_tokens:
        tok_prefix, ver = split_symbol_version(token)
        if tok_prefix != prefix or ver is None:
            continue
        if best_ver is None or compare_versions(ver, best_ver) > 0:
            best_token, best_ver = token, ver
    return best_token


# ---------------------------------------------------------------------------
# Output parsers (pure)
# ---------------------------------------------------------------------------

_INTERP_RE = re.compile(r"Requesting program interpreter:\s*([^\]]+)\]")
_NEEDED_RE = re.compile(r"\(NEEDED\)\s+Shared library:\s*\[(.*?)\]")
_RUNPATH_RE = re.compile(r"\((?:RUNPATH|RPATH)\)\s+Library (?:runpath|rpath):\s*\[(.*?)\]")
_DEF_NAME_RE = re.compile(r"\bName:\s*(\S+)")
_BARE_DEF_RE = re.compile(r"^\s*0x[0-9a-fA-F]+\s+0x[0-9a-fA-F]+\s+(\S+)\s*$")
_LOADER_DIRECT_RE = re.compile(r"^(/\S+|[\w.+-]+\.so[\w.]*)\s+\(0x[0-9a-fA-F]+\)\s*$")
_VERSION_NOT_FOUND_RE = re.compile(r"version `([^']+)' not found \(required by ([^)]+)\)")
_LOADER_ERROR_MARKERS = (
    "cannot open shared object file",
    "relocation error",
    "symbol lookup error",
    "error while loading shared libraries",
)


def parse_program_interpreter(text):
    match = _INTERP_RE.search(text)
    return match.group(1).strip() if match else None


def parse_dynamic(text):
    return _NEEDED_RE.findall(text), _RUNPATH_RE.findall(text)


def parse_version_needs(text):
    """readelf -V -> [(provider_soname, required_token), ...]. The ELF names
    the provider itself; nothing is guessed from file names. Real binutils
    headers are matched for both singular and plural forms."""
    requirements = []
    current_file = None
    in_needs = False
    for line in text.splitlines():
        if "Version need" in line:
            in_needs = True
            continue
        if in_needs and "Version definition" in line:
            break
        if not in_needs:
            continue
        match = re.search(r"\bFile:\s*(\S+)", line)
        if match:
            current_file = match.group(1)
            continue
        match = re.search(r"\bName:\s*(\S+)", line)
        if match and current_file:
            requirements.append((current_file, match.group(1)))
    return requirements


def parse_version_definitions(text):
    """readelf -V of a PROVIDER -> set of exact version-definition tokens.

    Real GNU readelf prints the SINGULAR header ('Version definition
    section'); older builds printed the plural. Both are matched, in either
    section order. Every exact Name token inside .gnu.version_d is
    collected — GLIBC_PRIVATE, GLIBC_ABI_DT_RELR, LIBPAM_MODUTIL_1.3.2,
    GPG_ERROR_1.0, ... — deliberately WITHOUT a numeric-shape restriction;
    only the BASE row (whose Name is the soname, flagged BASE) is skipped.
    Unsupported shapes stay unknown downstream, never a default pass.
    """
    tokens = set()
    in_defs = False
    for line in text.splitlines():
        if "Version definition" in line:
            in_defs = True
            continue
        if in_defs and "Version need" in line:
            break
        if not in_defs:
            continue
        if line.strip().startswith(("Addr:", "Offset:")):
            continue
        match = _DEF_NAME_RE.search(line)
        if match:
            if "Flags: BASE" not in line:
                tokens.add(match.group(1))
            continue
        match = _BARE_DEF_RE.match(line)
        if match:
            tokens.add(match.group(1))
    return tokens


def parse_loader_list(stdout, stderr=""):
    """Interpreter --list output. The exit status is deliberately not an
    input here; callers treat run anomalies separately as failures."""
    resolved, missing, direct = {}, [], []
    for raw in stdout.splitlines():
        line = raw.strip()
        if not line:
            continue
        if "=>" in line:
            soname, _, rhs = line.partition("=>")
            soname, rhs = soname.strip(), rhs.strip()
            if not rhs or rhs.startswith("not found"):
                missing.append(soname)
            else:
                resolved[soname] = rhs.split()[0]
            continue
        match = _LOADER_DIRECT_RE.match(line)
        if match and match.group(1).startswith("/"):
            direct.append(match.group(1))
    version_errors, seen = [], set()
    for stream in (stderr, stdout):
        for match in _VERSION_NOT_FOUND_RE.finditer(stream or ""):
            key = (match.group(1), match.group(2))
            if key not in seen:
                seen.add(key)
                version_errors.append({"version": key[0], "required_by": key[1]})
    other_errors = []
    for raw in stderr.splitlines():
        line = raw.strip()
        if line and "not found (required by" not in line:
            if any(marker in line for marker in _LOADER_ERROR_MARKERS):
                other_errors.append(line)
    return {
        "resolved": resolved,
        "missing": missing,
        "direct": direct,
        "version_errors": version_errors,
        "other_errors": other_errors,
    }


_PAM_TYPES = ("auth", "account", "session", "password")


def parse_pam_stack(text, source="stack", row_types=_PAM_TYPES):
    """PAM stack text -> ordered entries: 'module', 'include' (@include or
    substack), or 'malformed' (a typed row with no usable control/module,
    or an unreadable include added by the expander). Rows whose type is not
    in row_types are skipped (the app runs only auth; account/session rows
    are out of scope)."""
    entries = []
    for lineno, raw in enumerate(text.splitlines(), start=1):
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        fields = line.split()
        if fields[0] == "@include":
            if len(fields) >= 2:
                entries.append({"kind": "include", "target": fields[1],
                                "line": lineno, "source": source})
            else:
                entries.append({"kind": "malformed", "line": lineno, "source": source,
                                "detail": "@include without a target"})
            continue
        if fields[0].lstrip("-") not in row_types:
            if not (len(fields) >= 2 and fields[1].lstrip("-") in row_types):
                continue
            fields = fields[1:]  # tolerate a standalone "-" marker column
        rest = fields[1:]
        if rest and rest[0] == "substack":
            if len(rest) >= 2:
                entries.append({"kind": "include", "target": rest[1],
                                "line": lineno, "source": source})
            else:
                entries.append({"kind": "malformed", "line": lineno, "source": source,
                                "detail": "substack without a target"})
            continue
        if rest and rest[0].startswith("["):
            while rest and "]" not in rest[0]:
                rest.pop(0)
            if rest:
                rest.pop(0)
        elif rest:
            rest.pop(0)
        if not rest:
            entries.append({"kind": "malformed", "line": lineno, "source": source,
                            "detail": "typed row without a module"})
            continue
        entries.append({"kind": "module", "module": rest[0], "line": lineno, "source": source})
    return entries


def resolve_pam_module(name, host, dirs=None):
    dirs = PAM_MODULE_DIRS if dirs is None else dirs
    if "/" in name:
        return name if host.is_file(name) else None
    for directory in dirs:
        candidate = os.path.join(directory, name)
        if host.is_file(candidate):
            return candidate
    return None


# ---------------------------------------------------------------------------
# Machine access (the only system touchpoint; duck-typed in tests)
# ---------------------------------------------------------------------------


class Host:
    def run(self, argv):
        argv = list(argv)
        try:
            proc = subprocess.run(
                argv, env=SAFE_ENV, capture_output=True, text=True,
                timeout=SUBPROCESS_TIMEOUT_SECONDS, check=False, shell=False,
            )
            return RunResult(tuple(argv), proc.returncode, proc.stdout, proc.stderr, None)
        except (OSError, subprocess.SubprocessError) as exc:
            return RunResult(tuple(argv), None, "", "", "{}: {}".format(type(exc).__name__, exc))

    def read_text(self, path):
        try:
            with open(path, "r", encoding="utf-8", errors="replace") as handle:
                return handle.read()
        except OSError:
            return None

    def is_file(self, path):
        try:
            return os.path.isfile(path)
        except OSError:
            return False

    def realpath(self, path):
        try:
            return os.path.realpath(path)
        except OSError:
            return path


@dataclasses.dataclass
class Options:
    app: str
    readelf: str = "readelf"
    library_path: str = ""          # the intended launch shell's LD path; "" = bare check
    skip_loader_list: bool = False
    pam_modules: tuple = ()
    pam_stack: typing.Optional[str] = None
    no_pam_stack: bool = False
    pam_module_dirs: tuple = PAM_MODULE_DIRS


# ---------------------------------------------------------------------------
# Check pipeline
# ---------------------------------------------------------------------------


def _tail(text, limit=200):
    text = (text or "").strip()
    return text[-limit:] if text else "(no stderr)"


def _run_loader_list(host, interp, target, library_path):
    """Loader --list for one target. Returns (RunResult, parsed, problems);
    problems are (kind, message) FAILs: spawn/timeout, empty listing, or a
    nonzero exit with no recognizable diagnostics."""
    argv = [interp]
    if library_path:
        argv += ["--library-path", library_path]
    argv += ["--list", target]
    listing = host.run(argv)
    parsed = parse_loader_list(listing.stdout, listing.stderr)
    problems = []
    if listing.error:
        problems.append(("spawn", "loader could not be run for {}: {}".format(target, listing.error)))
    elif not listing.stdout.strip():
        problems.append(("empty", "loader produced no listing for {}".format(target)))
    if listing.returncode not in (0, None):
        if not (parsed["version_errors"] or parsed["other_errors"] or parsed["missing"]):
            problems.append(("exit", "loader exited {} for {} without recognizable diagnostics".format(
                listing.returncode, target)))
    return listing, parsed, problems


def _harvest_loader_errors(parsed, add, prefix):
    for item in parsed["version_errors"]:
        add("{}-version-error".format(prefix), "fail",
            "loader: version `{}' not found (required by {})".format(item["version"], item["required_by"]))
    for lib in parsed["missing"]:
        add("{}-missing-library".format(prefix), "fail", "loader could not resolve {}".format(lib))
    for message in parsed["other_errors"]:
        add("{}-loader-error".format(prefix), "fail", message)


def _provider_defs(host, readelf, path, cache):
    if path not in cache:
        result = host.run([readelf, "-V", path])
        cache[path] = None if (result.error or result.returncode != 0) \
            else parse_version_definitions(result.stdout)
    return cache[path]


def _needs_of_path(host, readelf, path, cache):
    if path not in cache:
        result = host.run([readelf, "-V", path])
        cache[path] = None if (result.error or result.returncode != 0) \
            else parse_version_needs(result.stdout)
    return cache[path]


def _check_requirements(host, readelf, resident_map, listing_map, listing_missing,
                        requirements, add, prefix, seen, defs_cache):
    """Compare requirements against providers, RESIDENT map first: when the
    app already loads a soname, that in-process copy is the only provider
    that matters, whatever a standalone listing resolved."""
    for soname, token in requirements:
        key = (soname, token)
        if key in seen:
            continue
        seen.add(key)
        name = "{}-needs-{}-{}".format(prefix, soname, token)
        provider = resident_map.get(soname) or listing_map.get(soname)
        if provider is None:
            if soname in listing_missing:
                add(name, "fail", "provider {} was not resolved by the loader".format(soname))
            else:
                add(name, "unknown", "no provider seen for {}; cannot verify {}".format(soname, token))
            continue
        defs = _provider_defs(host, readelf, provider, defs_cache)
        if defs is None:
            add(name, "unknown", "could not read version definitions of {}".format(provider))
            continue
        satisfied = version_satisfied(token, defs)
        if satisfied is True:
            detail = "{} defines {}".format(provider, token)
            if token.endswith("PRIVATE"):
                detail += " (private ABI version: metadata match only)"
            add(name, "pass", detail)
        elif satisfied is False:
            add(name, "fail",
                "{} requires {} which {} does not define (diagnostic: provides at most {})".format(
                    prefix, token, provider, max_token_of_prefix(token, defs) or "no same-family version"))
        else:
            add(name, "unknown",
                "symbol version {} could not be interpreted against definitions {}".format(
                    token, sorted(defs)))


def _provider_view(parsed):
    """Resolution map extended with direct-loaded absolute files: the loader
    itself prints as a bare absolute line (parsed['direct'], which stays),
    yet libc's version needs NAME it (ld-linux-x86-64.so.2 / GLIBC_PRIVATE),
    so its basename must be a provider for exact checks."""
    view = dict(parsed["resolved"])
    for path in parsed["direct"]:
        view.setdefault(os.path.basename(path), path)
    return view


def _evaluate_app(host, options, add):
    """Metadata + loader listing for the app. Returns (interp, resident_map);
    the map is the RESIDENT provider view (sonames PLUS the direct loader)
    module checks must use, or None when no credible gnu-desktop provider
    map could be built."""
    result = host.run([options.readelf, "-l", "-d", "-V", options.app])
    if result.error or result.returncode != 0:
        add("app-metadata", "unknown", "readelf -l -d -V failed on {}: {}".format(
            options.app, result.error or _tail(result.stderr)))
        return None, None
    interp = parse_program_interpreter(result.stdout)
    needed, runpaths = parse_dynamic(result.stdout)
    requirements = parse_version_needs(result.stdout)
    add("app-interpreter", "pass" if interp else "unknown",
        interp or "no PT_INTERP found (statically linked binary?)")
    add("app-dynamic", "pass", "NEEDED: {}; RUNPATH: {}".format(
        ", ".join(needed) or "(none)", ", ".join(runpaths) or "(none)"))
    if interp is None:
        if requirements:
            add("app-requirements", "unknown",
                "{} versioned requirement(s) cannot be resolved without an interpreter".format(
                    len(requirements)))
        return None, None
    if options.skip_loader_list:
        for soname, token in requirements:
            add("app-needs-{}-{}".format(soname, token), "unknown",
                "loader listing skipped (--skip-loader-list); cannot verify {}".format(token))
        return interp, None
    _listing, parsed, problems = _run_loader_list(
        host, interp, options.app, options.library_path)
    for kind, message in problems:
        add("app-loader-" + kind, "fail", message)
    _harvest_loader_errors(parsed, add, "app")
    resident_map = _provider_view(parsed)
    selected_libc = next(
        (soname for soname in sorted(resident_map) if soname.startswith("libc.so.")), None)
    if selected_libc is None:
        # Nonempty but uncredible listing (no selected libc): a gnu desktop
        # check without the app's actual libc is not allowed to pass.
        add("app-selected-libc", "unknown",
            "no libc.so.* provider in the listing; without the app-selected libc "
            "there is no credible resident provider map")
        return interp, None
    for lib in needed:
        if lib not in resident_map:
            add("app-needed-unreported-" + lib, "unknown",
                "DT_NEEDED {} was not reported by the listing; its resolution is unverified".format(lib))
    _check_requirements(host, options.readelf, resident_map, parsed["resolved"],
                        parsed["missing"], requirements, add, "app", set(), {})
    return interp, resident_map


def _expand_pam_includes(host, stack_path, text, depth, row_types):
    expanded = []
    for entry in parse_pam_stack(text, source=stack_path, row_types=row_types):
        if entry["kind"] != "include":
            expanded.append(entry)
            continue
        if depth >= MAX_INCLUDE_DEPTH:
            entry["kind"] = "malformed"
            entry["detail"] = "include depth exceeded"
            expanded.append(entry)
            continue
        include_text = None
        include_path = None
        for directory in (os.path.dirname(stack_path),) + DEFAULT_PAM_STACK_DIRS:
            candidate = os.path.join(directory or ".", entry["target"])
            candidate_text = host.read_text(candidate)
            if candidate_text is not None:
                include_path, include_text = candidate, candidate_text
                break
        if include_text is None:
            expanded.append({"kind": "malformed", "line": entry["line"],
                             "source": entry["source"],
                             "detail": "included stack not readable: {}".format(entry["target"])})
            continue
        expanded.extend(_expand_pam_includes(host, include_path, include_text,
                                             depth + 1, row_types))
    return expanded


def _collect_pam_modules(host, options, add):
    """Auth stacks to evaluate. Returns ([(label, path_or_None)], stacks)."""
    if options.pam_modules:
        modules = []
        for path in options.pam_modules:
            label = os.path.basename(path)
            if host.is_file(path):
                modules.append((label, path))
            else:
                modules.append((label, None))
                add("pam-module-" + label, "fail", "explicit module not found: {}".format(path))
        return modules, ["explicit --pam-module"]
    if options.no_pam_stack:
        return [], []
    stacks = []
    if options.pam_stack:
        text = host.read_text(options.pam_stack)
        if text is None:
            add("pam-stack", "unknown",
                "PAM stack not readable: {} (pass --pam-stack or --pam-module)".format(
                    options.pam_stack))
            return [], [options.pam_stack]
        stacks.append((options.pam_stack, text))
    else:
        # Match the app's find_service exactly: the FIRST EXISTING service in
        # services order wins, /etc/pam.d having priority over the
        # /usr/lib/pam.d vendor copies. Only the winning stack's auth rows
        # (plus its includes) are audited — the app never runs the later
        # services, so their modules are out of scope.
        for service in DEFAULT_PAM_SERVICES:
            for directory in DEFAULT_PAM_STACK_DIRS:
                path = os.path.join(directory, service)
                text = host.read_text(path)
                if text is not None:
                    stacks.append((path, text))
                    break
            if stacks:
                break
        if not stacks:
            add("pam-stack", "unknown",
                "no default auth stack found ({} under {}); pass --pam-stack or --pam-module".format(
                    ", ".join(DEFAULT_PAM_SERVICES), ", ".join(DEFAULT_PAM_STACK_DIRS)))
            return [], []
    modules, seen = [], set()
    for stack_path, text in stacks:
        for entry in _expand_pam_includes(host, stack_path, text, 0, ("auth",)):
            if entry["kind"] in ("malformed", "missing-include"):
                add("pam-stack-row", "unknown", "{}:{} unusable auth row: {}".format(
                    entry["source"], entry["line"], entry.get("detail", entry["kind"])))
                continue
            name = entry["module"]
            if name in seen:
                continue
            seen.add(name)
            path = resolve_pam_module(name, host, options.pam_module_dirs)
            modules.append((name, path))
            if path is None:
                add("pam-module-" + name, "fail",
                    "module {} (from {}:{}) not found in any known module directory".format(
                        name, entry["source"], entry["line"]))
    return modules, [stack for stack, _text in stacks]


def _evaluate_pam_module(host, options, interp, resident_map, label, path, add,
                         defs_cache, needs_cache):
    """One resolved module, judged against the APP's resident providers.

    The module listing runs with EXACTLY the same explicit launch library
    path as the app — this checker deliberately does NOT emulate dlopen
    search-order subtleties by injecting resident directories (that could
    resolve a module-only soname to an old compatible copy the real dlopen
    would never pick). Whatever the listing resolves, requirement comparison
    ALWAYS prefers the resident provider map when the app loads that soname
    (canonical path equality, so a benign symlink is not "foreign"): a
    foreign resolution for an app-resident soname is a FAIL, and an exact
    version unmet by the resident provider is a FAIL even when the
    standalone listing picked a newer library and printed no error."""
    if path is None:
        return
    prefix = "pam-" + label
    module_requirements = _needs_of_path(host, options.readelf, path, needs_cache)
    if module_requirements is None:
        add(prefix + "-metadata", "unknown",
            "could not read version requirements of {}; its compatibility is unknown".format(path))
        return
    if not resident_map:
        # Without the app's provider map a standalone module listing would
        # resolve against the module's own paths — the original false-negative
        # trap — so nothing may be claimed from it, unversioned module or not.
        add(prefix + "-runtime", "unknown",
            "no app-resident provider map (empty, uncredible or skipped app "
            "listing); a standalone module listing cannot prove app compatibility")
        for soname, token in module_requirements:
            add("{}-needs-{}-{}".format(prefix, soname, token), "unknown",
                "unverifiable without the app-selected provider map")
        return
    _listing, parsed, problems = _run_loader_list(host, interp, path, options.library_path)
    for kind, message in problems:
        add(prefix + "-loader-" + kind, "fail", message)
    _harvest_loader_errors(parsed, add, prefix)
    module_view = _provider_view(parsed)
    for soname in sorted(parsed["resolved"]):
        listed = parsed["resolved"][soname]
        resident = resident_map.get(soname)
        if resident is not None and host.realpath(resident) != host.realpath(listed):
            add(prefix + "-resident-provider-" + soname, "fail",
                "module listing resolved {} to {}, but the app already loads {} for it: "
                "the resident copy wins in-process, so this listing does not represent "
                "the app's runtime".format(soname, listed, resident))
    seen = set()
    _check_requirements(host, options.readelf, resident_map, module_view,
                        parsed["missing"], module_requirements, add, prefix, seen, defs_cache)
    for soname in sorted(parsed["resolved"]):
        lib_requirements = _needs_of_path(host, options.readelf, parsed["resolved"][soname],
                                          needs_cache)
        if lib_requirements is None:
            add("{}-via-{}-metadata".format(prefix, soname), "unknown",
                "could not read version requirements of {}; treating its needs as unknown".format(
                    parsed["resolved"][soname]))
            continue
        _check_requirements(host, options.readelf, resident_map, module_view,
                            parsed["missing"], lib_requirements, add,
                            prefix + "-via-" + soname, seen, defs_cache)
    for listed in parsed["direct"]:
        lib_requirements = _needs_of_path(host, options.readelf, listed, needs_cache)
        if lib_requirements is None:
            add("{}-via-direct-metadata".format(prefix), "unknown",
                "could not read version requirements of {}; treating its needs as unknown".format(
                    listed))
            continue
        _check_requirements(host, options.readelf, resident_map, module_view,
                            parsed["missing"], lib_requirements, add,
                            prefix + "-via-direct", seen, defs_cache)


def check_runtime(host, options):
    checks = []

    def add(name, status, detail):
        checks.append({"name": name, "status": status, "detail": detail})

    interp, resident_map = _evaluate_app(host, options, add)
    modules, stacks = _collect_pam_modules(host, options, add)
    seen_defs = {}
    seen_needs = {}
    for label, path in modules:
        _evaluate_pam_module(host, options, interp, resident_map or {}, label, path, add,
                             seen_defs, seen_needs)
    statuses = [check["status"] for check in checks]
    verdict = "fail" if "fail" in statuses else \
        "inconclusive" if "unknown" in statuses else "pass"
    return {
        "app": options.app,
        "interpreter": interp,
        "launch_mode": "explicit --library-path" if options.library_path else BARE_LAUNCH_NOTE,
        "verdict": verdict,
        "checks": checks,
        "pam_stacks": stacks,
        "pam_modules": [label for label, _path in modules],
        "scope": SCOPE_NOTE,
    }


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def _print_report(report):
    print("Desktop runtime ABI check (build-time diagnostic, WI-636)")
    print("app:         {}".format(report["app"]))
    print("interpreter: {}".format(report["interpreter"] or "(none)"))
    print("launch:      {}".format(report["launch_mode"]))
    print("pam stacks:  {}".format(", ".join(report["pam_stacks"]) or "(none)"))
    print("verdict:     {}".format(report["verdict"].upper()))
    print()
    for check in report["checks"]:
        print("  [{:>4}] {}".format(check["status"], check["name"]))
        print("         {}".format(check["detail"]))
    print()
    print(report["scope"])


def resolve_tool(reference):
    """Absolute path for a tool, resolved with the CALLER's PATH before the
    child's minimal env applies (tools only — no other environment is read).
    An explicit existing path passes through unchanged."""
    if os.path.sep in reference:
        return reference if os.path.isfile(reference) else None
    return shutil.which(reference)


def build_parser():
    return argparse.ArgumentParser(
        prog="check-desktop-linux-runtime.py",
        description=(
            "Compare the exact GLIBC symbol versions the app binary, its PAM "
            "modules and their loader-listed dependencies REQUIRE against the "
            "definitions of the providers the APP process would use. Static "
            "public ELF metadata only: never runs the app, a PAM module or "
            "ldd; never touches authentication."
        ),
        epilog="Exit codes: 0 pass, 1 fail, 3 inconclusive, 2 usage. Run from "
               "`nix develop .#desktop` with --library-path=\"$LD_LIBRARY_PATH\".")


def main(argv=None):
    parser = build_parser()
    parser.add_argument("app", help="built binary, e.g. desktop/target/release/apprafter-desktop")
    parser.add_argument("--readelf", default="readelf",
                        help="readelf to use (default: resolved on the caller's PATH)")
    parser.add_argument("--library-path", default="", metavar="PATH",
                        help="the launch shell's library path (e.g. $LD_LIBRARY_PATH from "
                             "`nix develop .#desktop`); empty means a bare-launch check only")
    parser.add_argument("--skip-loader-list", action="store_true",
                        help="metadata only; everything the listing would decide stays inconclusive")
    parser.add_argument("--pam-module", action="append", default=None, metavar="PATH",
                        help="exact PAM module ELF to check (repeatable; replaces stack discovery)")
    parser.add_argument("--pam-stack", default=None, metavar="PATH",
                        help="auth stack file instead of the default %s under %s" % (
                            ", ".join(DEFAULT_PAM_SERVICES), ", ".join(DEFAULT_PAM_STACK_DIRS)))
    parser.add_argument("--no-pam-stack", action="store_true", help="app binary only, no PAM")
    parser.add_argument("--json", action="store_true", help="print the report as JSON")
    args = parser.parse_args(argv)

    readelf = resolve_tool(args.readelf)
    if readelf is None:
        print("check-desktop-linux-runtime: readelf not found (looked for {!r} on the caller's "
              "PATH); install binutils or pass --readelf /absolute/path".format(args.readelf),
              file=sys.stderr)
        return EXIT_CODES["inconclusive"]

    host = Host()
    if not host.is_file(args.app):
        parser.error("app binary not found: {}".format(args.app))

    options = Options(
        app=args.app,
        readelf=readelf,
        library_path=args.library_path,
        skip_loader_list=args.skip_loader_list,
        pam_modules=tuple(args.pam_module or ()),
        pam_stack=args.pam_stack,
        no_pam_stack=args.no_pam_stack,
    )
    report = check_runtime(host, options)
    if args.json:
        print(json.dumps(report, indent=2, sort_keys=True))
    else:
        _print_report(report)
    return EXIT_CODES.get(report["verdict"], 3)


if __name__ == "__main__":
    sys.exit(main())
