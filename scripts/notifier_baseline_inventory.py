# SPDX-License-Identifier: FSL-1.1-Apache-2.0
"""Guarded source inventory and content digests (WI-756).

VerifiedInventory binds ONE accepted paths module and ONE MetadataProtocol
instance (data-only compatibility checks, never a plugin/RPC/global
configure point) and verifies tracked inputs by reading them. Each phase
validates the root and every tracked entry through the accepted protocol
BEFORE any open, then walks the entry's full ancestry with checked_path,
refuses symlink/non-regular/special-bit leaves, binds the pre-lstat to the
open fstat (dev/ino/mode/size) and reads exactly that many bytes through
ONE owned ``O_NOFOLLOW|O_NONBLOCK`` descriptor with one close attempt on
every exit; an OS close error is surfaced or preserves the primary error.
The real blob SHA1 (``blob <len>\\0<data>``) must equal the index
sha and the ACTUAL content SHA256 is computed from the bytes read; a
snapshot has exactly mode/sha/path/mask/content_sha256. inventory_hash is
a length-prefixed, path-byte-sorted, binary-safe digest over strict
snapshots; read_entry validates a single CORE entry and returns its
ephemeral bytes plus the same snapshot for the future mirror orchestrator.
Source-only: no destination writes, no Git/subprocess/env/tool probes, no
user resources, and every refusal is the shared coded paths.Blocked class.
"""

import hashlib
import os
import stat

__all__ = ["VerifiedInventory"]

_CORE_KEYS = frozenset(("mode", "sha", "path"))
_SNAP_KEYS = frozenset(("mode", "sha", "path", "mask", "content_sha256"))
_SPECIAL = stat.S_ISUID | stat.S_ISGID | stat.S_ISVTX
_HEX64 = frozenset("0123456789abcdef")
_PROTO_ATTRS = ("parse_ls_files", "relative_path", "entry_parts")


class VerifiedInventory:
    """Source-only verifier bound to one trusted paths module + protocol."""

    def __init__(self, paths_module: object, protocol_instance: object) -> None:
        """Bind both collaborators as data only, after shape checks."""
        blocked = getattr(paths_module, "Blocked", None)
        if not (isinstance(blocked, type)
                and issubclass(blocked, BaseException)) \
                or not callable(getattr(paths_module, "checked_path", None)):
            raise TypeError("paths_module must expose checked_path and "
                            "a BaseException subclass Blocked")
        for name in _PROTO_ATTRS:
            if not callable(getattr(protocol_instance, name, None)):
                raise TypeError(f"protocol_instance lacks callable {name!r}")
        self._paths = paths_module
        self._protocol = protocol_instance
        self._blocked = blocked

    def inventory(self, root: str, tracked: object) -> list:
        """Verify every tracked file; return exact snapshot dicts.

        ``tracked`` must be a list or tuple of CORE protocol entries; ALL
        entries (metadata, UTF-8, unique relative paths) are validated
        before the first source open. The list order follows ``tracked``.
        """
        self._root(root)
        if not isinstance(tracked, (list, tuple)):
            self._fail("tracked-type", "tracked must be a list or tuple, "
                       f"got {type(tracked).__name__}")
        plan, seen = [], set()
        for item in tracked:
            mode, sha, path = self._protocol.entry_parts(
                item, _CORE_KEYS, "entry")
            if path in seen:
                self._fail("entry-duplicate",
                           f"duplicate tracked path: {path!r}")
            seen.add(path)
            plan.append((mode, sha, path))
        return [self._read(root, mode, sha, path)[0]
                for mode, sha, path in plan]

    def read_entry(self, root: str, entry: object) -> tuple:
        """Validate one CORE entry; return ``(data bytes, snapshot)``."""
        self._root(root)
        mode, sha, path = self._protocol.entry_parts(
            entry, _CORE_KEYS, "entry")
        snapshot, data = self._read(root, mode, sha, path)
        return data, snapshot

    def inventory_hash(self, snapshot: object) -> str:
        """Length-prefixed, path-byte-sorted digest of a strict snapshot.

        Each entry needs exactly mode/sha/path/mask/content_sha256, a
        typed int mask 0..0o777 whose owner-exec bit agrees with the git
        mode, a 64-char lowercase digest and a unique path. Per entry,
        sorted by UTF-8 path bytes, the sink concatenates the
        length-prefixed path, octal mode, sha, octal mask and digest.
        """
        if not isinstance(snapshot, (list, tuple)):
            self._fail("snap-type", "snapshot must be a list or tuple, "
                       f"got {type(snapshot).__name__}")
        rows, seen = [], set()
        for item in snapshot:
            mode, sha, path = self._protocol.entry_parts(
                item, _SNAP_KEYS, "snap")
            mask, digest = item["mask"], item["content_sha256"]
            if isinstance(mask, bool) or not isinstance(mask, int) \
                    or not 0 <= mask <= 0o777:
                self._fail("snap-mask",
                           f"mask must be int 0..0o777: {mask!r}")
            if (mode == 0o100755) != bool(mask & stat.S_IXUSR):
                self._fail("snap-exec",
                           f"owner-exec bit disagrees with mode: {path!r}")
            if not isinstance(digest, str) or len(digest) != 64 \
                    or any(char not in _HEX64 for char in digest):
                self._fail("snap-digest", "content_sha256 must be 64 "
                           f"lowercase hex chars: {digest!r}")
            if path in seen:
                self._fail("snap-duplicate",
                           f"duplicate snapshot path: {path!r}")
            seen.add(path)
            rows.append((path.encode("utf-8"), b"%o" % mode,
                         sha.encode("ascii"), b"%o" % mask,
                         digest.encode("ascii")))
        rows.sort()
        sink = bytearray()
        for row in rows:
            for field in row:
                sink += len(field).to_bytes(4, "big") + field
        return hashlib.sha256(bytes(sink)).hexdigest()

    def _fail(self, code: str, detail: str) -> None:
        """Raise the ONE shared coded-refusal class."""
        raise self._blocked(code, detail)

    def _root(self, root: str) -> None:
        """Require a normalized absolute real directory (no Git discovery)."""
        found = self._paths.checked_path(root)
        if found is None:
            self._fail("root-missing", f"source root missing: {root!r}")
        if stat.S_ISLNK(found.st_mode) or not stat.S_ISDIR(found.st_mode):
            self._fail("root-alias",
                       f"source root not a real dir: {root!r}")

    def _read(self, root: str, mode: int, sha: str, path: str) -> tuple:
        """One guarded source read; return ``(snapshot, data)``.

        Full ancestry walk, regular-before-open, pre-lstat to fstat
        identity/mode/size bind, an exact-size binary read, post-fstat
        stability, one owned-fd close attempt per exit, the blob-SHA1 index
        check and the actual content SHA256. The leaf path never leaves
        this method as a resource handle.
        """
        leaf = os.path.join(root, *path.split("/"))
        before = self._paths.checked_path(leaf)
        if before is None:
            self._fail("leaf-missing", f"tracked file missing: {path!r}")
        self._regular(before.st_mode, path, "lstat")
        if before.st_mode & _SPECIAL:
            self._fail("leaf-special", f"special bits refused: {path!r}")
        if (mode == 0o100755) != bool(before.st_mode & stat.S_IXUSR):
            self._fail("leaf-exec",
                       f"owner-exec bit disagrees with mode: {path!r}")
        mask = stat.S_IMODE(before.st_mode)
        try:
            fd = os.open(leaf, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        except OSError as exc:
            self._fail("leaf-open", f"{path!r}: {exc}")
        try:
            data = self._consume(fd, before, path)
        except BaseException:
            self._close(fd, False)
            raise
        self._close(fd, True)
        digest = hashlib.sha1(b"blob " + str(len(data)).encode("ascii")
                              + b"\0" + data).hexdigest()
        if digest != sha:
            self._fail("blob-sha",
                       f"index sha mismatch for {path!r}: computed {digest}")
        return ({"mode": mode, "sha": sha, "path": path, "mask": mask,
                 "content_sha256": hashlib.sha256(data).hexdigest()}, data)

    def _regular(self, st_mode: int, path: str, phase: str) -> None:
        """Refuse symlink and non-regular leaves, pre- or post-open."""
        if stat.S_ISLNK(st_mode):
            self._fail("leaf-symlink", f"symlink leaf refused: {path!r}")
        if not stat.S_ISREG(st_mode):
            self._fail("leaf-not-regular",
                       f"{phase}: not a regular file: {path!r}")

    def _consume(self, fd: int, before: object, path: str) -> bytes:
        """Bind the open descriptor to the pre-lstat, then read once.

        The fstat must repeat the lstat's dev/ino/mode/size; the read
        loop makes progress or stops at EOF (never spins) and must yield
        exactly the bound size; a final fstat must still agree.
        """
        try:
            opened = os.fstat(fd)
        except OSError as exc:
            self._fail("leaf-fstat", f"{path!r}: {exc}")
        self._regular(opened.st_mode, path, "fstat")
        if (opened.st_dev, opened.st_ino) != (before.st_dev, before.st_ino) \
                or opened.st_mode != before.st_mode \
                or opened.st_size != before.st_size:
            self._fail("leaf-identity",
                       f"descriptor drifted from lstat: {path!r}")
        chunks, missing = [], before.st_size
        while missing > 0:
            try:
                chunk = os.read(fd, missing)
            except OSError as exc:
                self._fail("leaf-read", f"{path!r}: {exc}")
            if not chunk:
                break
            chunks.append(chunk)
            missing -= len(chunk)
        data = b"".join(chunks)
        if len(data) != before.st_size:
            self._fail("leaf-size", f"read {len(data)} of "
                       f"{before.st_size} bytes: {path!r}")
        try:
            after = os.fstat(fd)
        except OSError as exc:
            self._fail("leaf-postfstat", f"{path!r}: {exc}")
        if (after.st_mode, after.st_size) != (before.st_mode,
                                              before.st_size):
            self._fail("leaf-drift", f"file changed during read: {path!r}")
        return data

    def _close(self, fd: int, strict: bool) -> None:
        """Close the owned fd once; a lazy close never masks the primary."""
        try:
            os.close(fd)
        except OSError as exc:
            if strict:
                self._fail("leaf-close", f"owned fd {fd}: {exc}")
