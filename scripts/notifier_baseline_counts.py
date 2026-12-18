# SPDX-License-Identifier: FSL-1.1-Apache-2.0
"""Pure single-target libtest counts protocol for the notifier baseline.

Scope: parse the EXACT stdout grammar of one Rust 1.95 libtest suite and,
separately, check those actual counts against the fixed baseline
expectation. This module is pure and dependency-free: zero imports, no
filesystem, process, environment, Git, compiler, Cargo, Nix or
user-resource probes. The future facade owns every real operation and
injects the ONE shared coded-refusal exception class here, so every
refusal surfaces as ``blocked_type(code, detail)`` instead of leaking
ValueError, OverflowError or TypeError from parsing.

Accepted grammar (case-sensitive, LF newlines; blank lines and trailing
LF are permitted, CR is never accepted):

    running <N> test     (only when <N> == 1)
    running <N> tests    (for every other canonical <N>)
    test result: ok. <P> passed; <F> failed; <I> ignored; <M> measured; <FIL> filtered out; finished in <D>s
    test result: FAILED. <P> passed; ... (same fields)

- <N>/<P>/<F>/<I>/<M>/<FIL>: canonical ASCII decimal digits -- no sign,
  no Unicode digits, no leading zero (only "0" itself) and at most
  _MAX_DIGITS digits. The explicit digit bound also keeps huge digit runs
  a coded refusal instead of CPython's int-conversion ValueError.
- <D>: decimal ASCII seconds with exactly two fraction digits (the actual
  Rust ``finished in 0.00s`` shape). ``0s``, ``0.0s``, exponents, signs,
  leading dots or trailing junk are never accepted, and the finished-in
  tail is mandatory, so a truncated count-only summary line is never a
  positive and the fabricated pre-WI-768 ``0 finished`` prefix never
  matches.
- Exactly ONE running line and ONE summary line, running first. Each
  anchor appears at most once and ANY other line starting with
  ``running `` or ``test result:`` must match the canonical grammar
  exactly; bare/tab-separated running anchors are refused too. Extra suites
  are never aggregated or deduplicated. Ordinary
  test-name lines, blank lines and Cargo noise are ignored. ``running``
  must equal passed + failed + ignored + measured, and the verdict must
  agree with ``failed`` (``ok`` iff failed == 0).
- parse_counts returns the six ACTUAL numbers verbatim (a failed suite
  keeps its real 15/1 numbers as evidence); only check_counts decides
  baseline acceptance against EXPECTED_COUNTS with the exact six keys,
  plain int values (bool and float refused), no defaults and no extras.
  Cargo's exit code is the future coordinator's business and is never
  claimed here.
"""

__all__ = ["EXPECTED_COUNTS", "BaselineCounts"]

EXPECTED_COUNTS = {
    "running": 16,
    "passed": 16,
    "failed": 0,
    "ignored": 0,
    "measured": 0,
    "filtered": 0,
}

_FIELDS = ("running", "passed", "failed", "ignored", "measured", "filtered")
_SUMMARY_FIELDS = ("passed", "failed", "ignored", "measured", "filtered out")
_RUNNING_PREFIX = "running "
_RUNNING_SINGULAR = " test"
_RUNNING_PLURAL = " tests"
_SUMMARY_PREFIX = "test result: "
_FINISHED_PREFIX = "finished in "
_DURATION_FRACTION_DIGITS = 2
_MAX_DIGITS = 10


class BaselineCounts:
    """Pure libtest counts parser bound to ONE refusal class.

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

    @staticmethod
    def _snippet(line: str) -> str:
        """Bound echoed evidence so a huge hostile line cannot bloat it."""
        return repr(line[:120])

    def _decimal(self, digits: str, what: str, detail: str) -> int:
        """Parse one canonical bounded ASCII decimal count."""
        if not digits:
            self._fail("digit-shape",
                       f"{what}: missing digits ({detail})")
        if len(digits) > _MAX_DIGITS:
            self._fail("digit-bound",
                       f"{what}: more than {_MAX_DIGITS} digits "
                       f"({digits[:40]!r}...) ({detail})")
        for char in digits:
            if char < "0" or char > "9":
                self._fail("digit-shape",
                           f"{what}: not canonical ASCII digits "
                           f"({digits[:40]!r}) ({detail})")
        if len(digits) > 1 and digits[0] == "0":
            self._fail("digit-leading-zero",
                       f"{what}: leading zero ({digits[:40]!r}) ({detail})")
        return int(digits)

    def parse_counts(self, text: object) -> dict:
        """Parse one libtest suite into the six ACTUAL numeric fields.

        Returns a dict with exactly the keys ``running``, ``passed``,
        ``failed``, ``ignored``, ``measured`` and ``filtered`` (plain
        ints). Malformed, truncated, duplicated, contradictory or typed
        input is refused with the injected class instead of leaking any
        built-in parse exception.
        """
        if not isinstance(text, str):
            self._fail("text-type",
                       f"libtest stdout must be str, got "
                       f"{type(text).__name__}")
        if "\0" in text:
            self._fail("text-nul", "libtest stdout contains a NUL byte")
        if "\r" in text:
            self._fail("text-cr", "libtest stdout contains a CR byte")
        lines = text.split("\n")
        if lines and lines[-1] == "":
            lines.pop()
        running_at = None
        summary_at = None
        for number, line in enumerate(lines, start=1):
            if line.startswith(_RUNNING_PREFIX):
                if running_at is not None:
                    self._fail("running-duplicate",
                               f"line {number}: second running line "
                               f"{self._snippet(line)}")
                running_at = (number, self._running(line, number))
            elif line.startswith(_SUMMARY_PREFIX):
                if summary_at is not None:
                    self._fail("summary-duplicate",
                               f"line {number}: second summary line "
                               f"{self._snippet(line)}")
                summary_at = (number, self._summary(line, number))
            elif (line.startswith("test result:") or line == "running"
                  or line.startswith("running\t")):
                self._fail("anchor-shape",
                           f"line {number}: malformed libtest anchor "
                           f"{self._snippet(line)}")
        if running_at is None:
            self._fail("running-missing",
                       "no canonical 'running <N> test[s]' line")
        if summary_at is None:
            self._fail("summary-missing",
                       "no canonical 'test result:' summary line")
        if running_at[0] > summary_at[0]:
            self._fail("order",
                       f"summary line {summary_at[0]} precedes running "
                       f"line {running_at[0]}")
        total = running_at[1]
        passed, failed, ignored, measured, filtered = summary_at[1]
        if total != passed + failed + ignored + measured:
            self._fail("sum-mismatch",
                       f"running {total} != passed {passed} + failed "
                       f"{failed} + ignored {ignored} + measured "
                       f"{measured}")
        return {
            "running": total,
            "passed": passed,
            "failed": failed,
            "ignored": ignored,
            "measured": measured,
            "filtered": filtered,
        }

    def _running(self, line: str, number: int) -> int:
        """Parse ``running <N> test[s]`` with the singular/plural rule."""
        body = line[len(_RUNNING_PREFIX):]
        if body.endswith(_RUNNING_PLURAL):
            head, unit = body[:-len(_RUNNING_PLURAL)], _RUNNING_PLURAL
        elif body.endswith(_RUNNING_SINGULAR):
            head, unit = body[:-len(_RUNNING_SINGULAR)], _RUNNING_SINGULAR
        else:
            self._fail("running-shape",
                       f"line {number}: expected 'running <N> test[s]', "
                       f"got {self._snippet(line)}")
        count = self._decimal(head, "running count",
                              f"line {number} {self._snippet(line)}")
        if (unit == _RUNNING_SINGULAR) != (count == 1):
            self._fail("running-shape",
                       f"line {number}: singular 'test' is only for 1 and "
                       f"'tests' for every other count, got {count}"
                       f"{unit} {self._snippet(line)}")
        return count

    def _summary(self, line: str, number: int) -> tuple:
        """Parse one complete summary line, verdict included."""
        body = line[len(_SUMMARY_PREFIX):]
        if body.startswith("ok. "):
            verdict, rest = "ok", body[4:]
        elif body.startswith("FAILED. "):
            verdict, rest = "FAILED", body[8:]
        else:
            self._fail("summary-shape",
                       f"line {number}: verdict must be exactly 'ok.' or "
                       f"'FAILED.': {self._snippet(line)}")
        fields = rest.split("; ")
        if len(fields) != len(_SUMMARY_FIELDS) + 1:
            self._fail("summary-shape",
                       f"line {number}: expected exactly five '; '-"
                       f"separated count fields plus the finished-in tail: "
                       f"{self._snippet(line)}")
        values = []
        for part, field in zip(fields, _SUMMARY_FIELDS):
            head, space, name = part.partition(" ")
            if not space or name != field:
                self._fail("summary-shape",
                           f"line {number}: expected '<N> {field}', got "
                           f"{part[:40]!r}: {self._snippet(line)}")
            values.append(self._decimal(
                head, f"summary {field}",
                f"line {number} {self._snippet(line)}"))
        self._duration(fields[-1], number, line)
        passed, failed, ignored, measured, filtered = values
        if (verdict == "ok") != (failed == 0):
            self._fail("verdict-contradiction",
                       f"line {number}: verdict {verdict!r} contradicts "
                       f"failed {failed}: {self._snippet(line)}")
        return values

    def _duration(self, part: str, number: int, line: str) -> None:
        """Validate the mandatory ``finished in <D>s`` tail."""
        if not part.startswith(_FINISHED_PREFIX) or not part.endswith("s"):
            self._fail("summary-shape",
                       f"line {number}: the summary must end with "
                       f"'{_FINISHED_PREFIX}<D>s': {self._snippet(line)}")
        body = part[len(_FINISHED_PREFIX):-1]
        whole, dot, fraction = body.partition(".")
        if not dot:
            self._fail("duration-shape",
                       f"line {number}: duration must be decimal ASCII "
                       f"seconds with a fraction: {self._snippet(line)}")
        self._decimal(whole, "duration seconds",
                      f"line {number} {self._snippet(line)}")
        if len(fraction) != _DURATION_FRACTION_DIGITS:
            self._fail("duration-shape",
                       f"line {number}: duration needs exactly "
                       f"{_DURATION_FRACTION_DIGITS} fraction digits: "
                       f"{self._snippet(line)}")
        for char in fraction:
            if char < "0" or char > "9":
                self._fail("duration-shape",
                           f"line {number}: duration fraction must be "
                           f"ASCII digits: {self._snippet(line)}")

    def check_counts(self, counts: object) -> None:
        """Accept only the exact expected baseline counts dict.

        Returns None when ``counts`` is a dict with exactly the six
        baseline keys holding plain ints equal to EXPECTED_COUNTS.
        Anything else -- wrong type, missing or extra keys, bool/float
        values, or any number that differs from the expected baseline --
        is refused with the injected class while the actual values stay
        in the refusal detail as evidence.
        """
        if not isinstance(counts, dict):
            self._fail("counts-type",
                       f"counts must be a dict, got "
                       f"{type(counts).__name__}")
        if set(counts) != set(_FIELDS):
            self._fail("counts-keys",
                       f"counts must hold exactly the keys "
                       f"{list(_FIELDS)}, got "
                       f"{sorted(repr(key) for key in counts)}")
        for field in _FIELDS:
            value = counts[field]
            if type(value) is not int:
                self._fail("counts-type-value",
                           f"counts[{field!r}] must be int, got {value!r}")
            if value != EXPECTED_COUNTS[field]:
                self._fail("counts-value",
                           f"counts[{field!r}] is {value}, expected "
                           f"{EXPECTED_COUNTS[field]}")
        return None
