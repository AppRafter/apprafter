# SPDX-License-Identifier: FSL-1.1-Apache-2.0
"""Pure protocol unit tests: raw NUL metadata, entries and versions (WI-751).

Fixture-free stdlib unittest matrix for scripts/notifier_baseline_protocol.py:
the module under test is imported once through a single anchored importlib
load and every case is a plain in-memory str/bytes scenario. No subprocess,
no Git/Nix/compiler/Cargo probes, no filesystem fixtures beyond reading the
module source itself, no user resources and no real baseline: this validates
protocol rules only, never tool provenance.
"""

import importlib.util
import os
import unittest

_MODULE_FILE = os.path.join(
    os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
    "notifier_baseline_protocol.py")
_SPEC = importlib.util.spec_from_file_location("notifier_baseline_protocol",
                                               _MODULE_FILE)
proto = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(proto)

_SHA = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c"
_KEYS = frozenset(("mode", "sha", "path"))
_RUSTC_LINE = "rustc 1.95.0 (59807616e 2026-04-14) (built from a source tarball)\n"
_CARGO_LINE = "cargo 1.95.0 (f2d3ce0bd 2026-03-21)\n"


def ls_record(mode: str, sha: str, stage: str, name: bytes) -> bytes:
    """Build one raw ``git ls-files -z`` record, terminator included."""
    return (mode.encode() + b" " + sha.encode() + b" " + stage.encode()
            + b"\t" + name + b"\0")


_BAD_RECORDS = (
    ("raw-type", None), ("raw-type", "text"),
    ("raw-terminator", ls_record("100644", _SHA, "0", b"a.py")[:-1]),
    ("record-empty", b"\0"),
    ("record-empty", ls_record("100644", _SHA, "0", b"a.py") + b"\0"),
    ("record-shape", _SHA.encode() + b"\ta.py\0"),
    ("record-shape", b"100644 " + _SHA.encode() + b"\ta.py\0"),
    ("record-mode", ls_record("100600", _SHA, "0", b"a.py")),
    ("record-stage", ls_record("100644", _SHA, "2", b"a.py")),
    ("record-sha", ls_record("100644", "f" * 39, "0", b"a.py")),
    ("record-sha", ls_record("100644", "F" * 40, "0", b"a.py")),
    ("record-sha", ls_record("100644", "g" * 40, "0", b"a.py")),
    ("path-utf8", ls_record("100644", _SHA, "0", b"caf\xe9.py")),
    ("path-empty", ls_record("100644", _SHA, "0", b"")),
    ("path-absolute", ls_record("100644", _SHA, "0", b"/etc/passwd")),
    ("path-component", ls_record("100644", _SHA, "0", b"a/../b.py")),
    ("path-component", ls_record("100644", _SHA, "0", b".git/config")),
    ("path-component", ls_record("100644", _SHA, "0", b"a//b.py")),
    ("path-component", ls_record("100644", _SHA, "0", b"dir/")),
)

_DECEPTIVE_VERSIONS = ("1.95.01", "1.95", "v1.95.0",
                       "1.95.0-rc1", "1.96.0", "build-1.95.0")

_VERSION_JUNK = (
    ("version-line", "apprafter-core 1.95.0 x\nmore"),
    ("version-line", "apprafter-core 1.95.0\n\n"),
    ("version-line", "apprafter-core 1.95.0 x\r"),
    ("version-line", "apprafter-core 1.95.0\r\n"),
    ("version-line", "apprafter-core 1.95.0\tx"),
    ("version-line", "apprafter-core 1.95.0 x\x0b"),
    ("version-line", "apprafter-core 1.95.0 x\x7f"),
    ("version-line", "apprafter-core 1.95.0 x\x85"),
    ("version-line", "apprafter-core 1.95.0 x\u2028"),
    ("version-line", "apprafter-core 1.95.0 x\u2029"),
    ("version-line", "apprafter-core  1.95.0"),
    ("version-line", " apprafter-core 1.95.0"),
    ("version-line", "apprafter-core 1.95.0 "),
    ("version-nightly", "apprafter-core 1.95.0 x apprafter-nightly.tar.gz"),
    ("version-nightly", "apprafter-core 1.95.0 NIGHTLY x"),
    ("version-tool", "apprafter 1.95.0"),
    ("version-tool", "nix-core 1.95.0 x"),
    ("version-empty", ""),
    ("version-empty", "\n"),
)

_BAD_PATHS = (  # refusal code is f"<label>-<suffix>" for any label
    ("absolute", "/etc/passwd"),
    ("component", "a/../b.py"),
    ("component", ".git/config"),
    ("component", "a//b.py"),
    ("component", "dir/"),
    ("component", "./x.py"),
    ("nul", "a\0b"),
    ("surrogate", "\udcff"),
)

_BAD_LABELS = ("entry", "snap", "path")


class Blocked(Exception):
    """Local declared stand-in for the future facade's ONE coded class."""

    def __init__(self, code: str, detail: str) -> None:
        super().__init__(f"{code}: {detail}")
        self.code = code
        self.detail = detail


class Base(unittest.TestCase):
    """Shared protocol instance and coded-refusal assertion helper."""

    def setUp(self) -> None:
        self.p = proto.MetadataProtocol(Blocked)

    def blocked(self, code, func, *args):
        """Assert the call is refused with exactly the expected code."""
        with self.assertRaises(Blocked) as caught:
            func(*args)
        self.assertEqual(caught.exception.code, code, caught.exception.detail)
        return caught.exception


class ModuleContractTests(Base):
    """Wiring, purity and inventory guards over the module itself."""

    def test_binds_the_single_injected_class(self):
        exc = self.blocked("raw-type", self.p.parse_ls_files, "text")
        self.assertIsInstance(exc, Blocked)
        self.assertEqual(exc.detail, "git ls-files -z output must be bytes")

    def test_refuses_bindings_that_are_not_exception_classes(self):
        class Plain:
            pass
        for bad in (42, "Blocked", Exception("instance"), Plain):
            with self.assertRaises(TypeError):
                proto.MetadataProtocol(bad)

    def test_public_surface_is_fixed_methods_only(self):
        self.assertEqual(
            sorted(n for n in dir(self.p) if not n.startswith("_")),
            ["entry_parts", "exact_version", "parse_ls_files",
             "relative_path"])

    def test_module_is_import_free_and_pins_the_exact_version(self):
        with open(_MODULE_FILE, "r", encoding="utf-8") as handle:
            imports = [line for line in handle.readlines()
                       if line.startswith(("import ", "from "))]
        self.assertEqual(imports, [])
        self.assertEqual(proto.EXACT_VERSION, "1.95.0")


class ParseLsFilesTests(Base):
    """Byte-exact ``git ls-files -z`` NUL-record parsing."""

    def test_empty_output_means_no_entries(self):
        self.assertEqual(self.p.parse_ls_files(b""), [])

    def test_accepts_bytearray_input_and_keeps_record_order(self):
        raw = bytearray(ls_record("100644", _SHA, "0", b"a.py")
                        + ls_record("100644", _SHA, "0", b"b/c.py"))
        self.assertEqual([e["path"] for e in self.p.parse_ls_files(raw)],
                         ["a.py", "b/c.py"])

    def test_record_shape_is_octal_mode_sha_path_only(self):
        raw = (ls_record("100644", _SHA, "0", b"a.py")
               + ls_record("100755", _SHA, "0", b"desktop/tool.sh"))
        entries = self.p.parse_ls_files(raw)
        self.assertEqual(entries[1], {"mode": 0o100755, "sha": _SHA,
                                      "path": "desktop/tool.sh"})
        self.assertEqual([e["mode"] for e in entries],
                         [0o100644, 0o100755])
        self.assertNotIn(100644, [e["mode"] for e in entries])
        self.assertEqual(set(entries[0]), {"mode", "sha", "path"})
        self.assertIsInstance(entries[0]["mode"], int)
        self.assertNotIsInstance(entries[0]["mode"], bool)

    def test_preserves_space_tab_newline_in_names(self):
        weird = b"we ird\tname\nline.py"
        got = self.p.parse_ls_files(ls_record("100644", _SHA, "0", weird))
        self.assertEqual(got[0]["path"].encode("utf-8"), weird)

    def test_refuses_malformed_and_deceptive_records(self):
        for code, raw in _BAD_RECORDS:
            self.blocked(code, self.p.parse_ls_files, raw)

    def test_refuses_duplicate_paths(self):
        raw = (ls_record("100644", _SHA, "0", b"a.py")
               + ls_record("100755", _SHA, "0", b"a.py"))
        self.blocked("path-duplicate", self.p.parse_ls_files, raw)


class EntryPartsTests(Base):
    """Entry validation consumes parse rows directly, core keys first."""

    def entry(self, **over):
        data = {"mode": 0o100644, "sha": _SHA, "path": "cli/x.py"}
        data.update(over)
        return data

    def refuses(self, code, item, keys=_KEYS, prefix="entry"):
        return self.blocked(code, self.p.entry_parts, item, keys, prefix)

    def test_returns_exact_typed_triple_from_parse_row(self):
        row = self.p.parse_ls_files(
            ls_record("100644", _SHA, "0", b"cli/x.py"))[0]
        self.assertEqual(self.p.entry_parts(row, _KEYS, "entry"),
                         (0o100644, _SHA, "cli/x.py"))

    def test_mask_key_is_required_when_expected_but_never_validated(self):
        for mask in (None, {"bits": 7}, "raw"):
            got = self.p.entry_parts(self.entry(mask=mask),
                                     _KEYS | {"mask"}, "entry")
            self.assertEqual(got[2], "cli/x.py")

    def test_refuses_missing_extra_and_coreless_key_contracts(self):
        item = self.entry()
        del item["sha"]
        self.refuses("entry-keys-missing", item)
        self.refuses("entry-keys-extra", self.entry(junk=1))
        self.refuses("keys-core", self.entry(), keys={"mode", "sha"})
        self.refuses("keys-core", self.entry(), keys=frozenset("mode"))

    def test_mixed_key_types_are_coded_not_typeerror(self):
        item = self.entry()
        item[7] = "int-key"
        item["zz"] = "str-key"
        exc = self.refuses("entry-keys-extra", item)
        self.assertIn("7", exc.detail)
        self.assertIn("'zz'", exc.detail)

    def test_mode_must_be_exact_octal_tracked_int(self):
        for bad in (True, float(0o100644), "100644", 100600, 100644, 100755,
                    0o100600, None):
            self.refuses("entry-mode", self.entry(mode=bad))

    def test_sha_must_be_lowercase_hex_str(self):
        for bad in (_SHA.upper(), _SHA[:39], "z" * 40, 123, None):
            self.refuses("entry-sha", self.entry(sha=bad))

    def test_path_rules_apply_before_any_caller_io(self):
        for suffix, bad in _BAD_PATHS:
            self.refuses(f"entry-{suffix}", self.entry(path=bad))
        self.refuses("snap-nul", self.entry(path="a\0b"), prefix="snap")

    def test_refuses_non_dict_item_and_non_set_keys(self):
        self.refuses("item-type", [])
        self.refuses("keys-type", self.entry(),
                     keys=["mode", "sha", "path"])


class RelativePathTests(Base):
    """Validation-only path checks; the prefix is an error-code label."""

    def test_validates_and_returns_the_same_path_unchanged(self):
        for path in ("README.md", "cli/x.py", "deep/nest/x.py",
                     "cli/caf\u00e9 we ird\tname\nline.py"):
            self.assertEqual(self.p.relative_path(path, "entry"), path)

    def test_refuses_bad_paths_with_prefix_labeled_codes(self):
        for label in _BAD_LABELS:
            for suffix, bad in _BAD_PATHS:
                self.blocked(f"{label}-{suffix}", self.p.relative_path,
                             bad, label)

    def test_refuses_type_errors_on_path_and_label(self):
        self.blocked("path-type", self.p.relative_path, b"bytes", "path")
        self.blocked("path-type", self.p.relative_path, "", "path")
        self.blocked("prefix-type", self.p.relative_path, "cli/x.py", b"l")
        self.blocked("prefix-type", self.p.relative_path, "cli/x.py", "")


class ExactVersionTests(Base):
    """Exact second-token version protocol over one logical stdout line."""

    def test_declared_nix_tool_stdout_is_accepted(self):
        self.assertEqual(self.p.exact_version("rustc", _RUSTC_LINE), "1.95.0")
        self.assertEqual(self.p.exact_version("cargo", _CARGO_LINE), "1.95.0")
        self.assertEqual(
            self.p.exact_version("apprafter-core", "apprafter-core 1.95.0"),
            "1.95.0")
        line = "apprafter-core 1.95.0 " + _SHA + " 2026-11-02 x.tar.gz"
        self.assertEqual(self.p.exact_version("apprafter-core", line + "\n"),
                         "1.95.0")

    def test_refuses_deceptive_version_tokens(self):
        for second in _DECEPTIVE_VERSIONS:
            self.blocked("version-token", self.p.exact_version,
                         "apprafter-core", "apprafter-core " + second + " x")
        self.blocked("version-token", self.p.exact_version, "rustc",
                     "rustc 1.96.0 (8f3d0f14 2026-02-23)\n")
        self.blocked("version-nightly", self.p.exact_version, "cargo",
                     "cargo 1.95.0-nightly (8f3d0f14 2026-02-23)\n")
        self.blocked("version-tool", self.p.exact_version, "cargo",
                     _RUSTC_LINE)

    def test_refuses_junk_lines_wrong_tools_and_nightly(self):
        for code, bad in _VERSION_JUNK:
            self.blocked(code, self.p.exact_version, "apprafter-core", bad)

    def test_refuses_non_text_stdout_and_bad_tool_binding(self):
        self.blocked("text-type", self.p.exact_version, "t", b"t 1.95.0")
        self.blocked("tool-type", self.p.exact_version, "", "t 1.95.0")
        self.blocked("tool-type", self.p.exact_version, b"t", "t 1.95.0")


class ParentPureGuardRegression(Base):
    """Pure values only, not filesystem or tool calls."""

    def test_parent_bad_key_contract_with_mixed_types_is_coded(self):
        item = {"mode": 0o100644, "sha": _SHA, "path": "cli/x.py"}
        with self.assertRaises(Blocked):
            self.p.entry_parts(item, {"mode", "sha", 7}, "entry")

    def test_parent_tool_binding_must_be_one_bare_token(self):
        tool = "rustc\u00a0alias"
        with self.assertRaises(Blocked):
            self.p.exact_version(tool, tool + " 1.95.0")
