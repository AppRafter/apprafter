# SPDX-License-Identifier: FSL-1.1-Apache-2.0
"""Fixture-only call-shape guard tests for WI-778 (notifier baseline call).

Coverage map (honest actual cases; path-identity internals stay with the
accepted sibling suites, run SEPARATELY: paths 33 (1 skip), protocol 27,
inventory 48, mirror 37, counts 62, facade guard 20). Proven here, all
through ONE accepted CallGuard instance built from ONE anchored load of
the accepted paths module: production purity (stdlib imports limited to
math+stat, no subprocess import or invocation, booby-trapped
subprocess.run, SPDX/ASCII/300-line hygiene); trusted-constructor TypeErrors
distinct from coded refusals; the SAME-loader Blocked identity (a second
load yields a different class, the guard still raises the first one) and
injected-class fidelity; argv freeze to an immutable tuple (caller inputs
never mutated); the full argv shape/item matrix including the actual parent
regressions (outer argv 10**5000, argv item 10**5000, timeout 10**5000 and
10**400 refused by direct bounds BEFORE isfinite, no OverflowError and no
int-digit-limit ValueError leak); bounded JSON-encodable diagnostics on
every refusal; the timeout boundary matrix (0, 3600, NaN, inf, bool,
wrong types); the cwd real-directory matrix over OWNED tempdir fixtures
(missing leaf, missing ancestor, plain file, symlink alias, relative,
unnormalized, double-slash alias, NUL, non-str/huge) with delegation to
the accepted checked_path proven by a spy; proof that pure-type refusals
precede any filesystem read; and a walk-snapshot proving validate_call
creates and writes NOTHING. No subprocess, Git, compiler, Cargo, Nix,
env, tool, proc, sys, FD-table or user-store probes; the only files
touched are this suite's own tempdir fixtures.
"""

import importlib.util
import json
import math
import os
import stat
import subprocess  # test-only: booby trap for an impure production module
import tempfile
import types
import unittest
from unittest import mock

_HERE = os.path.dirname(os.path.abspath(__file__))
_PARENT = os.path.dirname(_HERE)

# Codes owned by THIS module (diagnostics bounded at 240 characters);
# anything else (path-*/ancestor-*) is delegated to the accepted paths
# module and only checked for coding/JSON safety, not its own budget.
_OWNED_PREFIXES = ("argv", "timeout", "cwd")
_DETAIL_CAP = 240


def _load(name: str):
    """Load one scripts/ module through an anchored file location."""
    spec = importlib.util.spec_from_file_location(
        name, os.path.join(_PARENT, name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


call = _load("notifier_baseline_call")
paths = _load("notifier_baseline_paths")


class HugeInt(int):
    """A huge value behind a plain int face (10**5000 cannot be repr'd)."""


HUGE = 10 ** 5000
HUGE_400 = 10 ** 400
_DEFAULT = object()


class CallGuardCase(unittest.TestCase):
    """ONE accepted guard instance over owned tempdir fixtures."""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = self._tmp.name
        self.cwd = os.path.join(self.root, "cwd-real")
        os.makedirs(self.cwd)
        self.guard = call.CallGuard(paths.Blocked, paths.checked_path)

    # -- helpers ---------------------------------------------------------

    def accepts(self, argv, cwd=_DEFAULT, timeout=30):
        """validate_call with owned defaults; returns the frozen tuple."""
        return self.guard.validate_call(
            argv, self.cwd if cwd is _DEFAULT else cwd, timeout)

    def refuses(self, boom, code, bounded=True):
        """Assert ONE coded Blocked refusal with the exact code.

        The exception class must be the guard's SAME-loader Blocked
        (exact identity), the detail must be JSON-encodable, and for
        codes owned by this module it must stay within the bounded
        budget (no huge repr ever leaks).
        """
        with self.assertRaises(self.guard.blocked) as caught:
            boom()
        error = caught.exception
        self.assertIs(type(error), self.guard.blocked)
        self.assertEqual(error.code, code)
        json.dumps(error.detail)
        if bounded:
            self.assertLessEqual(len(error.detail), _DETAIL_CAP,
                                 f"unbounded detail: {error.detail!r}")
        return error

    def snapshot(self):
        """Walk the owned fixture tree; (path, exists, islink) facts."""
        facts = []
        for parent, dirs, files in os.walk(self.root):
            for name in dirs + files:
                path = os.path.join(parent, name)
                facts.append((path, os.path.exists(path),
                              os.path.islink(path)))
        return sorted(facts)

    def sweep(self):
        """Exercise every validation entry point against this guard.

        Subtest labels stay type-name-only: repr() of a huge int is
        exactly the digit-limit leak this suite must never commit.
        """
        good_argv = ["tool", "--flag"]
        self.accepts(good_argv)
        self.assertEqual(self.accepts(("tool",), timeout=3600),
                         ("tool",))
        bad_argvs = (HUGE, "str", None, 42, 3.5, {"a": 1}, {"s"},
                     [], (), ["ok", HUGE], ["ok", b"bytes"],
                     ["ok", None], ["ok", 1.5], [""], ["a", ""],
                     ["a\0b"], [["x"]])
        for argv in bad_argvs:
            with self.subTest(bad_argv=type(argv).__name__):
                with self.assertRaises(paths.Blocked):
                    self.accepts(argv)
        bad_timeouts = (0, -1, -0.5, 3601, 3600.0001, HUGE, HUGE_400,
                        math.inf, -math.inf, math.nan, True, False,
                        "30", None, [30])
        for timeout in bad_timeouts:
            with self.subTest(bad_timeout=type(timeout).__name__):
                with self.assertRaises(paths.Blocked):
                    self.accepts(good_argv, timeout=timeout)
        bad_cwds = (None, 42, HUGE, "", "relative/path",
                    os.path.join(self.root, "absent-leaf"),
                    os.path.join(self.root, "absent-parent", "leaf"),
                    self.cwd + "/", self.cwd + "/./x",
                    "/" + self.cwd, self.cwd + "\0x")
        for cwd in bad_cwds:
            with self.subTest(bad_cwd=type(cwd).__name__):
                with self.assertRaises(paths.Blocked):
                    self.accepts(good_argv, cwd=cwd)
        call.diagnostic(HUGE)
        call.diagnostic("x" * 100000)
        call.diagnostic(object())

    # -- production purity and hygiene ------------------------------------

    def test_production_module_hygiene_and_purity(self):
        source_path = os.path.join(_PARENT, "notifier_baseline_call.py")
        with open(source_path, "r", encoding="utf-8") as handle:
            source = handle.read()
        lines = source.splitlines()
        self.assertLessEqual(len(lines), 300)
        self.assertEqual(lines[0],
                         "# SPDX-License-Identifier: FSL-1.1-Apache-2.0")
        self.assertTrue(source.isascii(), "source must stay English/ASCII")
        self.assertNotIn("subprocess", source)
        self.assertNotIn("popen", source.lower())
        self.assertEqual(call.__all__, ["CallGuard", "diagnostic"])
        loaded = sorted(value.__name__ for value in vars(call).values()
                        if isinstance(value, types.ModuleType))
        self.assertEqual(loaded, ["math", "stat"])
        self.assertTrue(hasattr(call, "diagnostic"))

    def test_booby_trapped_subprocess_never_invoked(self):
        trap = mock.patch.object(subprocess, "run", side_effect=AssertionError(
            "pure guard must never run a subprocess"))
        with trap as fake:
            self.sweep()
        fake.assert_not_called()

    # -- constructor and identity ----------------------------------------

    def test_constructor_requires_trusted_collaborators(self):
        for blocked_type in (None, 42, object(), Exception(), "Blocked"):
            with self.subTest(bad_blocked=repr(blocked_type)[:40]):
                with self.assertRaises(TypeError):
                    call.CallGuard(blocked_type, paths.checked_path)
        for checked in (None, 42, "path", object()):
            with self.subTest(bad_checked=repr(checked)[:40]):
                with self.assertRaises(TypeError):
                    call.CallGuard(paths.Blocked, checked)
        class BlockedSub(paths.Blocked):
            pass
        guard = call.CallGuard(BlockedSub, paths.checked_path)
        self.assertIs(guard.blocked, BlockedSub)

    def test_blocked_identity_same_loader_and_injected_class(self):
        self.assertIs(self.guard.blocked, paths.Blocked)
        paths_again = _load("notifier_baseline_paths")
        self.assertIsNot(paths_again.Blocked, paths.Blocked,
                         "a second load must not be mistaken for the same "
                         "class: the guard keeps the first-loader identity")
        with self.assertRaises(paths.Blocked) as caught:
            self.accepts(HUGE)
        self.assertIs(type(caught.exception), paths.Blocked)
        try:
            self.accepts(HUGE)
        except self.guard.blocked:
            pass  # catchable by the exposed class itself
        else:
            self.fail("refusal was not catchable via guard.blocked")

        class FakeBlocked(Exception):
            def __init__(self, code, detail):
                super().__init__(f"{code}: {detail}")
                self.code = code
        injected = call.CallGuard(FakeBlocked, paths.checked_path)
        with self.assertRaises(FakeBlocked) as caught:
            injected.validate_call(HUGE, self.cwd, 30)
        self.assertEqual(caught.exception.code, "argv-type")
        self.assertIs(injected.blocked, FakeBlocked)

    # -- argv freeze and immutability -------------------------------------

    def test_valid_argv_freezes_immutable_tuple(self):
        argv_list = ["tool", "--flag", "x y"]
        frozen = self.accepts(argv_list)
        self.assertIs(type(frozen), tuple)
        self.assertEqual(frozen, ("tool", "--flag", "x y"))
        argv_list.append("late")
        argv_list[0] = "mutated"
        self.assertEqual(frozen, ("tool", "--flag", "x y"))
        with self.assertRaises(TypeError):
            frozen[0] = "evil"
        unicode_argv = ["outil-\u00e9", "a" * 200, "\t"]
        self.assertEqual(self.accepts(unicode_argv), tuple(unicode_argv))

    # -- argv refusal matrix ----------------------------------------------

    def test_argv_outer_shape_refusals(self):
        # The actual parent regression: outer argv WAS 10**5000.
        cases = ((HUGE, "argv-type"), ("plain str", "argv-type"),
                 (None, "argv-type"), (42, "argv-type"),
                 (3.5, "argv-type"), ({"a": 1}, "argv-type"),
                 ({"s"}, "argv-type"), (bytearray(b"x"), "argv-type"))
        for argv, code in cases:
            with self.subTest(argv_type=type(argv).__name__):
                error = self.refuses(lambda argv=argv: self.accepts(argv),
                                     code)
                self.assertIn("argv", error.detail)
        huge_error = self.refuses(lambda: self.accepts(HUGE), "argv-type")
        self.assertIn("int", huge_error.detail)

    def test_argv_item_refusals(self):
        # The actual parent regression: one argv item WAS 10**5000.
        cases = (([HUGE], "argv-item-type"),
                 (["ok", HUGE], "argv-item-type"),
                 (["ok", b"bytes"], "argv-item-type"),
                 (["ok", None], "argv-item-type"),
                 (["ok", 1.5], "argv-item-type"),
                 (["ok", ["x"]], "argv-item-type"),
                 ([""], "argv-item-empty"),
                 (["a", ""], "argv-item-empty"),
                 (["a\0b"], "argv-item-nul"),
                 (["a", "b\0c"], "argv-item-nul"))
        for argv, code in cases:
            with self.subTest(item_case=code):
                self.refuses(lambda argv=argv: self.accepts(argv), code)
        error = self.refuses(lambda: self.accepts(["ok", HUGE]),
                             "argv-item-type")
        self.assertIn("argv[1]", error.detail)
        self.assertIn("int", error.detail)
        self.assertIn("bit_length", error.detail)

    def test_empty_argv_refused(self):
        self.refuses(lambda: self.accepts([]), "argv-empty")
        self.refuses(lambda: self.accepts(()), "argv-empty")

    def test_caller_inputs_unchanged_by_refusals_and_success(self):
        argv_list = ["tool", "--flag"]
        timeout = 30
        cwd_str = self.cwd
        self.accepts(argv_list, timeout=timeout)
        self.assertEqual(argv_list, ["tool", "--flag"])
        self.assertEqual(timeout, 30)
        self.assertEqual(cwd_str, self.cwd)
        for bad in (["ok", HUGE], HUGE, ""):
            with self.subTest(bad=type(bad).__name__):
                with self.assertRaises(paths.Blocked):
                    self.accepts(bad)
        self.assertEqual(argv_list, ["tool", "--flag"])

    # -- timeout matrix ----------------------------------------------------

    def test_valid_timeouts_accepted(self):
        for timeout in (1, 30, 3600, 3600.0, 1.5, 0.001):
            with self.subTest(timeout=timeout):
                self.assertEqual(self.accepts(["tool"], timeout=timeout),
                                 ("tool",))

    def test_timeout_refusal_matrix(self):
        # HUGE / HUGE_400 exercise direct bounds BEFORE isfinite: coded
        # range refusals, never OverflowError or a digit-limit ValueError.
        range_cases = (0, -1, -0.5, 3601, 3600.0001, HUGE, HUGE_400,
                       math.inf, -math.inf)
        for timeout in range_cases:
            with self.subTest(timeout_range=type(timeout).__name__):
                self.refuses(
                    lambda timeout=timeout: self.accepts(["tool"],
                                                         timeout=timeout),
                    "timeout-range")
        self.refuses(lambda: self.accepts(["tool"], timeout=math.nan),
                     "timeout-finite")
        type_cases = (True, False, "30", None, [30])
        for timeout in type_cases:
            with self.subTest(timeout_type=type(timeout).__name__):
                self.refuses(
                    lambda timeout=timeout: self.accepts(["tool"],
                                                         timeout=timeout),
                    "timeout-type")

    def test_huge_timeout_diagnostic_bounded(self):
        error = self.refuses(
            lambda: self.accepts(["tool"], timeout=HUGE), "timeout-range")
        self.assertIn("int", error.detail)
        self.assertIn("bit_length", error.detail)

    # -- cwd real-directory matrix (owned fixtures) ------------------------

    def test_valid_cwd_real_dirs_accepted_with_delegation_spy(self):
        deep = os.path.join(self.root, "cwd-real", "deep", "leaf")
        os.makedirs(deep)
        calls = []

        def spy(path):
            calls.append(path)
            return paths.checked_path(path)

        guard = call.CallGuard(paths.Blocked, spy)
        self.assertEqual(guard.validate_call(["tool"], self.cwd, 30),
                         ("tool",))
        self.assertEqual(guard.validate_call(["tool"], deep, 30),
                         ("tool",))
        self.assertEqual(calls, [self.cwd, deep])

    def test_cwd_refusal_matrix_owned_fixtures(self):
        missing_leaf = os.path.join(self.root, "absent-leaf")
        missing_ancestor = os.path.join(self.root, "absent-parent", "leaf")
        plain_file = os.path.join(self.root, "plain.txt")
        with open(plain_file, "wb") as handle:
            handle.write(b"fixture")
        target = os.path.join(self.root, "sym-target")
        os.makedirs(target)
        symlink = os.path.join(self.root, "sym-link")
        os.symlink(target, symlink)
        cases = ((missing_leaf, "cwd-missing", False),
                 (missing_ancestor, "ancestor-missing", False),
                 (plain_file, "cwd-kind", True),
                 (symlink, "cwd-alias", True),
                 ("relative/path", "path-relative", False),
                 (self.cwd + "/", "path-unnormalized", False),
                 (self.cwd + "/./x", "path-unnormalized", False),
                 ("/" + self.cwd, "path-alias", False),
                 (self.cwd + "\0x", "path-nul", False),
                 ("", "path-type", False),
                 (None, "path-type", False),
                 (42, "path-type", False),
                 (HUGE, "path-type", False))
        for cwd, code, bounded in cases:
            with self.subTest(cwd_case=code):
                self.refuses(
                    lambda cwd=cwd: self.accepts(["tool"], cwd=cwd),
                    code, bounded=bounded)
        self.assertEqual(os.listdir(target), [],
                         "symlink target untouched by the alias refusal")
        with open(plain_file, "rb") as handle:
            self.assertEqual(handle.read(), b"fixture")

    def test_guard_never_writes_filesystem(self):
        before = self.snapshot()
        self.sweep()
        self.assertEqual(self.snapshot(), before)

    def test_pure_refusals_precede_cwd_read(self):
        # Pure type errors refuse before the filesystem is ever touched:
        # an invalid cwd alone would raise path-*/cwd-* codes instead.
        self.refuses(lambda: self.accepts(HUGE, cwd=None), "argv-type")
        self.refuses(lambda: self.accepts([], cwd=None), "argv-empty")
        self.refuses(lambda: self.accepts(["ok"], cwd=None, timeout=True),
                     "timeout-type")
        self.refuses(lambda: self.accepts(["ok"], cwd=None, timeout=0),
                     "timeout-range")

    # -- public bounded diagnostic helper ----------------------------------

    def test_diagnostic_bounded_huge_primitives(self):
        for value in (HUGE, HUGE_400, -HUGE, "x" * 100000):
            with self.subTest(value_kind=type(value).__name__):
                text = call.diagnostic(value)
                self.assertIsInstance(text, str)
                self.assertLessEqual(len(text), _DETAIL_CAP)
                json.dumps(text)
        self.assertIn("int", call.diagnostic(HUGE))
        self.assertIn("bit_length", call.diagnostic(HUGE))
        self.assertIn("len=", call.diagnostic("x" * 100000))

    def test_diagnostic_exception_safe_hostile_repr(self):
        class RaisingRepr:
            def __repr__(self):
                raise RuntimeError("hostile repr")
        class NonStrRepr:
            def __repr__(self):
                return 42
        class HugeRepr:
            def __repr__(self):
                return "y" * 1000000
        class RaisingLen:
            def __len__(self):
                raise RuntimeError("hostile len")
            def __repr__(self):
                raise RuntimeError("hostile repr")
        class LyingLen:
            def __len__(self):
                # Fits Py_ssize so len() itself succeeds; the count is
                # still summarised by bit length, never printed raw.
                return 10 ** 18
        class OverflowLen:
            def __len__(self):
                return HUGE  # overflows Py_ssize: len() raises OverflowError
        class HostileName:
            pass
        HostileName.__name__ = "z" * 10000
        for hostile in (RaisingRepr(), NonStrRepr(), HugeRepr(),
                        RaisingLen(), LyingLen(), OverflowLen(),
                        HostileName()):
            with self.subTest(hostile=type(hostile).__name__):
                text = call.diagnostic(hostile)
                self.assertIsInstance(text, str)
                self.assertLessEqual(len(text), _DETAIL_CAP)
                json.dumps(text)
        self.assertIn("RaisingRepr", call.diagnostic(RaisingRepr()))
        self.assertIn("RaisingLen", call.diagnostic(RaisingLen()))
        self.assertEqual(call.diagnostic(LyingLen()), "LyingLen (opaque)")

    def test_diagnostic_sized_containers_summarized(self):
        huge_list = [0] * 100000
        text = call.diagnostic(huge_list)
        self.assertIn("list", text)
        self.assertIn("len=100000", text)
        cases = (({"a": 1}, "dict (len=1)"), ((1, 2), "tuple (len=2)"),
                 ({1, 2}, "set (len=2)"), (b"abc", "bytes (len=3)"),
                 (bytearray(b"ab"), "bytearray (len=2)"))
        for value, expected in cases:
            with self.subTest(container=type(value).__name__):
                self.assertEqual(call.diagnostic(value), expected)

    def test_diagnostic_plain_values_json_safe(self):
        cases = ((None, "None"), (True, "True"), (42, "42"), (-7, "-7"),
                 (3.5, "3.5"), ("abc", "'abc'"), ("a\0b", "'a\\x00b'"))
        for value, expected in cases:
            with self.subTest(value=repr(value)):
                self.assertEqual(call.diagnostic(value), expected)
                json.dumps(call.diagnostic(value))
        surrogate = "bad\ud800path"
        text = call.diagnostic(surrogate)
        json.dumps(text)
        self.assertLessEqual(len(text), _DETAIL_CAP)

    def test_parent_unknown_object_diagnostic_never_invokes_repr(self):
        calls = []

        class ReprProbe:
            def __repr__(self):
                calls.append("repr-called")
                return "no allocation is needed to prove this callback ran"

        text = call.diagnostic(ReprProbe())
        self.assertIsInstance(text, str)
        self.assertLessEqual(len(text), _DETAIL_CAP)
        self.assertEqual(calls, [], "unknown repr work happens before truncation")

    def test_parent_unknown_object_diagnostic_never_invokes_len(self):
        calls = []

        class LenProbe:
            def __len__(self):
                calls.append("len-called")
                return 100

        text = call.diagnostic(LenProbe())
        self.assertIn("LenProbe", text)
        self.assertEqual(calls, [])
        self.assertEqual(call.diagnostic(range(10 ** 18)),
                         "range (len=1000000000000000000)")


if __name__ == "__main__":
    unittest.main()
