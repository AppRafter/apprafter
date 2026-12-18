# SPDX-License-Identifier: FSL-1.1-Apache-2.0
"""Pure parser-only tests for the WI-768 libtest counts protocol.

Every scenario is fabricated in-memory text (fake unit data): there is no
actual Cargo invocation, no real baseline run, no mutation kill and no
filesystem/process/env probing. The module under test is loaded through
the anchored file location exactly like the accepted sibling suites
(paths 32 PASS + 1 SKIP, protocol 27, inventory 48, mirror 37, guard 20,
run SEPARATELY). Covered here: the genuine Rust 1.95 libtest positive
(including the literal parent contract `running 16 tests` + complete
`test result: ... ; finished in 0.00s` tail, never a fabricated
`0 finished` prefix), the singular `running 1 test` form, nonzero
durations, noise tolerance, and the full negative table (missing/duplicate
anchors, order violations, truncated count-only summaries, wrong timing
shapes, canonical-digit rules incl. leading zeros, Unicode digits, signs,
huge digit runs that must stay coded instead of leaking CPython's
int-conversion ValueError, verdict/sum contradictions, NUL bytes, wrong
text types, CRLF), plus the separate exact baseline check (six exact keys,
int-not-bool/float, no defaults or extras, actual numbers retained as
evidence while the check refuses).
"""

import importlib.util
import os
import unittest

_HERE = os.path.dirname(os.path.abspath(__file__))
_PARENT = os.path.dirname(_HERE)


def _load(name: str):
    """Load one scripts/ module through an anchored file location."""
    spec = importlib.util.spec_from_file_location(
        name, os.path.join(_PARENT, name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


mod = _load("notifier_baseline_counts")


class Blocked(Exception):
    """The ONE trusted injected refusal class for these tests."""


BC = mod.BaselineCounts(Blocked)

_PARENT_REAL_STDOUT = (
    "running 16 tests\n"
    "test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; "
    "0 filtered out; finished in 0.00s\n"
)

_REAL_FULL_STDOUT = (
    "Compiling apprafter-core v0.4.0\n"
    "Finished `test [unoptimized + debuginfo]` profile\n"
    "\n"
    "running 16 tests\n"
    "test notifier::diff::applies_events_in_order ... ok\n"
    "test notifier::diff::drops_unknown_rule ... ok\n"
    "\n"
    "test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; "
    "0 filtered out; finished in 0.00s\n"
    "\n"
)

_FAILED_15_1 = (
    "running 16 tests\n"
    "test notifier::diff::applies_events_in_order ... ok\n"
    "test notifier::diff::drops_unknown_rule ... FAILED\n"
    "\n"
    "failures:\n"
    "\n"
    "failures:\n"
    "    notifier::diff::drops_unknown_rule\n"
    "test result: FAILED. 15 passed; 1 failed; 0 ignored; 0 measured; "
    "0 filtered out; finished in 0.00s\n"
)

_FAILED_COUNTS = {
    "running": 16, "passed": 15, "failed": 1,
    "ignored": 0, "measured": 0, "filtered": 0,
}

_SINGULAR_OK = (
    "running 1 test\n"
    "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; "
    "0 filtered out; finished in 0.31s\n"
)

_SUMMARY_ONLY = (
    "test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; "
    "0 filtered out; finished in 0.00s\n"
)

_RUNNING_ONLY = (
    "running 16 tests\n"
    "test notifier::diff::applies_events_in_order ... ok\n"
)

_TRUNCATED_SUMMARY = (
    "running 16 tests\n"
    "test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; "
    "0 filtered out\n"
)

_OLD_WRONG_TIMING = (
    "running 16 tests\n"
    "test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; "
    "0 filtered out; 0 finished in 0.00s\n"
)

_TWO_SUITES = (
    "running 16 tests\n"
    "test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; "
    "0 filtered out; finished in 0.00s\n"
    "running 4 tests\n"
    "test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; "
    "0 filtered out; finished in 0.02s\n"
)


def _summary(fields: str, verdict: str = "ok",
             duration: str = "finished in 0.00s") -> str:
    """One full suite around a summary line with the given middle."""
    return (
        "running 16 tests\n"
        f"test result: {verdict}. {fields}; {duration}\n"
    )


class ModuleContractTests(unittest.TestCase):
    """Module surface, EXPECTED_COUNTS shape and the injected class."""

    def test_all_is_exactly_the_two_public_names(self):
        self.assertEqual(
            sorted(mod.__all__), ["BaselineCounts", "EXPECTED_COUNTS"])

    def test_expected_counts_is_the_six_field_baseline(self):
        self.assertEqual(mod.EXPECTED_COUNTS, {
            "running": 16, "passed": 16, "failed": 0,
            "ignored": 0, "measured": 0, "filtered": 0,
        })
        self.assertEqual(list(mod.EXPECTED_COUNTS), [
            "running", "passed", "failed", "ignored", "measured", "filtered"])

    def test_constructor_accepts_the_injected_exception_class(self):
        holder = mod.BaselineCounts(Blocked)
        self.assertIsInstance(holder, mod.BaselineCounts)

    def test_constructor_refuses_non_exception_types(self):
        for bad in (int, str, object, list, 42, "Blocked", None):
            with self.subTest(bad=bad):
                with self.assertRaises(TypeError):
                    mod.BaselineCounts(bad)

    def test_refusal_is_injected_class_with_code_and_detail(self):
        with self.assertRaises(Blocked) as ctx:
            BC.parse_counts("")
        self.assertEqual(len(ctx.exception.args), 2)
        code, detail = ctx.exception.args
        self.assertIsInstance(code, str)
        self.assertIsInstance(detail, str)
        self.assertTrue(code and detail)


class ParsePositiveTests(unittest.TestCase):
    """Genuine Rust 1.95 libtest stdout is accepted with exact counts."""

    def test_parent_real_libtest_finished_tail_is_accepted(self):
        """The literal parent contract: real stdout, no fabricated prefix."""
        self.assertEqual(BC.parse_counts(_PARENT_REAL_STDOUT), {
            "running": 16, "passed": 16, "failed": 0,
            "ignored": 0, "measured": 0, "filtered": 0,
        })

    def test_full_real_stdout_with_noise_and_trailing_lf_is_accepted(self):
        self.assertEqual(BC.parse_counts(_REAL_FULL_STDOUT), {
            "running": 16, "passed": 16, "failed": 0,
            "ignored": 0, "measured": 0, "filtered": 0,
        })

    def test_no_trailing_newline_is_accepted(self):
        text = _PARENT_REAL_STDOUT[:-1]
        self.assertEqual(BC.parse_counts(text)["passed"], 16)

    def test_running_one_test_singular_is_accepted(self):
        self.assertEqual(BC.parse_counts(_SINGULAR_OK), {
            "running": 1, "passed": 1, "failed": 0,
            "ignored": 0, "measured": 0, "filtered": 0,
        })

    def test_nonzero_duration_is_accepted(self):
        text = _summary(
            "2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
            duration="finished in 12.34s").replace(
                "running 16 tests", "running 2 tests")
        self.assertEqual(BC.parse_counts(text)["running"], 2)

    def test_blank_lines_and_cargo_noise_are_ignored(self):
        self.assertEqual(BC.parse_counts(_REAL_FULL_STDOUT)["filtered"], 0)

    def test_failed_suite_keeps_actual_counts_as_evidence(self):
        """Parse retains the real 15/1 numbers; no zeroing, no PASS claim."""
        self.assertEqual(BC.parse_counts(_FAILED_15_1), _FAILED_COUNTS)


class ParseNegativeTests(unittest.TestCase):
    """Every wrong grammar stays a coded refusal, never a fake positive."""

    def _refused(self, text):
        with self.assertRaises(Blocked) as ctx:
            BC.parse_counts(text)
        return ctx.exception

    def test_empty_text_is_refused(self):
        self.assertEqual(self._refused("").args[0], "running-missing")

    def test_noise_only_text_is_refused(self):
        self.assertEqual(
            self._refused("Compiling apprafter-core v0.4.0\n").args[0],
            "running-missing")

    def test_missing_running_line_is_refused(self):
        self.assertEqual(self._refused(_SUMMARY_ONLY).args[0],
                         "running-missing")

    def test_missing_summary_line_is_refused(self):
        self.assertEqual(self._refused(_RUNNING_ONLY).args[0],
                         "summary-missing")

    def test_truncated_count_only_summary_is_refused(self):
        self.assertEqual(self._refused(_TRUNCATED_SUMMARY).args[0],
                         "summary-shape")

    def test_old_wrong_timing_zero_finished_fixture_is_refused(self):
        """The pre-WI-768 fabricated `0 finished` shape is a negative."""
        self.assertEqual(self._refused(_OLD_WRONG_TIMING).args[0],
                         "summary-shape")

    def test_summary_before_running_is_refused(self):
        text = _SUMMARY_ONLY + _RUNNING_ONLY
        self.assertEqual(self._refused(text).args[0], "order")

    def test_duplicate_running_line_is_refused(self):
        self.assertEqual(
            self._refused(_RUNNING_ONLY + _RUNNING_ONLY).args[0],
            "running-duplicate")

    def test_duplicate_summary_line_is_refused(self):
        self.assertEqual(
            self._refused(_SUMMARY_ONLY + _SUMMARY_ONLY).args[0],
            "summary-duplicate")

    def test_two_complete_suites_are_never_aggregated(self):
        self.assertEqual(self._refused(_TWO_SUITES).args[0],
                         "running-duplicate")

    def test_malformed_running_anchor_is_refused(self):
        self.assertEqual(self._refused("running the diff engine\n").args[0],
                         "running-shape")

    def test_malformed_summary_anchor_is_refused(self):
        self.assertEqual(
            self._refused("test result: junk\n").args[0], "summary-shape")

    def test_running_one_tests_plural_is_refused(self):
        text = _SINGULAR_OK.replace("running 1 test\n", "running 1 tests\n")
        self.assertEqual(self._refused(text).args[0], "running-shape")

    def test_running_two_test_singular_is_refused(self):
        text = _summary(
            "2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"
        ).replace("running 16 tests", "running 2 test")
        self.assertEqual(self._refused(text).args[0], "running-shape")

    def test_leading_zero_count_is_refused(self):
        text = _summary(
            "016 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out")
        self.assertEqual(self._refused(text).args[0], "digit-leading-zero")

    def test_unicode_digits_are_refused(self):
        text = _summary(
            "١٦ passed; 0 failed; 0 ignored; 0 measured; 0 filtered out")
        self.assertEqual(self._refused(text).args[0], "digit-shape")

    def test_signed_counts_are_refused(self):
        plus = _summary(
            "+16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out")
        minus = _summary(
            "16 passed; -1 failed; 0 ignored; 0 measured; 0 filtered out")
        for text in (plus, minus):
            with self.subTest(text=text):
                self.assertEqual(self._refused(text).args[0], "digit-shape")

    def test_huge_digit_run_is_coded_not_valueerror(self):
        for digits in ("9" * 11, "1" * 5000):
            with self.subTest(digits=len(digits)):
                text = (f"running {digits} tests\n"
                        "test result: ok. 1 passed; 0 failed; 0 ignored; "
                        "0 measured; 0 filtered out; finished in 0.00s\n")
                exc = self._refused(text)
                self.assertEqual(exc.args[0], "digit-bound")

    def test_wrong_field_order_is_refused(self):
        text = _summary(
            "0 failed; 16 passed; 0 ignored; 0 measured; 0 filtered out")
        self.assertEqual(self._refused(text).args[0], "summary-shape")

    def test_wrong_field_name_is_refused(self):
        text = _summary(
            "16 passed; 0 failed; 0 ignored; 0 measured; 0 skipped")
        self.assertEqual(self._refused(text).args[0], "summary-shape")

    def test_filtered_without_out_is_refused(self):
        text = _summary(
            "16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered")
        self.assertEqual(self._refused(text).args[0], "summary-shape")

    def test_extra_summary_field_is_refused(self):
        text = _summary(
            "16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; 1")
        self.assertEqual(self._refused(text).args[0], "summary-shape")

    def test_uppercase_ok_verdict_is_refused(self):
        text = _summary(
            "16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
            verdict="OK")
        self.assertEqual(self._refused(text).args[0], "summary-shape")

    def test_verdict_ok_with_failed_counts_is_refused(self):
        text = _summary(
            "15 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out",
            verdict="ok")
        self.assertEqual(self._refused(text).args[0], "verdict-contradiction")

    def test_verdict_failed_with_zero_failed_is_refused(self):
        text = _summary(
            "16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
            verdict="FAILED")
        self.assertEqual(self._refused(text).args[0], "verdict-contradiction")

    def test_sum_mismatch_is_refused(self):
        text = (
            "running 17 tests\n"
            "test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; "
            "0 filtered out; finished in 0.00s\n")
        self.assertEqual(self._refused(text).args[0], "sum-mismatch")

    def test_duration_without_fraction_is_refused(self):
        text = _summary(
            "16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
            duration="finished in 0s")
        self.assertEqual(self._refused(text).args[0], "duration-shape")

    def test_duration_one_fraction_digit_is_refused(self):
        text = _summary(
            "16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
            duration="finished in 0.0s")
        self.assertEqual(self._refused(text).args[0], "duration-shape")

    def test_duration_three_fraction_digits_is_refused(self):
        text = _summary(
            "16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
            duration="finished in 0.000s")
        self.assertEqual(self._refused(text).args[0], "duration-shape")

    def test_duration_exponent_is_refused(self):
        text = _summary(
            "16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
            duration="finished in 1e3s")
        self.assertEqual(self._refused(text).args[0], "duration-shape")

    def test_duration_signed_is_refused(self):
        text = _summary(
            "16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
            duration="finished in -0.00s")
        exc = self._refused(text)
        self.assertIn(exc.args[0], ("duration-shape", "digit-shape"))

    def test_duration_leading_dot_is_refused(self):
        text = _summary(
            "16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
            duration="finished in .50s")
        exc = self._refused(text)
        self.assertIn(exc.args[0], ("duration-shape", "digit-shape"))

    def test_duration_trailing_junk_is_refused(self):
        text = _summary(
            "16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
            duration="finished in 0.00s panic")
        self.assertEqual(self._refused(text).args[0], "summary-shape")

    def test_crlf_line_ending_is_refused(self):
        self.assertEqual(
            self._refused(_PARENT_REAL_STDOUT.replace("\n", "\r\n")).args[0],
            "text-cr")

    def test_nul_byte_is_refused(self):
        self.assertEqual(
            self._refused(_PARENT_REAL_STDOUT.replace("16", "16\0")).args[0],
            "text-nul")

    def test_non_string_text_types_are_refused(self):
        for bad in (b"running 16 tests", None, 42, ["running 16 tests"],
                    3.5, True):
            with self.subTest(bad=bad):
                with self.assertRaises(Blocked) as ctx:
                    BC.parse_counts(bad)
                self.assertEqual(ctx.exception.args[0], "text-type")


class CheckCountsTests(unittest.TestCase):
    """The separate exact baseline check keeps actual numbers as evidence."""

    def _blocked(self, counts):
        with self.assertRaises(Blocked) as ctx:
            BC.check_counts(counts)
        return ctx.exception

    def test_exact_expected_counts_pass(self):
        self.assertIsNone(BC.check_counts(mod.EXPECTED_COUNTS))

    def test_parsed_real_stdout_passes_check(self):
        counts = BC.parse_counts(_PARENT_REAL_STDOUT)
        self.assertIsNone(BC.check_counts(counts))

    def test_failed_suite_counts_retained_then_blocked(self):
        counts = BC.parse_counts(_FAILED_15_1)
        self.assertEqual(counts, _FAILED_COUNTS)
        exc = self._blocked(counts)
        self.assertEqual(exc.args[0], "counts-value")
        self.assertIn("'passed'", exc.args[1])
        self.assertIn("15", exc.args[1])
        only_failed = dict(mod.EXPECTED_COUNTS)
        only_failed["failed"] = 1
        exc = self._blocked(only_failed)
        self.assertEqual(exc.args[0], "counts-value")
        self.assertIn("'failed'", exc.args[1])
        self.assertIn("1", exc.args[1])

    def test_each_perturbed_field_is_blocked_with_actual_retained(self):
        for field, wrong in (("running", 17), ("passed", 15), ("failed", 1),
                             ("ignored", 2), ("measured", 3), ("filtered", 4)):
            with self.subTest(field=field):
                counts = dict(mod.EXPECTED_COUNTS)
                counts[field] = wrong
                exc = self._blocked(counts)
                self.assertEqual(exc.args[0], "counts-value")
                self.assertIn(str(wrong), exc.args[1])

    def test_float_counts_are_refused(self):
        counts = dict(mod.EXPECTED_COUNTS)
        counts["running"] = 16.0
        self.assertEqual(self._blocked(counts).args[0], "counts-type-value")

    def test_bool_equal_to_expected_is_still_refused(self):
        counts = dict(mod.EXPECTED_COUNTS)
        counts["failed"] = False
        self.assertEqual(self._blocked(counts).args[0], "counts-type-value")

    def test_missing_key_is_refused(self):
        counts = dict(mod.EXPECTED_COUNTS)
        del counts["measured"]
        self.assertEqual(self._blocked(counts).args[0], "counts-keys")

    def test_extra_key_is_refused(self):
        counts = dict(mod.EXPECTED_COUNTS)
        counts["skipped"] = 0
        self.assertEqual(self._blocked(counts).args[0], "counts-keys")

    def test_non_dict_counts_are_refused(self):
        for bad in (None, [], tuple(mod.EXPECTED_COUNTS.values()),
                    "counts", 42):
            with self.subTest(bad=bad):
                exc = self._blocked(bad)
                self.assertEqual(exc.args[0], "counts-type")

    def test_expected_counts_constant_stays_intact_after_use(self):
        snapshot = dict(mod.EXPECTED_COUNTS)
        BC.check_counts(mod.EXPECTED_COUNTS)
        self.assertEqual(mod.EXPECTED_COUNTS, snapshot)


class ParentGrammarBoundaryTests(unittest.TestCase):
    """Pure text controls; never a Cargo invocation or runtime baseline."""

    def test_parent_carriage_return_in_noise_is_refused(self):
        text = "declared fixture noise\rhidden suffix\n" + _PARENT_REAL_STDOUT
        with self.assertRaises(Blocked):
            BC.parse_counts(text)

    def test_parent_extra_malformed_summary_anchors_are_refused(self):
        for extra in ("test result:", "test result:FAILED", "test result:\tFAILED"):
            with self.subTest(extra=extra):
                with self.assertRaises(Blocked):
                    BC.parse_counts(_PARENT_REAL_STDOUT + extra + "\n")

    def test_parent_extra_malformed_running_anchors_are_refused(self):
        for extra in ("running", "running\t16 tests"):
            with self.subTest(extra=extra):
                with self.assertRaises(Blocked):
                    BC.parse_counts(_PARENT_REAL_STDOUT + extra + "\n")

    def test_parent_actual_nonbaseline_counts_are_preserved_then_refused(self):
        for running, passed, ignored, measured, filtered in [
            (0, 0, 0, 0, 0),
            (1, 0, 1, 0, 0),
            (1, 0, 0, 1, 0),
            (0, 0, 0, 0, 16),
            (15, 15, 0, 0, 1),
        ]:
            expected = dict(running=running, passed=passed, failed=0,
                            ignored=ignored, measured=measured, filtered=filtered)
            unit = "test" if running == 1 else "tests"
            text = (
                f"running {running} {unit}\n"
                f"test result: ok. {passed} passed; 0 failed; {ignored} ignored; "
                f"{measured} measured; {filtered} filtered out; finished in 0.00s\n"
            )
            with self.subTest(expected=expected):
                got = BC.parse_counts(text)
                self.assertEqual(got, expected)
                with self.assertRaises(Blocked):
                    BC.check_counts(got)
                self.assertEqual(got, expected, "a refusal must not rewrite evidence")


if __name__ == "__main__":  # pragma: no cover
    unittest.main()
