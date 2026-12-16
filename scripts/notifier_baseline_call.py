# SPDX-License-Identifier: FSL-1.1-Apache-2.0
"""Pure call-shape validation for the future notifier baseline process.

Scope (WI-778): ONE ``CallGuard`` facade validates the exact shape of a
future baseline process invocation -- argv, cwd and timeout -- BEFORE any
process exists, refusing invalid declared primitive call shapes with the
ONE injected coded ``Blocked`` class (never ``False``, never ``None``).
This module is deliberately pure: it imports only ``math`` and ``stat``,
never touches the filesystem itself (the cwd real-directory check is
delegated to the ONE accepted ``checked_path`` helper injected at
construction), and never runs, spawns, logs or configures anything: no
child process, no Git, no count policy, no environment or global state.

The diagnostic policy is bounded by construction. The public module-level
``diagnostic(value)`` helper (chosen over a staticmethod as the ONE clear
API) describes an unvalidated value from its type name, length or bit
length -- huge primitives are summarised, never repr'd, so no huge repr
is allocated just to be truncated afterwards and CPython's int-to-str
digit limit can never leak a ``ValueError``. Hostile or failing ``repr``
are never invoked for unknown objects: they get a bounded type-only
description. Only exact built-in sized types use a guarded length check.
Refusal details across every entry point (outer argv, one argv
item, timeout, malformed consumer values) reuse this helper and stay
within a fixed character budget.

Huge numeric values are refused by DIRECT bounds comparison before any
float conversion: ``math.isfinite`` is reached only by genuinely bounded
values, so neither ``OverflowError`` nor a digit-run ``ValueError`` can
escape as raw exceptions. The constructor treats its two collaborators as
trusted code, not data: a wrong type there is a programming error and
raises ``TypeError``, distinct from the coded call refusals. The frozen
argv tuple is snapshotted before any further validation, the caller's
objects are never mutated, and there is no generic secret-admission or
error-redaction claim: refusal details may echo ordinary invalid
literals, always bounded.
"""

import math
import stat

__all__ = ["CallGuard", "diagnostic"]

_TIMEOUT_MAX = 3600
_EXCERPT = 48
_MAX_BITS = 64
_MAX_DETAIL = 240
_SIZED_BUILTINS = (list, tuple, dict, set, frozenset, bytes, bytearray,
                   range, memoryview)


def _excerpt(text: str) -> str:
    """Bound one echoed string to the fixed detail budget."""
    if len(text) <= _EXCERPT:
        return text
    return text[:_EXCERPT - 3] + "..."


def _bounded_count(value: int) -> str:
    """Format an actual len() result, already bounded by Py_ssize_t."""
    return str(value)


def _safe_len(value: object):
    """``len(value)`` or ``None``; a lying or failing length is not a crash."""
    try:
        size = len(value)
    except Exception:
        return None
    if isinstance(size, bool) or not isinstance(size, int):
        return None
    return size


def diagnostic(value: object) -> str:
    """Bounded, exception-safe one-line description of an unvalidated value.

    Exact ``int``/``float``/``str`` values are described directly (big
    ints by bit length, long strings by length); everything else is
    summarised by type name and, for exact built-in sized types, length.
    No unknown ``repr`` or ``len`` callback is run. A failing built-in
    length or ordinary type-name error falls back to the type summary.
    """
    try:
        name = _excerpt(type(value).__name__)
    except Exception:
        name = "<unknown>"
    kind = type(value)
    if kind is int:
        bits = value.bit_length()
        if bits > _MAX_BITS:
            return f"int (bit_length={bits})"
        return _excerpt(repr(value))
    if kind is float:
        return _excerpt(repr(value))
    if kind is str:
        if len(value) > _EXCERPT:
            return f"str (len={_bounded_count(len(value))})"
        return _excerpt(repr(value))
    if value is None:
        return "None"
    if kind is bool:
        return "True" if value else "False"
    if any(kind is built_in for built_in in _SIZED_BUILTINS):
        size = _safe_len(value)
        if size is not None:
            return f"{name} (len={_bounded_count(size)})"
    return f"{name} (opaque)"


class CallGuard:
    """ONE accepted guard facade for future baseline process calls.

    The constructor captures the ONE coded-refusal class and the ONE
    accepted ``checked_path`` helper exactly once, validating both as
    trusted collaborators with ``TypeError`` (no plugin points, no
    runtime reconfiguration). ``blocked`` exposes the refusal class with
    its same-loader identity for consumer ``except`` clauses.
    Both collaborators must come from the same accepted composition; the
    constructor does not certify arbitrary mixed callback/class pairs.
    """

    def __init__(self, blocked_type: type, checked_path) -> None:
        """Bind both trusted collaborators as data only."""
        if not (isinstance(blocked_type, type)
                and issubclass(blocked_type, BaseException)):
            raise TypeError("blocked_type must be a BaseException subclass, "
                            f"got {diagnostic(blocked_type)}")
        if not callable(checked_path):
            raise TypeError("checked_path must be callable, "
                            f"got {diagnostic(checked_path)}")
        self.blocked = blocked_type
        self._checked_path = checked_path

    def _fail(self, code: str, detail: str) -> None:
        """Raise the ONE injected class with a bounded coded refusal."""
        raise self.blocked(code, detail[:_MAX_DETAIL])

    def validate_call(self, argv: object, cwd: object,
                      timeout: object) -> tuple:
        """Validate one future process call; return the frozen argv tuple.

        Refusal order: argv shape, then timeout, then cwd (the only
        filesystem-reading step, delegated to the accepted
        ``checked_path``). Every refusal carries a bounded code and
        detail; huge hostile values are summarised, never repr'd.
        """
        frozen = self._argv(argv)
        self._timeout(timeout)
        self._cwd(cwd)
        return frozen

    def _argv(self, argv: object) -> tuple:
        """Freeze argv to an immutable tuple of non-empty NUL-free str."""
        if not isinstance(argv, (list, tuple)):
            self._fail("argv-type", f"argv must be a list or tuple, "
                       f"got {diagnostic(argv)}")
        frozen = tuple(argv)
        if not frozen:
            self._fail("argv-empty", "argv must not be empty")
        for index, item in enumerate(frozen):
            if not isinstance(item, str):
                self._fail("argv-item-type", f"argv[{index}] must be a "
                           f"str, got {diagnostic(item)}")
            if not item:
                self._fail("argv-item-empty", f"argv[{index}] must not "
                           "be empty")
            if "\0" in item:
                self._fail("argv-item-nul", f"argv[{index}] contains a "
                           "NUL byte")
        return frozen

    def _timeout(self, timeout: object) -> None:
        """Require a real number with 0 < timeout <= 3600, finite.

        Direct bounds comparison runs BEFORE ``math.isfinite``: huge
        integers are refused without any float conversion, so neither
        ``OverflowError`` nor the interpreter digit limit can leak.
        """
        if isinstance(timeout, bool) \
                or not isinstance(timeout, (int, float)):
            self._fail("timeout-type", f"timeout must be int or float "
                       f"(bool refused), got {diagnostic(timeout)}")
        if timeout <= 0 or timeout > _TIMEOUT_MAX:
            self._fail("timeout-range", f"timeout must satisfy 0 < "
                       f"timeout <= {_TIMEOUT_MAX}, "
                       f"got {diagnostic(timeout)}")
        if not math.isfinite(timeout):
            self._fail("timeout-finite", f"timeout must be finite, "
                       f"got {diagnostic(timeout)}")

    def _cwd(self, cwd: object) -> None:
        """Require a normalized absolute real directory via the accepted
        ``checked_path`` helper: missing leaves, symlink aliases and
        non-directory kinds are refused, nothing is ever written."""
        found = self._checked_path(cwd)
        if found is None:
            self._fail("cwd-missing", f"cwd does not exist: "
                       f"{diagnostic(cwd)}")
        if stat.S_ISLNK(found.st_mode):
            self._fail("cwd-alias", f"cwd is a symlink: "
                       f"{diagnostic(cwd)}")
        if not stat.S_ISDIR(found.st_mode):
            self._fail("cwd-kind", f"cwd is not a directory: "
                       f"{diagnostic(cwd)}")
