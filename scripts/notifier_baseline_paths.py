# SPDX-License-Identifier: FSL-1.1-Apache-2.0
"""Guarded baseline work-leaf ownership, claims and isolated report writes.

Scope (WI-745): a claimable work leaf is a NEW absent descendant of
``<source_root>/desktop/target`` and nothing else; validation, claiming and
every write lstat each existing ancestor, refusing symlink/non-directory
aliases at any depth. Stdlib-only, no probes, no user resources, no writes
outside a claimed leaf. The compiler-version protocol (exact_version /
EXACT_VERSION) is intentionally rehomed to the WI-746 facade with its
near-miss fixtures; this module owns only path/claim/report concerns.
"""

import json
import os
import stat

__all__ = ["Blocked", "checked_path", "claim_work", "publish_report",
           "verify_claim", "work_paths"]

_SLOTS = ("source_root", "work", "mirror", "build", "log_dir", "report")
_OWNED_KEYS = ("work_dev", "work_ino", "work_mode")


class Blocked(Exception):
    """Coded refusal: scope, identity, ownership or shape guard tripped."""

    def __init__(self, code: str, detail: str) -> None:
        super().__init__(f"{code}: {detail}")
        self.code = code
        self.detail = detail


def _lex(path: object, what: str) -> str:
    """Reject anything that is not a normalized absolute str path."""
    if not isinstance(path, str) or not path:
        raise Blocked("path-type", f"{what} must be a non-empty str")
    if "\0" in path:
        raise Blocked("path-nul", f"{what} contains a NUL byte")
    if not os.path.isabs(path):
        raise Blocked("path-relative", f"{what} must be absolute: {path!r}")
    if path.startswith("//"):
        raise Blocked("path-alias", f"{what} uses a leading double slash")
    if os.path.normpath(path) != path:
        raise Blocked("path-unnormalized", f"{what} is not normalized: {path!r}")
    return path


def checked_path(abs_path: str, allow_missing_intermediates: bool = False):
    """Return the raw leaf lstat, or ``None`` when the leaf is missing.
    Existing ancestors are lstat'd; symlink or non-directory ancestors are
    refused at any depth, and strictly (default) a missing intermediate
    too, so only the leaf itself may ever be created. With
    ``allow_missing_intermediates`` a missing intermediate yields ``None``
    (owned slots may not exist yet). The leaf lstat is returned raw: kind
    checks (dir/file/symlink) are the caller's explicit duty.
    """
    _lex(abs_path, "path")
    parts = [part for part in abs_path.split(os.sep) if part]
    walked = ""
    for index, part in enumerate(parts):
        walked += "/" + part
        is_leaf = index == len(parts) - 1
        try:
            current = os.lstat(walked)
        except FileNotFoundError:
            if is_leaf or allow_missing_intermediates:
                return None
            raise Blocked("ancestor-missing", f"intermediate missing: {walked!r}")
        except OSError as exc:
            raise Blocked("ancestor-lstat", f"{walked!r}: {exc}")
        if is_leaf:
            return current
        if stat.S_ISLNK(current.st_mode):
            raise Blocked("ancestor-symlink", f"symlink ancestor: {walked!r}")
        if not stat.S_ISDIR(current.st_mode):
            raise Blocked("ancestor-not-dir", f"not a dir ancestor: {walked!r}")
    raise Blocked("path-root", "refusing the filesystem root")


def _report_rel(report: object) -> str:
    """Validate a report selector and return it in relative form.
    Allowed: ``None`` (default ``reports/report.json``), ``<name>.json``
    directly in the work leaf, or ``reports/<name>.json``. Nothing else,
    so reports can never land in mirror/, build/ or logs/.
    """
    if report is None:
        return "reports/report.json"
    if not isinstance(report, str) or not report or "\0" in report:
        raise Blocked("report-shape", "report must be a NUL-free str name")
    parts = report.split("/")
    if len(parts) > 2 or (len(parts) == 2 and parts[0] != "reports"):
        raise Blocked("report-shape", f"unsupported report layout: {report!r}")
    if not parts[-1].endswith(".json") or parts[-1].startswith("."):
        raise Blocked("report-shape", f"unsafe report name: {parts[-1]!r}")
    return report


def work_paths(source_root: str, work_dir: str, report: object = None) -> dict:
    """Derive every guarded slot path; pure, creates nothing on disk.
    The leaf must lexically sit strictly inside
    ``<source_root>/desktop/target``; source_root and desktop/target must
    be real directories and every existing leaf ancestor must lstat clean,
    a missing intermediate refused. Tolerating an existing real leaf is
    deliberate: post-claim reconstruction re-derives slots through this
    function, while NEWNESS is claim_work's exclusive mkdir guard (a
    claimed path can never be claimed again). Never a symlink leaf.
    """
    _lex(source_root, "source_root")
    _lex(work_dir, "work_dir")
    base = _lex(os.path.join(source_root, "desktop", "target"), "desktop/target")
    if work_dir == base or not work_dir.startswith(base + os.sep):
        raise Blocked("work-outside-scope", f"{work_dir!r} is not inside {base!r}")
    root_st = checked_path(source_root)
    if root_st is None:
        raise Blocked("source-missing", f"source_root missing: {source_root!r}")
    if stat.S_ISLNK(root_st.st_mode) or not stat.S_ISDIR(root_st.st_mode):
        raise Blocked("source-alias", f"source_root not a real dir: {source_root!r}")
    base_st = checked_path(base)
    if base_st is None:
        raise Blocked("target-missing", f"desktop/target missing: {base!r}")
    if stat.S_ISLNK(base_st.st_mode) or not stat.S_ISDIR(base_st.st_mode):
        raise Blocked("target-alias", f"desktop/target not a real dir: {base!r}")
    work_st = checked_path(work_dir)
    if work_st is not None and stat.S_ISLNK(work_st.st_mode):
        raise Blocked("work-alias", f"work leaf is a symlink: {work_dir!r}")
    rel = _report_rel(report)
    return {
        "source_root": source_root,
        "work": work_dir,
        "mirror": os.path.join(work_dir, "mirror"),
        "build": os.path.join(work_dir, "build"),
        "log_dir": os.path.join(work_dir, "logs"),
        "report": os.path.join(work_dir, *rel.split("/")),
    }


def _reconstruct(paths: object) -> dict:
    """Rebuild all slots from source_root+work and require strict equality.
    A dict is never trusted by its strings alone: non-str slots, forged
    mirror/build/log_dir/report values, an out-of-scope work leaf or
    unknown extra keys are all refused here.
    """
    if not isinstance(paths, dict):
        raise Blocked("paths-type", "paths/owned must be a dict")
    missing = [key for key in _SLOTS if key not in paths]
    if missing:
        raise Blocked("paths-keys", f"missing keys: {missing}")
    mistyped = [key for key in _SLOTS if not isinstance(paths[key], str)]
    if mistyped:
        raise Blocked("paths-type", f"slot values must be str: {mistyped}")
    rel = os.path.relpath(paths["report"], paths["work"])
    if rel == ".." or rel.startswith(".." + os.sep):
        raise Blocked("report-outside", f"report escapes work: {paths['report']!r}")
    rebuilt = work_paths(paths["source_root"], paths["work"], rel.replace(os.sep, "/"))
    drifted = [key for key in _SLOTS if paths[key] != rebuilt[key]]
    if drifted:
        raise Blocked("paths-forged", f"slots disagree: {drifted}")
    extra = sorted(set(paths) - set(_SLOTS) - set(_OWNED_KEYS))
    if extra:
        raise Blocked("paths-extra", f"unexpected keys: {extra}")
    return rebuilt


def claim_work(paths: dict) -> dict:
    """Take exclusive ownership of a fresh work leaf (mode 0700).
    All derived slots are reconstructed and cross-checked before any write,
    so forged dicts, out-of-scope leaves and pre-existing leaves are
    refused without touching disk. A lost race preserves the winner's
    files: nothing is cleaned up and no report is written.
    """
    expected = _reconstruct(paths)
    work = expected["work"]
    if checked_path(work) is not None:
        raise Blocked("work-exists", f"work leaf already exists: {work!r}")
    try:
        os.mkdir(work, 0o700)
    except FileExistsError as exc:
        raise Blocked("claim-race", f"lost exclusive claim: {work!r}: {exc}")
    except OSError as exc:
        raise Blocked("claim-mkdir", f"{work!r}: {exc}")
    try:
        st = os.lstat(work)
    except OSError as exc:
        raise Blocked("claim-stat", f"{work!r}: {exc}")
    if not stat.S_ISDIR(st.st_mode):
        raise Blocked("claim-identity", f"leaf is not a real directory: {work!r}")
    mode = stat.S_IMODE(st.st_mode)
    if mode != 0o700:
        raise Blocked("claim-mode", f"leaf mode {oct(mode)}, want 0o700")
    owned = dict(expected)
    owned["work_dev"] = st.st_dev
    owned["work_ino"] = st.st_ino
    owned["work_mode"] = mode
    return owned


def verify_claim(owned: dict) -> None:
    """Re-verify full ownership: shape, ancestors, identity, mode 0700.
    Every derived slot is re-derived and every existing ancestor re-lstat'd,
    so a renamed parent turned symlink is caught even when the leaf still
    presents the original (dev, ino). Slot leaves may be absent; if present
    they must be real directories (the report: a regular file), no alias.
    """
    expected = _reconstruct(owned)
    st = checked_path(expected["work"])
    if st is None:
        raise Blocked("verify-gone", f"work leaf is gone: {expected['work']!r}")
    if not stat.S_ISDIR(st.st_mode):
        raise Blocked("verify-identity", f"not a real dir leaf: {expected['work']!r}")
    mode = stat.S_IMODE(st.st_mode)
    if mode != 0o700:
        raise Blocked("verify-mode", f"leaf mode {oct(mode)}, want 0o700")
    if (st.st_dev, st.st_ino) != (owned.get("work_dev"), owned.get("work_ino")):
        raise Blocked("verify-dev-ino", "work leaf identity changed")
    for key in ("mirror", "build", "log_dir"):
        slot = checked_path(expected[key], allow_missing_intermediates=True)
        if slot is not None and not stat.S_ISDIR(slot.st_mode):
            raise Blocked("verify-slot", f"{key} is not a real directory")
    report = checked_path(expected["report"], allow_missing_intermediates=True)
    if report is not None and not stat.S_ISREG(report.st_mode):
        raise Blocked("verify-report", "report is not a regular file")


def publish_report(owned: dict, payload: object) -> str:
    """Serialize payload and write it as the claimed report, exclusively.
    The payload is serialized before any directory is created, so a
    malformed payload leaves no partial state. An existing report, an alias
    at any ancestor level or a creation race is refused without touching
    the winner's bytes; the final file is O_EXCL|O_NOFOLLOW, mode 0600,
    written through safe buffered IO where write/flush/close failures are
    coded Blocked, never raw leaks.
    """
    expected = _reconstruct(owned)
    verify_claim(owned)
    try:
        line = json.dumps(payload, ensure_ascii=False, indent=2, sort_keys=True)
        blob = (line + "\n").encode("utf-8")
    except (TypeError, ValueError, UnicodeError) as exc:
        raise Blocked("report-payload", f"payload not JSON serializable: {exc}")
    report = expected["report"]
    parent = os.path.dirname(report)
    if parent != expected["work"]:
        _ensure_dir(parent)
    if checked_path(report) is not None:
        raise Blocked("report-exists", f"report already exists: {report!r}")
    _write_exclusive(report, blob)
    return report


def _ensure_dir(path: str) -> None:
    """Create one missing owned directory (mode 0700) or refuse aliases.
    Only ever called for a directory directly inside the verified work
    leaf; an existing symlink or non-directory is refused, not followed.
    """
    try:
        st = os.lstat(path)
    except FileNotFoundError:
        pass
    except OSError as exc:
        raise Blocked("reports-lstat", f"{path!r}: {exc}")
    else:
        if stat.S_ISLNK(st.st_mode) or not stat.S_ISDIR(st.st_mode):
            raise Blocked("reports-alias", f"reports area is an alias: {path!r}")
        return
    try:
        os.mkdir(path, 0o700)
    except FileExistsError as exc:
        raise Blocked("reports-race", f"lost reports-dir race: {path!r}")
    except OSError as exc:
        raise Blocked("reports-mkdir", f"{path!r}: {exc}")
    try:
        made = os.lstat(path)
    except OSError as exc:
        raise Blocked("reports-lstat", f"post-mkdir lstat failed: {path!r}: {exc}")
    mode = stat.S_IMODE(made.st_mode)
    if stat.S_ISLNK(made.st_mode) or not stat.S_ISDIR(made.st_mode):
        raise Blocked("reports-alias", f"reports dir became an alias: {path!r}")
    if mode != 0o700:
        raise Blocked("reports-mode", f"reports dir mode {oct(mode)}, want 0o700")


def _write_exclusive(path: str, blob: bytes) -> None:
    """Create the report O_EXCL|O_NOFOLLOW (mode 0600) and write it once.
    Buffered file IO makes progress internally or raises, so there is no
    zero-progress loop; any write/flush/close OSError is coded Blocked.
    """
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
    try:
        fd = os.open(path, flags, 0o600)
    except FileExistsError as exc:
        raise Blocked("report-race", f"lost report race, winner kept: {path!r}")
    except OSError as exc:
        raise Blocked("report-open", f"{path!r}: {exc}")
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(blob)
    except OSError as exc:
        raise Blocked("report-io", f"write/flush/close failed: {path!r}: {exc}")
