#!/usr/bin/env python3
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
"""Pure unit tests for check-desktop-linux-runtime.py (WI-636).

The module file is hyphenated, so it is loaded by explicit file location —
registered in sys.modules BEFORE exec_module because the module defines
dataclasses at import time. Every test drives the checker through FakeHost:
subprocess results are owned fixtures, nothing on this system is ever
spawned or read. Run:

    python3 -I -B scripts/test-desktop-linux-runtime.py

Regressions pinned here (WI-635/WI-636 findings):
  * app runtime glibc 2.42 vs host pam_unix needing GLIBC_2.43;
  * loader printing `version ... not found` while exiting 0;
  * a module listing that resolves the module's OWN newer libc while the
    app is resident on an older one — no loader error, yet MUST fail;
  * transitive requirement (module-listed libcrypt needing GLIBC_2.43)
    failing against the app's resident libc although the module itself
    needs only old symbols;
  * exact version-definition membership (2.43 is NOT satisfied by 2.44);
  * loader spawn/timeout/empty/nonzero-without-diagnostics failures.
"""

import importlib.util
import os
import sys
import unittest

_SCRIPT = os.path.join(
    os.path.dirname(os.path.abspath(__file__)), "check-desktop-linux-runtime.py"
)
_spec = importlib.util.spec_from_file_location("check_desktop_linux_runtime", _SCRIPT)
chk = importlib.util.module_from_spec(_spec)
sys.modules[_spec.name] = chk  # required before exec_module: module uses dataclasses
_spec.loader.exec_module(chk)

# --- fixture world (never touched on disk; paths are just strings) ----------

APP = "/fake/build/apprafter-desktop"
LP = "/fake/desktop/lib"  # the launch shell's library path (app AND module)
OLD_LD = "/fake/runtime-2.42/ld-linux-x86-64.so.2"
OLD_LIBC = "/fake/runtime-2.42/lib/libc.so.6"
HOST_LD = "/fake/host/lib/ld-linux-x86-64.so.2"
HOST_LIBC = "/fake/host/lib/libc.so.6"
HOST_CRYPT = "/fake/host/lib/libcrypt.so.1"
PAM_UNIX = "/fake/host/lib/security/pam_unix.so"

APP_META_OLD = """Elf file type is EXEC (Executable file)
Program Headers:
  INTERP         0x0000000000000318 0x0000000000000318
      [Requesting program interpreter: {ld}]
Dynamic section at offset 0x3000 contains 2 entries:
 0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]
 0x000000000000001d (RUNPATH)            Library runpath: [/fake/runtime-2.42/lib]
Version needs section '.gnu.version_r' contains 1 entries:
  000000: Version: 1  File: libc.so.6  Cnt: 1
  0x0010: Name: GLIBC_2.42  Flags: none  Version: 3
""".format(ld=OLD_LD)

APP_META_HOST = APP_META_OLD.replace(OLD_LD, HOST_LD).replace(
    "/fake/runtime-2.42/lib", "/fake/host/lib"
)

# A DT_NEEDED library the loader listing never reports: resolution unverified.
APP_META_EXTRA = APP_META_OLD.replace(
    "Shared library: [libc.so.6]",
    "Shared library: [libextra.so.0]\n"
    " 0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]",
)

# REAL GNU readelf shape: SINGULAR header 'Version definition section',
# definitions BEFORE needs, BASE row skipped, nonnumeric ABI/PRIVATE tokens
# collected verbatim (GLIBC_ABI_DT_RELR, GLIBC_PRIVATE, ...).
HOST_LIBC_V = """Version definition section '.gnu.version_d' contains 47 entries:
 Addr: 0x0000000000000000  Offset: 0x162000  Link: 5 (.dynstr)
  000000: Rev: 1  Flags: BASE  Index: 1  Cnt: 1  Name: libc.so.6
  0x001c: Rev: 1  Flags: none  Index: 2  Cnt: 1  Name: GLIBC_2.2.5
  0x0038: Rev: 1  Flags: none  Index: 3  Cnt: 1  Name: GLIBC_2.42
  0x0054: Rev: 1  Flags: none  Index: 4  Cnt: 1  Name: GLIBC_2.43
  0x0070: Rev: 1  Flags: none  Index: 5  Cnt: 1  Name: GLIBC_2.44
  0x008c: Rev: 1  Flags: none  Index: 6  Cnt: 1  Name: GLIBC_PRIVATE
  0x00a8: Rev: 1  Flags: none  Index: 7  Cnt: 1  Name: GLIBC_ABI_DT_RELR
Version needs section '.gnu.version_r' contains 1 entries:
  000000: Version: 1  File: ld-linux-x86-64.so.2  Cnt: 1
  0x0010: Name: GLIBC_PRIVATE  Flags: none  Version: 7
"""

# The loader itself defines the private ABI its libc requires of it.
LOADER_DEFS = """Version definition section '.gnu.version_d' contains 12 entries:
  000000: Rev: 1  Flags: BASE  Index: 1  Cnt: 1  Name: ld-linux-x86-64.so.2
  0x001c: Rev: 1  Flags: none  Index: 2  Cnt: 1  Name: GLIBC_PRIVATE
"""

DEFS_OLD = """Version definitions section '.gnu.version_d' contains 3 entries:
  000000: Rev: 1  Flags: BASE  Index: 1  Cnt: 1  Name: libc.so.6
  0x001c: Rev: 1  Flags: none  Index: 2  Cnt: 1  Name: GLIBC_2.2.5
  0x0038: Rev: 1  Flags: none  Index: 3  Cnt: 1  Name: GLIBC_2.42
"""

DEFS_HOST = """Version definitions section '.gnu.version_d' contains 4 entries:
  000000: Rev: 1  Flags: BASE  Index: 1  Cnt: 1  Name: libc.so.6
  0x001c: Rev: 1  Flags: none  Index: 2  Cnt: 1  Name: GLIBC_2.42
  0x0038: Rev: 1  Flags: none  Index: 3  Cnt: 1  Name: GLIBC_2.43
  0x0054: Rev: 1  Flags: none  Index: 4  Cnt: 1  Name: GLIBC_2.44
"""

CRYPT_DEFS = """Version definitions section '.gnu.version_d' contains 2 entries:
  000000: Rev: 1  Flags: BASE  Index: 1  Cnt: 1  Name: libcrypt.so.1
  0x001c: Rev: 1  Flags: none  Index: 2  Cnt: 1  Name: GLIBC_2.2.5
"""

# The transitive trap: libcrypt itself defines only old versions but its
# version NEEDS include GLIBC_2.43 from libc.
CRYPT_V_TRANSITIVE = CRYPT_DEFS + """Version needs section '.gnu.version_r' contains 1 entries:
  000000: Version: 1  File: libc.so.6  Cnt: 1
  0x0010: Name: GLIBC_2.43  Flags: none  Version: 3
"""

PAM_UNIX_V = """Version needs section '.gnu.version_r' contains 2 entries:
  000000: Version: 1  File: libc.so.6  Cnt: 2
  0x0010: Name: GLIBC_2.42  Flags: none  Version: 3
  0x0020: Name: GLIBC_2.43  Flags: none  Version: 4
  000100: Version: 1  File: libcrypt.so.1  Cnt: 1
  0x0110: Name: GLIBC_2.2.5  Flags: none  Version: 5
"""

# The module itself needs only old symbols; the trap hides in its deps.
PAM_UNIX_OLDONLY_V = """Version needs section '.gnu.version_r' contains 2 entries:
  000000: Version: 1  File: libc.so.6  Cnt: 1
  0x0010: Name: GLIBC_2.2.5  Flags: none  Version: 3
  000100: Version: 1  File: libcrypt.so.1  Cnt: 1
  0x0110: Name: GLIBC_2.2.5  Flags: none  Version: 4
"""

# A module carrying no version requirements at all.
PAM_UNIX_UNVERSIONED = """Version definitions section '.gnu.version_d' contains 1 entries:
  000000: Rev: 1  Flags: BASE  Index: 1  Cnt: 1  Name: pam_unix.so
"""

APP_LIST_OLD = (
    "\tlinux-vdso.1 (0x00007ffd2e3a9000)\n"
    "\tlibc.so.6 => {libc} (0x00007f1a2bc00000)\n"
    "\t{ld} (0x00007f1a2c400000)\n"
).format(libc=OLD_LIBC, ld=OLD_LD)

APP_LIST_HOST = APP_LIST_OLD.replace(OLD_LIBC, HOST_LIBC).replace(OLD_LD, HOST_LD)

# Module listing that stays coherent with the app's resident libc.
PAM_LIST_OLD_OUT = (
    "\tlibcrypt.so.1 => {crypt} (0x00007f1a2b800000)\n"
    "\tlibc.so.6 => {libc} (0x00007f1a2bc00000)\n"
).format(crypt=HOST_CRYPT, libc=OLD_LIBC)

PAM_LIST_OK_OUT = PAM_LIST_OLD_OUT.replace(OLD_LIBC, HOST_LIBC)

# THE false-negative trap: standalone listing picks the module's OWN newer
# libc and prints NO error at all.
PAM_LIST_FOREIGN_OUT = (
    "\tlibcrypt.so.1 => {crypt} (0x00007f1a2b800000)\n"
    "\tlibc.so.6 => {libc} (0x00007f1a2bc00000)\n"
).format(crypt=HOST_CRYPT, libc=HOST_LIBC)

PAM_LIST_VERSION_ERR = "{so}: version `GLIBC_2.43' not found (required by {so})\n".format(
    so=PAM_UNIX
)


def result(returncode=0, stdout="", stderr="", error=None):
    return chk.RunResult(("<fixture>",), returncode, stdout, stderr, error)


class FakeHost:
    """Strict, pure stand-in for chk.Host: any unexpected subprocess fails.
    realpath is injectable so symlink-canonical comparisons stay pure."""

    def __init__(self, responses=None, files=None, existing=(), realpath_map=None):
        self.responses = dict(responses or {})
        self.files = dict(files or {})
        self.existing = set(existing)
        self.existing.update(self.files)
        self.realpath_map = dict(realpath_map or {})
        self.log = []

    def run(self, argv):
        key = tuple(argv)
        self.log.append(key)
        if key not in self.responses:
            raise AssertionError("unexpected subprocess: {!r}".format(list(argv)))
        return self.responses[key]

    def read_text(self, path):
        return self.files.get(path)

    def is_file(self, path):
        return path in self.existing

    def realpath(self, path):
        return self.realpath_map.get(path, path)


def known_case_host(module_list=0):
    """WI-635 observed mismatch: app resident 2.42, module needs 2.43. The
    module listing is coherent (old libc) and STILL prints the error, exit 0."""
    return FakeHost({
        ("readelf", "-l", "-d", "-V", APP): result(0, APP_META_OLD),
        (OLD_LD, "--library-path", LP, "--list", APP): result(0, APP_LIST_OLD),
        ("readelf", "-V", PAM_UNIX): result(0, PAM_UNIX_V),
        (OLD_LD, "--library-path", LP, "--list", PAM_UNIX): result(
            module_list, PAM_LIST_OLD_OUT, PAM_LIST_VERSION_ERR),
        ("readelf", "-V", OLD_LIBC): result(0, DEFS_OLD),
        ("readelf", "-V", HOST_CRYPT): result(0, CRYPT_DEFS),
    }, existing={PAM_UNIX})


def trap_case_host():
    """App resident on OLD 2.42; the module's standalone listing resolves the
    module's OWN newer HOST libc and prints NO error. Must still FAIL. The
    host libc carries the real private needs on the loader, which the app's
    resident loader satisfies."""
    return FakeHost({
        ("readelf", "-l", "-d", "-V", APP): result(0, APP_META_OLD),
        (OLD_LD, "--library-path", LP, "--list", APP): result(0, APP_LIST_OLD),
        ("readelf", "-V", PAM_UNIX): result(0, PAM_UNIX_V),
        (OLD_LD, "--library-path", LP, "--list", PAM_UNIX): result(
            0, PAM_LIST_FOREIGN_OUT),
        ("readelf", "-V", OLD_LIBC): result(0, DEFS_OLD),
        ("readelf", "-V", HOST_CRYPT): result(0, CRYPT_DEFS),
        ("readelf", "-V", HOST_LIBC): result(0, HOST_LIBC_V),
        ("readelf", "-V", OLD_LD): result(0, LOADER_DEFS),
    }, existing={PAM_UNIX})


def transitive_case_host():
    """Module needs only old symbols, but its listed libcrypt needs
    GLIBC_2.43 from libc — must fail against the resident 2.42 libc."""
    return FakeHost({
        ("readelf", "-l", "-d", "-V", APP): result(0, APP_META_OLD),
        (OLD_LD, "--library-path", LP, "--list", APP): result(0, APP_LIST_OLD),
        ("readelf", "-V", PAM_UNIX): result(0, PAM_UNIX_OLDONLY_V),
        (OLD_LD, "--library-path", LP, "--list", PAM_UNIX): result(
            0, PAM_LIST_OLD_OUT),
        ("readelf", "-V", OLD_LIBC): result(0, DEFS_OLD),
        ("readelf", "-V", HOST_CRYPT): result(0, CRYPT_V_TRANSITIVE),
    }, existing={PAM_UNIX})


def compatible_host():
    """Same module requirements against the matching desktop shell world."""
    return FakeHost({
        ("readelf", "-l", "-d", "-V", APP): result(0, APP_META_HOST),
        (HOST_LD, "--library-path", LP, "--list", APP): result(0, APP_LIST_HOST),
        ("readelf", "-V", PAM_UNIX): result(0, PAM_UNIX_V),
        (HOST_LD, "--library-path", LP, "--list", PAM_UNIX): result(
            0, PAM_LIST_OK_OUT),
        ("readelf", "-V", HOST_LIBC): result(0, DEFS_HOST),
        ("readelf", "-V", HOST_CRYPT): result(0, CRYPT_DEFS),
    }, existing={PAM_UNIX})


def pam_options(**kwargs):
    kwargs.setdefault("app", APP)
    kwargs.setdefault("library_path", LP)
    kwargs.setdefault("pam_modules", (PAM_UNIX,))
    return chk.Options(**kwargs)


# ---------------------------------------------------------------------------
# Loading and version primitives
# ---------------------------------------------------------------------------


class ModuleLoadTest(unittest.TestCase):
    def test_hyphenated_module_loaded_by_file_location(self):
        self.assertEqual(_spec.name, "check_desktop_linux_runtime")
        self.assertTrue(hasattr(chk, "check_runtime"))
        self.assertIs(chk, sys.modules["check_desktop_linux_runtime"])


class VersionPrimitivesTest(unittest.TestCase):
    def test_two_nine_is_numerically_less_than_two_ten(self):
        self.assertEqual(chk.compare_versions((2, 9), (2, 10)), -1)
        self.assertEqual(chk.parse_version("2.10"), (2, 10))

    def test_exact_membership_required_for_version_satisfaction(self):
        # A provider defining only GLIBC_2.44 does NOT satisfy GLIBC_2.43:
        # numeric maxima are diagnostics, never proof absent versions exist.
        self.assertFalse(chk.version_satisfied("GLIBC_2.43", {"GLIBC_2.44"}))
        self.assertFalse(chk.version_satisfied("GLIBC_2.43", {"GLIBC_2.42", "GLIBC_2.44"}))
        self.assertTrue(chk.version_satisfied("GLIBC_2.43", {"GLIBC_2.43", "GLIBC_2.44"}))
        self.assertTrue(chk.version_satisfied("GLIBC_2.42", {"GLIBC_2.2.5", "GLIBC_2.42"}))

    def test_numeric_max_is_message_diagnostic_only(self):
        self.assertEqual(
            chk.max_token_of_prefix("GLIBC_2.43", {"GLIBC_2.2.5", "GLIBC_2.42"}),
            "GLIBC_2.42")

    def test_glibc_private_membership_and_unknown_absent(self):
        self.assertTrue(chk.version_satisfied("GLIBC_PRIVATE", {"GLIBC_PRIVATE"}))
        self.assertIsNone(chk.version_satisfied("GLIBC_PRIVATE", {"GLIBC_2.42"}))
        self.assertIsNone(chk.version_satisfied("GLIBC_FUTURE", {"GLIBC_2.42"}))

    def test_absent_family_is_a_fail_not_unknown(self):
        self.assertFalse(chk.version_satisfied("GLIBC_2.42", {"GLIBCXX_3.4.30"}))

    def test_parse_and_split_primitives(self):
        self.assertEqual(chk.split_symbol_version("CXXABI_1.3.13"), ("CXXABI", (1, 3, 13)))
        self.assertIsNone(chk.parse_version("2.x"))
        self.assertEqual(chk.compare_versions((2,), (2, 0)), 0)


# ---------------------------------------------------------------------------
# Parsers
# ---------------------------------------------------------------------------


class ReadelfParsersTest(unittest.TestCase):
    def test_program_interpreter(self):
        self.assertEqual(
            chk.parse_program_interpreter(
                "      [Requesting program interpreter: {}]".format(OLD_LD)),
            OLD_LD)
        self.assertIsNone(chk.parse_program_interpreter("no interp here"))

    def test_dynamic_needed_and_runpath(self):
        needed, runpaths = chk.parse_dynamic(
            " 0x1 (NEEDED)             Shared library: [libpam.so.0]\n"
            " 0x1d (RUNPATH)            Library runpath: [/fake/host/lib]\n"
            " 0xf (RPATH)              Library rpath: [/old]\n")
        self.assertEqual(needed, ["libpam.so.0"])
        self.assertEqual(runpaths, ["/fake/host/lib", "/old"])

    def test_version_needs_maps_provider_files(self):
        needs = chk.parse_version_needs(PAM_UNIX_V)
        self.assertIn(("libc.so.6", "GLIBC_2.43"), needs)
        self.assertIn(("libcrypt.so.1", "GLIBC_2.2.5"), needs)

    def test_version_needs_and_definitions_do_not_bleed(self):
        needs = chk.parse_version_needs(CRYPT_V_TRANSITIVE)
        self.assertEqual(needs, [("libc.so.6", "GLIBC_2.43")])
        defs = chk.parse_version_definitions(CRYPT_V_TRANSITIVE)
        self.assertEqual(defs, {"GLIBC_2.2.5"})

    def test_definitions_old_layout_bare_rows(self):
        text = ("Version definitions:\n"
                "1 0x01 0x0a85bdf0 libc.so.6\n"
                "\t0x00 0x06961d90 GLIBC_2.2.5\n")
        self.assertEqual(chk.parse_version_definitions(text), {"GLIBC_2.2.5"})

    def test_real_readelf_singular_header_and_real_section_order(self):
        # Literal real-output shape: SINGULAR 'Version definition section',
        # definitions BEFORE needs. Regresses the empty-provider-sets bug
        # that matched only the invented plural 'Version definitions'.
        self.assertEqual(
            chk.parse_version_definitions(HOST_LIBC_V),
            {"GLIBC_2.2.5", "GLIBC_2.42", "GLIBC_2.43", "GLIBC_2.44",
             "GLIBC_PRIVATE", "GLIBC_ABI_DT_RELR"})
        self.assertEqual(
            chk.parse_version_needs(HOST_LIBC_V),
            [("ld-linux-x86-64.so.2", "GLIBC_PRIVATE")])

    def test_nonnumeric_and_multiword_version_tokens_are_collected(self):
        # Version names are matched by exact identity, not a numeric family
        # shape: BASE soname rows are skipped by their flag, everything else
        # in .gnu.version_d is collected verbatim.
        text = (
            "Version definition section '.gnu.version_d' contains 6 entries:\n"
            "  000000: Rev: 1  Flags: BASE  Index: 1  Cnt: 1  Name: libpam.so.0\n"
            "  0x001c: Rev: 1  Flags: none  Index: 2  Cnt: 1  Name: LIBPAM_MODUTIL_1.3.2\n"
            "  0x0038: Rev: 1  Flags: none  Index: 3  Cnt: 1  Name: GPG_ERROR_1.0\n"
            "  0x0054: Rev: 1  Flags: none  Index: 4  Cnt: 1  Name: GLIBC_PRIVATE\n"
            "  0x0070: Rev: 1  Flags: none  Index: 5  Cnt: 1  Name: GLIBC_ABI_GNU2_TLS\n"
        )
        self.assertEqual(
            chk.parse_version_definitions(text),
            {"LIBPAM_MODUTIL_1.3.2", "GPG_ERROR_1.0", "GLIBC_PRIVATE",
             "GLIBC_ABI_GNU2_TLS"})


class LoaderListParsingTest(unittest.TestCase):
    def test_resolved_missing_and_direct(self):
        parsed = chk.parse_loader_list(APP_LIST_OLD)
        self.assertEqual(parsed["resolved"], {"libc.so.6": OLD_LIBC})
        self.assertEqual(parsed["direct"], [OLD_LD])

    def test_version_not_found_collected_and_deduped(self):
        parsed = chk.parse_loader_list(PAM_LIST_VERSION_ERR, PAM_LIST_VERSION_ERR)
        self.assertEqual(len(parsed["version_errors"]), 1)
        self.assertEqual(parsed["version_errors"][0]["version"], "GLIBC_2.43")

    def test_missing_library_and_foreign_resolution_are_both_visible(self):
        parsed = chk.parse_loader_list(PAM_LIST_FOREIGN_OUT)
        self.assertEqual(parsed["resolved"]["libc.so.6"], HOST_LIBC)
        self.assertEqual(parsed["missing"], [])


class PamStackParsingTest(unittest.TestCase):
    def test_all_types_comments_bracket_control(self):
        text = ("#%PAM-1.0\n"
                "auth       required       pam_unix.so\n"
                "auth       [success=2 default=ok] pam_permit.so   # note\n"
                "account    required       pam_deny.so\n")
        modules = [e["module"] for e in chk.parse_pam_stack(text)]
        self.assertEqual(modules, ["pam_unix.so", "pam_permit.so", "pam_deny.so"])

    def test_auth_only_filter_skips_other_rows(self):
        text = ("auth       required       pam_unix.so\n"
                "account    required       pam_deny.so\n"
                "session    optional       pam_systemd.so\n")
        modules = [e["module"] for e in chk.parse_pam_stack(text, row_types=("auth",))]
        self.assertEqual(modules, ["pam_unix.so"])

    def test_substack_is_an_include_not_a_module(self):
        entries = chk.parse_pam_stack("auth substack common-auth\n")
        self.assertEqual(entries[0]["kind"], "include")
        self.assertEqual(entries[0]["target"], "common-auth")

    def test_malformed_rows_are_marked_not_silently_dropped(self):
        entries = chk.parse_pam_stack("auth required\n@include\nauth pam_x.so\n")
        self.assertEqual([e["kind"] for e in entries], ["malformed", "malformed", "malformed"])

    def test_include_expansion_prefers_sibling_then_default_dirs(self):
        host = FakeHost(files={
            "/etc/pam.d/common-auth": "auth required pam_deny.so\n",
        })
        entries = chk._expand_pam_includes(
            host, "/usr/lib/pam.d/login", "auth substack common-auth\n", 0, ("auth",))
        self.assertEqual([e["module"] for e in entries], ["pam_deny.so"])

    def test_unreadable_include_is_marked(self):
        host = FakeHost(files={"/etc/pam.d/login": "@include nosuch\n"})
        entries = chk._expand_pam_includes(
            host, "/etc/pam.d/login", host.files["/etc/pam.d/login"], 0, ("auth",))
        self.assertEqual(entries[0]["kind"], "malformed")

    def test_module_listing_uses_intended_launch_path_unchanged(self):
        """Replaces the removed resident-dir-first approximation: the module
        listing must run with EXACTLY the caller's --library-path. Strict
        FakeHost dispatch makes any injected/derived library path a hard
        failure here, and injecting resident directories would let a
        module-only soname resolve to an old compatible copy the real
        dlopen would never pick."""
        host = compatible_host()
        report = chk.check_runtime(host, pam_options())
        self.assertEqual(report["verdict"], "pass")
        self.assertIn(
            (HOST_LD, "--library-path", LP, "--list", PAM_UNIX), host.log)
        for argv in host.log:
            if argv[0] == HOST_LD and argv[-1] == PAM_UNIX:
                self.assertEqual(argv[1:3], ("--library-path", LP))


# ---------------------------------------------------------------------------
# Pipeline (mocked subprocesses; the real system is never touched)
# ---------------------------------------------------------------------------


class PipelineKnownCasesTest(unittest.TestCase):
    def test_old_runtime_vs_new_pam_module_fails(self):
        host = known_case_host()
        report = chk.check_runtime(host, pam_options())
        self.assertEqual(report["verdict"], "fail")
        fails = [c["name"] for c in report["checks"] if c["status"] == "fail"]
        self.assertEqual(fails, [
            "pam-pam_unix.so-version-error",
            "pam-pam_unix.so-needs-libc.so.6-GLIBC_2.43",
        ])
        self.assertEqual(chk.EXIT_CODES[report["verdict"]], 1)

    def test_loader_exit_zero_with_version_not_found_still_fails(self):
        host = known_case_host(module_list=0)
        self.assertEqual(
            host.responses[(OLD_LD, "--library-path", LP,
                            "--list", PAM_UNIX)].returncode, 0)
        self.assertEqual(chk.check_runtime(host, pam_options())["verdict"], "fail")

    def test_foreign_libc_in_module_listing_fails_without_loader_errors(self):
        """THE false-negative trap: the standalone listing resolves the
        module's OWN newer libc with NO error; the app-resident provider
        comparison must fail it anyway."""
        host = trap_case_host()
        report = chk.check_runtime(host, pam_options())
        self.assertEqual(report["verdict"], "fail")
        fails = [c["name"] for c in report["checks"] if c["status"] == "fail"]
        self.assertIn("pam-pam_unix.so-resident-provider-libc.so.6", fails)
        self.assertIn("pam-pam_unix.so-needs-libc.so.6-GLIBC_2.43", fails)
        self.assertEqual([], [n for n in fails if "version-error" in n])

    def test_transitive_libcrypt_requirement_fails_against_resident_libc(self):
        """The module needs only old symbols, but its listed libcrypt needs
        GLIBC_2.43 from libc: must fail against the resident 2.42 libc."""
        host = transitive_case_host()
        report = chk.check_runtime(host, pam_options())
        self.assertEqual(report["verdict"], "fail")
        fails = [c["name"] for c in report["checks"] if c["status"] == "fail"]
        self.assertEqual(
            fails, ["pam-pam_unix.so-via-libcrypt.so.1-needs-libc.so.6-GLIBC_2.43"])

    def test_matching_desktop_shell_world_passes(self):
        report = chk.check_runtime(compatible_host(), pam_options())
        self.assertEqual(report["verdict"], "pass")
        self.assertTrue(all(c["status"] == "pass" for c in report["checks"]))
        self.assertEqual(chk.EXIT_CODES[report["verdict"]], 0)

    def test_unversioned_module_with_clean_listing_passes(self):
        host = compatible_host()
        host.responses[("readelf", "-V", PAM_UNIX)] = result(0, PAM_UNIX_UNVERSIONED)
        report = chk.check_runtime(host, pam_options())
        self.assertEqual(report["verdict"], "pass")

    def test_empty_loader_listing_is_a_failure(self):
        host = compatible_host()
        host.responses[(HOST_LD, "--library-path", LP, "--list", APP)] = result(0, "")
        report = chk.check_runtime(host, pam_options())
        self.assertEqual(report["verdict"], "fail")
        self.assertIn("app-loader-empty", [c["name"] for c in report["checks"]])

    def test_loader_nonzero_exit_without_diagnostics_fails(self):
        host = compatible_host()
        host.responses[(HOST_LD, "--library-path", LP, "--list", APP)] = result(
            1, "\tlibc.so.6 => {} (0x00007f1a2bc00000)\n".format(HOST_LIBC))
        report = chk.check_runtime(host, pam_options())
        self.assertEqual(report["verdict"], "fail")
        self.assertIn("app-loader-exit", [c["name"] for c in report["checks"]])

    def test_loader_spawn_failure_fails_never_passes(self):
        host = compatible_host()
        host.responses[(HOST_LD, "--library-path", LP, "--list", APP)] = result(
            None, "", "", "TimeoutExpired: loader")
        report = chk.check_runtime(host, pam_options())
        self.assertEqual(report["verdict"], "fail")
        self.assertIn("app-loader-spawn", [c["name"] for c in report["checks"]])

    def test_missing_default_auth_stack_module_fails_discovery(self):
        """Default discovery: the app's auth stacks (common-auth/system-auth/
        login under /etc/pam.d and /usr/lib/pam.d); a stack-named module that
        exists nowhere cannot pass."""
        host = FakeHost(
            {
                ("readelf", "-l", "-d", "-V", APP): result(0, APP_META_HOST),
                (HOST_LD, "--library-path", LP, "--list", APP): result(0, APP_LIST_HOST),
                ("readelf", "-V", HOST_LIBC): result(0, DEFS_HOST),
                ("readelf", "-V", PAM_UNIX): result(0, PAM_UNIX_V),
                (HOST_LD, "--library-path", LP, "--list", PAM_UNIX): result(
                    0, PAM_LIST_OK_OUT),
                ("readelf", "-V", HOST_CRYPT): result(0, CRYPT_DEFS),
            },
            files={"/etc/pam.d/common-auth":
                   "auth       required       pam_unix.so\n"
                   "auth       required       pam_nope.so\n"},
            existing={PAM_UNIX})
        options = chk.Options(app=APP, library_path=LP,
                              pam_module_dirs=("/fake/host/lib/security",))
        report = chk.check_runtime(host, options)
        self.assertEqual(report["verdict"], "fail")
        self.assertEqual(report["pam_stacks"], ["/etc/pam.d/common-auth"])
        self.assertIn("pam-module-pam_nope.so", [c["name"] for c in report["checks"]])

    def test_skip_loader_list_never_spawns_loader_and_stays_inconclusive(self):
        host = FakeHost({
            ("readelf", "-l", "-d", "-V", APP): result(0, APP_META_OLD),
            ("readelf", "-V", PAM_UNIX): result(0, PAM_UNIX_V),
        }, existing={PAM_UNIX})
        report = chk.check_runtime(host, pam_options(skip_loader_list=True))
        self.assertEqual(report["verdict"], "inconclusive")
        for argv in host.log:
            self.assertEqual(argv[0], "readelf", argv)

    def test_no_ldd_no_app_no_module_is_ever_spawned(self):
        host = known_case_host()
        chk.check_runtime(host, pam_options())
        self.assertTrue(host.log)
        for argv in host.log:
            self.assertIn(argv[0], ("readelf", OLD_LD), argv)
            self.assertNotIn("ldd", argv)
            self.assertNotEqual(argv[0], APP)
            self.assertNotEqual(argv[0], PAM_UNIX)
        for argv in host.log:
            if argv[0] == OLD_LD:
                self.assertEqual(argv[1], "--library-path")
                self.assertEqual(argv[3], "--list")

    def test_bare_launch_mode_is_labelled_not_shell_check(self):
        host = compatible_host()
        # Bare mode: no --library-path anywhere in the loader argvs.
        host.responses[(HOST_LD, "--list", APP)] = result(0, APP_LIST_HOST)
        host.responses[(HOST_LD, "--list", PAM_UNIX)] = result(0, PAM_LIST_OK_OUT)
        report = chk.check_runtime(host, pam_options(library_path=""))
        self.assertIn("bare launch", report["launch_mode"])
        self.assertIn("did NOT validate", report["launch_mode"])

    def test_report_carries_scope_statement(self):
        report = chk.check_runtime(compatible_host(), pam_options())
        self.assertEqual(report["scope"], chk.SCOPE_NOTE)
        self.assertIn("NOT an authentication test", report["scope"])

    def test_benign_symlink_to_same_libc_is_not_foreign(self):
        # Canonical path equality (injected realpath, no filesystem access):
        # a symlinked copy of the resident libc is not "foreign"; only the
        # genuinely unmet version stays a failure.
        host = trap_case_host()
        host.realpath_map = {OLD_LIBC: "/canon/libc.so.6", HOST_LIBC: "/canon/libc.so.6"}
        report = chk.check_runtime(host, pam_options())
        fails = [c["name"] for c in report["checks"] if c["status"] == "fail"]
        self.assertEqual(fails, ["pam-pam_unix.so-needs-libc.so.6-GLIBC_2.43"])

    def test_module_readelf_error_is_unknown_never_pass(self):
        host = compatible_host()
        host.responses[("readelf", "-V", PAM_UNIX)] = result(
            1, "", "readelf: pam_unix.so: Failed")
        report = chk.check_runtime(host, pam_options())
        self.assertEqual(report["verdict"], "inconclusive")
        self.assertIn("pam-pam_unix.so-metadata", [c["name"] for c in report["checks"]])

    def test_transitive_lib_readelf_error_is_unknown(self):
        host = compatible_host()
        host.responses[("readelf", "-V", HOST_CRYPT)] = result(1, "", "readelf: failed")
        report = chk.check_runtime(host, pam_options())
        self.assertEqual(report["verdict"], "inconclusive")
        self.assertIn(
            "pam-pam_unix.so-via-libcrypt.so.1-metadata",
            [c["name"] for c in report["checks"]])

    def test_listing_without_selected_libc_is_never_a_pass(self):
        # Nonempty but uncredible listing (no libc.so.* provider): the app
        # provider map cannot be built, so this must not pass.
        host = FakeHost({
            ("readelf", "-l", "-d", "-V", APP): result(0, APP_META_OLD),
            (OLD_LD, "--library-path", LP, "--list", APP): result(
                0, "\tlibfoo.so.1 => /fake/runtime-2.42/lib/libfoo.so.1 (0x00007f1a2b000000)\n"),
        })
        report = chk.check_runtime(
            host, chk.Options(app=APP, library_path=LP, no_pam_stack=True))
        self.assertEqual(report["verdict"], "inconclusive")
        self.assertIn("app-selected-libc", [c["name"] for c in report["checks"]])

    def test_unreported_needed_library_is_unknown(self):
        # A DT_NEEDED entry the listing never reports cannot count as
        # resolved: scope promises all dependencies resolved, so an
        # unreported one stays unknown (missing ones already fail).
        host = FakeHost({
            ("readelf", "-l", "-d", "-V", APP): result(0, APP_META_EXTRA),
            (OLD_LD, "--library-path", LP, "--list", APP): result(0, APP_LIST_OLD),
            ("readelf", "-V", OLD_LIBC): result(0, DEFS_OLD),
        })
        report = chk.check_runtime(
            host, chk.Options(app=APP, library_path=LP, no_pam_stack=True))
        self.assertEqual(report["verdict"], "inconclusive")
        self.assertIn(
            "app-needed-unreported-libextra.so.0",
            [c["name"] for c in report["checks"]])

    def test_unversioned_module_without_resident_map_is_unknown(self):
        # Regression: an unversioned module with no resident provider map
        # used to contribute zero checks and silently pass.
        host = FakeHost({
            ("readelf", "-l", "-d", "-V", APP): result(0, APP_META_OLD),
            ("readelf", "-V", PAM_UNIX): result(0, PAM_UNIX_UNVERSIONED),
        }, existing={PAM_UNIX})
        report = chk.check_runtime(host, pam_options(skip_loader_list=True))
        self.assertEqual(report["verdict"], "inconclusive")
        self.assertIn("pam-pam_unix.so-runtime", [c["name"] for c in report["checks"]])

    def test_default_discovery_audits_first_winning_service_only(self):
        """find_service semantics: the first existing service wins
        (/etc/pam.d priority). A missing module in the NON-selected login
        stack is neither audited nor a failure — and the chosen coverage is
        stated in the report."""
        host = FakeHost(
            {
                ("readelf", "-l", "-d", "-V", APP): result(0, APP_META_HOST),
                (HOST_LD, "--library-path", LP, "--list", APP): result(0, APP_LIST_HOST),
                ("readelf", "-V", HOST_LIBC): result(0, DEFS_HOST),
                ("readelf", "-V", PAM_UNIX): result(0, PAM_UNIX_V),
                (HOST_LD, "--library-path", LP, "--list", PAM_UNIX): result(
                    0, PAM_LIST_OK_OUT),
                ("readelf", "-V", HOST_CRYPT): result(0, CRYPT_DEFS),
            },
            files={
                "/etc/pam.d/common-auth": "auth       required       pam_unix.so\n",
                "/etc/pam.d/login": "auth       required       pam_nope.so\n",
            },
            existing={PAM_UNIX})
        options = chk.Options(app=APP, library_path=LP,
                              pam_module_dirs=("/fake/host/lib/security",))
        report = chk.check_runtime(host, options)
        self.assertEqual(report["verdict"], "pass")
        self.assertEqual(report["pam_stacks"], ["/etc/pam.d/common-auth"])
        self.assertNotIn("pam-module-pam_nope.so", [c["name"] for c in report["checks"]])


if __name__ == "__main__":
    unittest.main(verbosity=2)
