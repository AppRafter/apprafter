# SPDX-License-Identifier: FSL-1.1-Apache-2.0
"""Exclusive guarded baseline mirror orchestration (WI-757).

TrackedMirror binds ONE accepted paths module and ONE MetadataProtocol
instance as data only and delegates every inventory, read and digest
decision to the accepted sibling notifier_baseline_inventory module,
loaded ONCE per module through an importlib spec anchored at this file
(never sys.path, never a caller-chosen path, no duplicate metadata, read
or hash policy). make_mirror verifies the claim and reads a complete,
unique VerifiedInventory snapshot of the tracked source files, freezing
the copy plan from those validated rows BEFORE any mirror byte exists;
invalid or duplicate input is refused by the accepted helper and creates
no mirror. It then creates the mirror root exclusively (0700, verified
kind/mode/dev/ino) and copies each file. Before EVERY destination write
it re-verifies the claim, the mirror root and EVERY cached parent
directory through checked_path kind/mode/dev/ino identity (never the
cached set alone, no leaf shortcut); the source is re-read through the
accepted read_entry and ALL five snapshot fields must still match the
frozen row. Each destination file is created O_EXCL|O_NOFOLLOW at 0600,
filled by a progress-checked raw write loop (no zero-progress spin),
fchmod'd on the owned descriptor to the exact source ordinary mask and
closed with one close attempt per exit; open/write/chmod/close failures
are coded Blocked that preserve the primary error, with no close retry
and no OS closure guarantee (G511). Lost races keep the winner's bytes:
no cleanup, no overwrite, no writes outside the claimed mirror. After
the copy, fresh SOURCE and MIRROR inventory fingerprints must both equal
the initial fingerprint before success. Caller Git identity, membership
and compiler execution stay outside this module.
"""

import importlib.util
import os
import stat

__all__ = ["TrackedMirror"]

_SPEC = importlib.util.spec_from_file_location(
    "notifier_baseline_inventory",
    os.path.join(os.path.dirname(os.path.abspath(__file__)),
                 "notifier_baseline_inventory.py"))
_INVENTORY = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(_INVENTORY)

_SNAP_KEYS = ("mode", "sha", "path", "mask", "content_sha256")


class TrackedMirror:
    """Copy a verified source inventory into a guarded exclusive mirror."""

    def __init__(self, paths_module: object,
                 protocol_instance: object) -> None:
        """Bind both collaborators as data only, via the accepted helper."""
        self._inv = _INVENTORY.VerifiedInventory(paths_module,
                                                 protocol_instance)
        self._paths = paths_module
        self._blocked = paths_module.Blocked

    def inventory(self, root: str, tracked: object) -> list:
        """Expose the accepted source verifier without a second policy."""
        return self._inv.inventory(root, tracked)

    def inventory_hash(self, snapshot: object) -> str:
        """Expose the accepted fingerprint with the same refusal class."""
        return self._inv.inventory_hash(snapshot)

    def make_mirror(self, root: str, owned: dict, tracked: object) -> list:
        """Verify ``tracked`` at ``root`` and mirror the claimed leaf.

        Returns the frozen verified snapshot list on full success; every
        refusal is the shared coded paths.Blocked class and never cleans
        up, overwrites or writes outside the claimed work leaf.
        """
        self._claim(root, owned)
        snapshots = self._inv.inventory(root, tracked)
        initial = self._inv.inventory_hash(snapshots)
        plan = self._core(snapshots)
        root_id = self._create_root(owned)
        cache = []
        for row, entry in zip(snapshots, plan):
            data, actual = self._inv.read_entry(root, entry)
            self._frozen(row, actual)
            self._parents(owned, root_id, entry["path"], cache)
            self._reverify(owned, root_id, cache)
            self._install(root_id["path"], entry["path"], data,
                          actual["mask"])
        self._confirmed(root, root_id["path"], plan, initial)
        return snapshots

    def _fail(self, code: str, detail: str) -> None:
        """Raise the ONE shared coded-refusal class."""
        raise self._blocked(code, detail)

    def _claim(self, root: object, owned: object) -> None:
        """Require root == owned source_root, then the accepted check."""
        expected = owned.get("source_root") if isinstance(owned, dict) \
            else None
        if not isinstance(root, str) or root != expected:
            self._fail("root-mismatch", f"root must equal owned "
                       f"source_root {expected!r}: {root!r}")
        self._paths.verify_claim(owned)

    def _create_root(self, owned: dict) -> dict:
        """Create the mirror root exclusively, 0700; bind its identity."""
        self._paths.verify_claim(owned)
        target = owned["mirror"]
        try:
            os.mkdir(target, 0o700)
        except FileExistsError as exc:
            self._fail("mirror-exists", f"mirror root already exists, "
                       f"winner kept: {target!r}")
        except OSError as exc:
            self._fail("mirror-mkdir", f"{target!r}: {exc}")
        found = self._paths.checked_path(target)
        if found is None or stat.S_ISLNK(found.st_mode) \
                or not stat.S_ISDIR(found.st_mode):
            self._fail("mirror-alias",
                       f"mirror root is an alias: {target!r}")
        mode = stat.S_IMODE(found.st_mode)
        if mode != 0o700:
            self._fail("mirror-mode", f"root mode {oct(mode)}, want 0o700")
        return {"path": target, "dev": found.st_dev, "ino": found.st_ino}

    def _parents(self, owned: dict, root_id: dict, rel: str,
                 cache: list) -> None:
        """Ensure every parent below the root, exclusively, one at a time.

        Only directories created by THIS call are reused; any directory
        already on disk is a lost race whose winner is kept untouched.
        """
        walk = root_id["path"]
        for part in rel.split("/")[:-1]:
            walk = os.path.join(walk, part)
            if any(row["path"] == walk for row in cache):
                continue
            self._reverify(owned, root_id, cache)
            if self._paths.checked_path(walk) is not None:
                self._fail("dir-race", f"mirror dir already exists, "
                           f"winner kept: {walk!r}")
            cache.append(self._new_dir(walk))

    def _new_dir(self, path: str) -> dict:
        """Create one mirror directory 0700 and bind kind/mode/identity."""
        try:
            os.mkdir(path, 0o700)
        except FileExistsError as exc:
            self._fail("dir-race",
                       f"lost mirror-dir race, winner kept: {path!r}")
        except OSError as exc:
            self._fail("dir-mkdir", f"{path!r}: {exc}")
        found = self._paths.checked_path(path)
        if found is None or stat.S_ISLNK(found.st_mode) \
                or not stat.S_ISDIR(found.st_mode):
            self._fail("dir-alias", f"mirror dir is an alias: {path!r}")
        mode = stat.S_IMODE(found.st_mode)
        if mode != 0o700:
            self._fail("dir-mode",
                       f"dir mode {oct(mode)}, want 0o700: {path!r}")
        return {"path": path, "dev": found.st_dev, "ino": found.st_ino}

    def _reverify(self, owned: dict, root_id: dict, cache: list) -> None:
        """Re-verify claim, mirror root and EVERY cached parent."""
        self._paths.verify_claim(owned)
        self._same_dir(root_id, "root")
        for row in cache:
            self._same_dir(row, "parent")

    def _same_dir(self, expected: dict, prefix: str) -> None:
        """Require the recorded directory identity to still hold."""
        found = self._paths.checked_path(expected["path"])
        if found is None:
            self._fail(prefix + "-gone",
                       f"vanished: {expected['path']!r}")
        if stat.S_ISLNK(found.st_mode) or not stat.S_ISDIR(found.st_mode):
            self._fail(prefix + "-alias",
                       f"replaced by an alias: {expected['path']!r}")
        if stat.S_IMODE(found.st_mode) != 0o700:
            self._fail(prefix + "-mode",
                       f"mode drifted: {expected['path']!r}")
        if (found.st_dev, found.st_ino) != (expected["dev"],
                                            expected["ino"]):
            self._fail(prefix + "-identity",
                       f"replaced by a new inode: {expected['path']!r}")

    def _install(self, mirror_root: str, rel: str, data: bytes,
                 mask: int) -> None:
        """Create one mirror file O_EXCL|O_NOFOLLOW and fill it exactly."""
        dest = os.path.join(mirror_root, *rel.split("/"))
        flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
        try:
            fd = os.open(dest, flags, 0o600)
        except FileExistsError as exc:
            self._fail("file-race",
                       f"lost mirror-file race, winner kept: {dest!r}")
        except OSError as exc:
            self._fail("file-open", f"{dest!r}: {exc}")
        try:
            self._write_all(fd, dest, data)
            try:
                os.fchmod(fd, mask)
            except OSError as exc:
                self._fail("file-chmod", f"{dest!r}: {exc}")
        except BaseException:
            self._close(fd, False)
            raise
        self._close(fd, True)

    def _write_all(self, fd: int, dest: str, data: bytes) -> None:
        """Write every byte with visible progress; never spin on zero."""
        view, done = memoryview(data), 0
        while done < len(data):
            try:
                count = os.write(fd, view[done:])
            except OSError as exc:
                self._fail("file-write", f"{dest!r}: {exc}")
            if count <= 0:
                self._fail("file-stall",
                           f"no write progress on {dest!r} at {done}")
            done += count

    def _close(self, fd: int, strict: bool) -> None:
        """One owned close attempt; a lazy close preserves the primary."""
        try:
            os.close(fd)
        except OSError as exc:
            if strict:
                self._fail("file-close", f"owned fd {fd}: {exc}")

    def _frozen(self, row: dict, actual: dict) -> None:
        """Require ALL five snapshot fields to match the frozen row."""
        for key in _SNAP_KEYS:
            if actual[key] != row[key]:
                self._fail("source-changed",
                           f"{key} changed for {row['path']!r}: "
                           f"{row[key]!r} -> {actual[key]!r}")

    def _confirmed(self, root: str, mirror_root: str, plan: list,
                   initial: str) -> None:
        """Fresh SOURCE and MIRROR fingerprints must equal the initial."""
        if self._inv.inventory_hash(
                self._inv.inventory(root, plan)) != initial:
            self._fail("source-drift", "source changed during the copy")
        if self._inv.inventory_hash(
                self._inv.inventory(mirror_root, plan)) != initial:
            self._fail("mirror-drift",
                       "mirror does not match the verified source")

    @staticmethod
    def _core(snapshots: list) -> list:
        """Freeze CORE entries from validated snapshot rows."""
        return [{"mode": row["mode"], "sha": row["sha"],
                 "path": row["path"]} for row in snapshots]
