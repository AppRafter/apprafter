# SPDX-License-Identifier: FSL-1.1-Apache-2.0
"""Pure raw-NUL Git metadata and exact tool-version protocol (WI-751).

Scope: byte-exact parsing of ``git ls-files -z`` records, strict typed
snapshot entry shapes, validation-only relative-path rules, and the exact
tool-version stdout protocol. This module is pure: no filesystem, Git,
compiler, Cargo, Nix, subprocess or user-resource probes and no IO at all;
the future facade owns every real operation and injects the ONE shared
coded-refusal exception class here (a single ``paths.Blocked``), so both
layers raise the same class without duplicate loading or sys.path tricks.
The version protocol validates one logical stdout line only; a matching
string is never binary provenance or a coherent-compiler claim.
"""

__all__ = ["EXACT_VERSION", "MetadataProtocol"]

EXACT_VERSION = "1.95.0"

_TRACKED_MODES = (b"100644", b"100755")
_ENTRY_MODES = (0o100644, 0o100755)
_CORE_KEYS = frozenset(("mode", "sha", "path"))
_HEX = frozenset("0123456789abcdef")
_HEX_BYTES = frozenset(b"0123456789abcdef")
_BAD_PARTS = ("", ".", "..", ".git")


class MetadataProtocol:
    """Pure NUL-metadata and version protocol bound to ONE refusal class.

    The constructor captures the caller's exception class exactly once;
    every refusal is raised as ``blocked_type(code, detail)`` and there
    are no setters, plugin points or runtime reconfiguration afterwards.
    """

    def __init__(self, blocked_type: type) -> None:
        if not (isinstance(blocked_type, type)
                and issubclass(blocked_type, BaseException)):
            raise TypeError("blocked_type must be a BaseException subclass, "
                            f"got {blocked_type!r}")
        self._blocked = blocked_type

    def _fail(self, code: str, detail: str) -> None:
        """Raise the single injected class with a coded refusal."""
        raise self._blocked(code, detail)

    def _text(self, value: object, what: str, code: str) -> str:
        """Require a non-empty str so type misuse stays coded."""
        if not isinstance(value, str) or not value:
            self._fail(code, f"{what} must be a non-empty str, got {value!r}")
        return value

    def _clean(self, text: str, what: str, label: str) -> None:
        """Refuse NUL bytes and lone UTF-16 surrogates before any IO."""
        if "\0" in text:
            self._fail(f"{label}-nul", f"{what} contains a NUL byte")
        if any(0xD800 <= ord(char) <= 0xDFFF for char in text):
            self._fail(f"{label}-surrogate", f"{what} has a lone surrogate")

    def parse_ls_files(self, raw: object) -> list:
        """Parse raw ``git ls-files -z`` bytes into strict entries.

        Returns [] for empty output (the caller decides what a missing
        workspace means). Nonempty output must end with one NUL terminator
        and hold records of the exact shape ``mode SP sha SP 0 TAB name``
        where the first TAB splits only: tracked modes 100644/100755, a
        40-char lowercase-hex SHA1, stage exactly 0 (validated, never
        returned), strict UTF-8 filenames preserved verbatim (spaces,
        TABs, newlines), unique relative paths without empty/dot/dotdot/
        .git components. Each entry dict has exactly ``mode`` (the octal
        record value as int, e.g. ``int("100644", 8)`` == 0o100644),
        ``sha`` and ``path``.
        """
        if isinstance(raw, bytearray):
            raw = bytes(raw)
        if not isinstance(raw, bytes):
            self._fail("raw-type", "git ls-files -z output must be bytes")
        if not raw:
            return []
        if not raw.endswith(b"\0"):
            self._fail("raw-terminator",
                       "nonempty output must end with one NUL byte")
        entries, seen = [], set()
        for record in raw.split(b"\0")[:-1]:
            if not record:
                self._fail("record-empty", "lone or doubled NUL record")
            head, tab, name = record.partition(b"\t")
            fields = head.split(b" ")
            if not tab or len(fields) != 3:
                self._fail("record-shape",
                           f"expected mode SP sha SP 0 TAB name: {record!r}")
            mode, sha, stage = fields
            if mode not in _TRACKED_MODES:
                self._fail("record-mode", f"unsupported mode: {mode!r}")
            if stage != b"0":
                self._fail("record-stage",
                           f"only stage 0 entries are tracked: {stage!r}")
            if len(sha) != 40 or any(byte not in _HEX_BYTES for byte in sha):
                self._fail("record-sha",
                           f"sha must be 40 lowercase hex chars: {sha!r}")
            try:
                path = name.decode("utf-8")
            except UnicodeDecodeError:
                self._fail("path-utf8", f"filename is not UTF-8: {name!r}")
            if not path:
                self._fail("path-empty", "record without a filename")
            self._refuse_bad_path(path, "path")
            if path in seen:
                self._fail("path-duplicate",
                           f"duplicate tracked path: {path!r}")
            seen.add(path)
            entries.append({"mode": int(mode, 8),
                            "sha": sha.decode("ascii"), "path": path})
        return entries

    def exact_version(self, tool: object, text: object) -> str:
        """Validate actual tool stdout against the pinned exact version.

        One logical line: the tool name as first space-separated token and
        the SECOND token exactly EXACT_VERSION; further hash/date/tarball
        metadata tokens are accepted untouched and one terminal LF is
        optional. Coded refusals: any other first token, any non-exact
        second token (near misses such as 1.95.01 or nightly), a nightly
        mention anywhere, several LFs, CR/CRLF, control junk, NEL or
        line/paragraph separators, and empty spacing tokens.
        """
        tool = self._text(tool, "tool", "tool-type")
        if tool.split() != [tool]:
            self._fail("tool-type", "tool binding must be one bare token")
        if not isinstance(text, str):
            self._fail("text-type", "tool stdout must be a str")
        if not text:
            self._fail("version-empty", "tool stdout is empty")
        body = text[:-1] if text.endswith("\n") else text
        if not body:
            self._fail("version-empty", "tool stdout is only a newline")
        for char in body:
            if ord(char) < 0x20 or ord(char) == 0x7F \
                    or char in "\x85\u2028\u2029":
                self._fail("version-line",
                           f"only one terminal LF is allowed, saw {char!r}")
        if "nightly" in body.lower():
            self._fail("version-nightly",
                       "nightly output cannot prove the pinned release")
        tokens = body.split(" ")
        if any(not token for token in tokens):
            self._fail("version-line", f"spacing junk in line: {body!r}")
        if tokens[0] != tool:
            self._fail("version-tool",
                       f"first token must be the tool {tool!r}, "
                       f"got {tokens[0]!r}")
        if len(tokens) < 2 or tokens[1] != EXACT_VERSION:
            got = tokens[1] if len(tokens) > 1 else "<missing>"
            self._fail("version-token",
                       f"second token must be exactly {EXACT_VERSION!r}, "
                       f"got {got!r}")
        return EXACT_VERSION

    def relative_path(self, path: object, prefix: object) -> str:
        """Validate a tracked relative path and return it UNCHANGED.

        ``prefix`` is an error-code label (such as ``entry``, ``snap`` or
        ``path``), never a filesystem directory: refusals are coded as
        ``<prefix>-type``, ``-nul``, ``-surrogate``, ``-absolute`` and
        ``-component``. The path must be a non-empty str without NUL or
        surrogates, not absolute, with no empty/dot/dotdot/.git component;
        ordinary UTF-8 names with spaces, TABs and newlines are preserved
        byte-for-byte. Pure string logic only: no joins, stripping or
        roots here; the IO layer owns all real path handling later.
        """
        self._text(path, "path", f"{prefix}-type")
        self._text(prefix, "prefix", "prefix-type")
        self._clean(path, "path", prefix)
        self._refuse_bad_path(path, prefix)
        return path

    def _refuse_bad_path(self, path: str, label: str) -> None:
        """Refuse absolute paths and empty/dot/dotdot/.git components."""
        if path.startswith("/"):
            self._fail(f"{label}-absolute", f"path is absolute: {path!r}")
        for part in path.split("/"):
            if part in _BAD_PARTS:
                self._fail(f"{label}-component",
                           f"path has bad component {part!r}: {path!r}")

    def entry_parts(self, item: object, expected_keys: object,
                    prefix: object) -> tuple:
        """Validate one snapshot entry and return ``(mode, sha, path)``.

        ``item`` comes directly from parse_ls_files (a direct round trip):
        ``expected_keys`` must be a set that CONTAINS the core keys
        ``mode``/``sha``/``path`` before anything is indexed, so an
        invalid caller schema is a coded refusal instead of a KeyError;
        ``item`` keys must equal ``expected_keys`` exactly (missing keys
        and extra evidence are both refused; details join raw key reprs
        in insertion order, so mixed int/str keys can never trigger a
        TypeError from sorting). ``mode`` must be the exact tracked int
        0o100644/0o100755 (bool/float/str refused), ``sha`` a 40-char
        lowercase hex str, and ``path`` passes relative_path under the
        ``prefix`` error-code label before any caller IO. A ``mask`` key,
        when expected, is passed through unvalidated: mask semantics
        belong to the IO layer. No default data is ever substituted.
        """
        if not isinstance(item, dict):
            self._fail("item-type",
                       f"entry must be a dict, got {type(item).__name__}")
        if not isinstance(expected_keys, (set, frozenset)):
            self._fail("keys-type",
                       "expected_keys must be a set or frozenset")
        if not _CORE_KEYS <= expected_keys:
            self._fail("keys-core",
                       "expected_keys must contain mode, sha and path: "
                        f"{list(expected_keys)!r}")
        present = item.keys()
        missing = [key for key in expected_keys if key not in present]
        extras = [key for key in present if key not in expected_keys]
        if missing:
            self._fail("entry-keys-missing",
                       "missing keys: " + ", ".join(repr(key)
                                                    for key in missing))
        if extras:
            self._fail("entry-keys-extra",
                       "unexpected keys: " + ", ".join(repr(key)
                                                       for key in extras))
        mode = item["mode"]
        if isinstance(mode, bool) or not isinstance(mode, int) \
                or mode not in _ENTRY_MODES:
            self._fail("entry-mode",
                       f"mode must be exact int 0o100644/0o100755: "
                       f"{mode!r}")
        sha = item["sha"]
        if not isinstance(sha, str) or len(sha) != 40 \
                or any(char not in _HEX for char in sha):
            self._fail("entry-sha",
                       f"sha must be 40 lowercase hex chars: {sha!r}")
        return mode, sha, self.relative_path(item["path"], prefix)
