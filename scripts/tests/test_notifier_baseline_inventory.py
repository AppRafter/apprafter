# SPDX-License-Identifier: FSL-1.1-Apache-2.0
"""Fixture-only guarded source-inventory tests (WI-756).

Every scenario uses owned tempfile fixtures plus the accepted paths and
protocol modules loaded once through anchored importlib: a real
MetadataProtocol instance builds tracked metadata from raw NUL ls-files
records and VerifiedInventory reads only those fixture bytes. No
subprocess, no Git/compiler/Cargo/Nix probes, no user resources, no
destination writes, no real baseline and no threading; failure seams use
unittest.mock around os.open/fstat/read/close and always assert the owned
descriptor is closed exactly as coded.
"""

import hashlib
import importlib.util
import os
import stat
import tempfile
import types
import unittest
from decimal import Decimal
from unittest import mock

_HERE = os.path.dirname(os.path.abspath(__file__))
_PARENT = os.path.dirname(_HERE)


def _load(name: str):
    """Load one scripts/ module through an anchored file location."""
    spec = importlib.util.spec_from_file_location(
        name, os.path.join(_PARENT, name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


nbp = _load("notifier_baseline_paths")
proto_mod = _load("notifier_baseline_protocol")
mod = _load("notifier_baseline_inventory")

PROTO = proto_mod.MetadataProtocol(nbp.Blocked)
_SHA_A = "a" * 40
_SHA_B = "b" * 40
_HEX64 = "0123456789abcdef"
_DIGEST = _HEX64 * 4


def blob_sha(data: bytes) -> str:
    """Git blob SHA1 exactly as the index stores it."""
    return hashlib.sha1(b"blob " + str(len(data)).encode("ascii")
                        + b"\0" + data).hexdigest()


def record(mode: int, sha: str, name: str) -> bytes:
    """One raw NUL ``git ls-files -z`` record for a UTF-8 name."""
    return ("%o" % mode).encode() + b" " + sha.encode() + b" 0\t" \
        + name.encode() + b"\0"


class ModuleTests(unittest.TestCase):
    """The module exposes exactly the supervisor-agreed public surface."""

    def test_public_surface_is_the_agreed_api(self):
        self.assertEqual(mod.__all__, ["VerifiedInventory"])
        verifier = mod.VerifiedInventory(nbp, PROTO)
        for name in ("inventory", "inventory_hash", "read_entry"):
            self.assertTrue(callable(getattr(verifier, name)))


class ConstructorTests(unittest.TestCase):
    """The binding validates its two collaborators as data only."""

    def test_mismatched_collaborators_are_refused(self):
        self.assertIsNotNone(mod.VerifiedInventory(nbp, PROTO))
        cases = (
            (None, PROTO),
            (object(), PROTO),
            (types.SimpleNamespace(checked_path=nbp.checked_path), PROTO),
            (types.SimpleNamespace(checked_path=nbp.checked_path,
                                   Blocked=int), PROTO),
            (nbp, None),
            (nbp, object()),
            (nbp, types.SimpleNamespace(entry_parts=PROTO.entry_parts)),
        )
        for paths, protocol in cases:
            with self.subTest(paths=paths, protocol=protocol):
                with self.assertRaises(TypeError):
                    mod.VerifiedInventory(paths, protocol)


class Base(unittest.TestCase):
    """One disposable source-root fixture and a bound verifier."""

    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = tmp.name
        self.root = os.path.join(tmp.name, "src")
        os.mkdir(self.root)
        self.inv = mod.VerifiedInventory(nbp, PROTO)

    def make(self, rel: str, data: bytes = b"x", mode: int = 0o644) -> dict:
        """Create one fixture file and its exact tracked entry."""
        leaf = os.path.join(self.root, *rel.split("/"))
        parent = os.path.dirname(leaf)
        if parent:
            os.makedirs(parent, exist_ok=True)
        with open(leaf, "wb") as handle:
            handle.write(data)
        os.chmod(leaf, mode)
        git_mode = 0o100755 if mode & stat.S_IXUSR else 0o100644
        return {"mode": git_mode, "sha": blob_sha(data), "path": rel}

    def entries(self, *items: dict) -> list:
        """Round-trip items through the real raw-NUL protocol parser."""
        raw = b"".join(record(item["mode"], item["sha"], item["path"])
                       for item in items)
        return PROTO.parse_ls_files(raw)

    def assertBlocked(self, func, code, *args):
        """Assert the call is refused with exactly the expected code."""
        with self.assertRaises(nbp.Blocked) as caught:
            func(*args)
        self.assertEqual(caught.exception.code, code, caught.exception.detail)
        return caught.exception


class RootTests(Base):
    """Source-root validation happens before any open."""

    def test_invalid_roots_are_refused(self):
        missing = os.path.join(self.root, "gone")
        plain = os.path.join(self.tmp, "plain")
        with open(plain, "wb"):
            pass
        real = os.path.join(self.tmp, "realdir")
        os.mkdir(real)
        linked = os.path.join(self.tmp, "linked")
        os.symlink(real, linked)
        cases = (
            ("root-missing", missing),
            ("path-relative", "relative/root"),
            ("path-unnormalized", self.root + "/"),
            ("path-alias", "/" + self.root),
            ("root-alias", plain),
            ("root-alias", linked),
        )
        with mock.patch("os.open", side_effect=AssertionError("opened")):
            for code, bad in cases:
                with self.subTest(code=code):
                    self.assertBlocked(self.inv.inventory, code, bad, [])

    def test_empty_tracked_list_needs_only_a_real_root(self):
        self.assertEqual(self.inv.inventory(self.root, []), [])
        self.assertEqual(self.inv.inventory_hash([]),
                         hashlib.sha256(b"").hexdigest())


class InventoryTests(Base):
    """Positive guarded reads produce exact snapshots."""

    def test_normal_file_round_trip_exact_snapshot(self):
        data = b"hello source\n"
        entry = self.make("plain.txt", data, 0o644)
        snap = self.inv.inventory(self.root, [entry])[0]
        self.assertEqual(list(snap),
                         ["mode", "sha", "path", "mask", "content_sha256"])
        self.assertEqual(snap["mode"], 0o100644)
        self.assertEqual(snap["sha"], entry["sha"])
        self.assertEqual(snap["path"], "plain.txt")
        self.assertEqual(snap["mask"], 0o644)
        self.assertEqual(snap["content_sha256"],
                         hashlib.sha256(data).hexdigest())

    def test_executable_file_maps_to_git_exec_mode(self):
        entry = self.make("run.sh", b"#!/bin/sh\n", 0o755)
        snap = self.inv.inventory(self.root, [entry])[0]
        self.assertEqual(snap["mode"], 0o100755)
        self.assertEqual(snap["mask"], 0o755)

    def test_mask_preserves_ordinary_bits(self):
        entry = self.make("m.txt", b"m", 0o604)
        snap = self.inv.inventory(self.root, [entry])[0]
        self.assertEqual(snap["mask"], 0o604)

    def test_empty_file_binds_zero_length_blob(self):
        entry = self.make("empty.bin", b"", 0o644)
        snap = self.inv.inventory(self.root, [entry])[0]
        self.assertEqual(snap["sha"], blob_sha(b""))
        self.assertEqual(snap["content_sha256"],
                         hashlib.sha256(b"").hexdigest())

    def test_binary_content_with_nul_bytes_is_read_whole(self):
        data = bytes(range(256)) + b"\0 tail \0"
        entry = self.make("bin/fc.dat", data, 0o640)
        snap = self.inv.inventory(self.root, [entry])[0]
        self.assertEqual(snap["mask"], 0o640)
        self.assertEqual(snap["content_sha256"],
                         hashlib.sha256(data).hexdigest())

    def test_nested_path_with_space_tab_newline_is_unchanged(self):
        name = "d1/sp ace\ttab\nnl.py"
        data = b"odd name\n"
        raw = b"".join((record(0o100644, blob_sha(data), "d1/keep.txt"),
                        record(0o100644, blob_sha(data), name)))
        os.makedirs(os.path.join(self.root, "d1"))
        for rel in ("d1/keep.txt", name):
            with open(os.path.join(self.root, *rel.split("/")), "wb") as fh:
                fh.write(data)
        snaps = self.inv.inventory(self.root, PROTO.parse_ls_files(raw))
        self.assertEqual([snap["path"] for snap in snaps],
                         ["d1/keep.txt", name])

    def test_tuple_tracked_container_is_accepted(self):
        entry = self.make("t.txt", b"tuple\n")
        snaps = self.inv.inventory(self.root, (entry,))
        self.assertEqual(len(snaps), 1)
        self.assertEqual(snaps[0]["path"], "t.txt")

    def test_raw_nul_protocol_composes_full_pipeline(self):
        data = b"raw\0bytes\xff binary"
        item = self.make("bin/compose.dat", data, 0o600)
        tracked = self.entries(item)
        snaps = self.inv.inventory(self.root, tracked)
        self.assertEqual(snaps[0]["content_sha256"],
                         hashlib.sha256(data).hexdigest())
        again = self.inv.inventory(self.root, tracked)
        self.assertEqual(self.inv.inventory_hash(snaps),
                         self.inv.inventory_hash(again))

    def test_inputs_and_source_stay_immutable(self):
        data = b"stable\n"
        entry = self.make("f.txt", data, 0o644)
        frozen = dict(entry)
        before = os.listdir(self.root)
        snaps = self.inv.inventory(self.root, [entry])
        self.assertEqual(entry, frozen)
        self.assertIsNot(snaps[0], entry)
        self.assertNotIn("mask", entry)
        self.assertEqual(os.listdir(self.root), before)
        with open(os.path.join(self.root, "f.txt"), "rb") as handle:
            self.assertEqual(handle.read(), data)
        self.assertEqual(stat.S_IMODE(os.lstat(
            os.path.join(self.root, "f.txt")).st_mode), 0o644)


class TrackedInputTests(Base):
    """Tracked metadata is fully validated before any source open."""

    def test_tracked_container_types_are_strict(self):
        entry = self.make("c.txt", b"c")
        for bad in ("x", 7, None, {"mode": entry["mode"]},
                    (item for item in [entry])):
            with self.subTest(bad=type(bad).__name__):
                self.assertBlocked(self.inv.inventory, "tracked-type",
                                   self.root, bad)

    def test_entry_metadata_matrix_is_refused_before_opens(self):
        good = self.make("ok.txt", b"ok")
        base = {"mode": 0o100644, "sha": _SHA_A, "path": "late.txt"}
        cases = (
            (dict(base, mode=float(0o100644)), "entry-mode"),
            (dict(base, mode=True), "entry-mode"),
            (dict(base, mode="100644"), "entry-mode"),
            (dict(base, mode=Decimal(0o100644)), "entry-mode"),
            (dict(base, sha="a" * 39), "entry-sha"),
            (dict(base, sha="A" * 40), "entry-sha"),
            (dict(base, sha="g" * 40), "entry-sha"),
            ({"sha": _SHA_A, "path": "late.txt"}, "entry-keys-missing"),
            ({"mode": 0o100644, "sha": _SHA_A}, "entry-keys-missing"),
            (dict(base, mask=0o644), "entry-keys-extra"),
            ({0: 1, "mode": 0o100644, "sha": _SHA_A, "path": "late.txt"},
             "entry-keys-extra"),
            (dict(base, path="a/../b"), "entry-component"),
            (dict(base, path=".git/config"), "entry-component"),
            (dict(base, path="/etc/passwd"), "entry-absolute"),
            (dict(base, path="a\0b"), "entry-nul"),
            (dict(base, path="\ud800x"), "entry-surrogate"),
            ("not a dict", "item-type"),
            (None, "item-type"),
        )
        with mock.patch("os.open", side_effect=AssertionError("opened")):
            for bad, code in cases:
                with self.subTest(code=code):
                    self.assertBlocked(self.inv.inventory, code,
                                       self.root, [good, bad])

    def test_duplicate_tracked_paths_are_refused(self):
        entry = self.make("d.txt", b"d")
        self.assertBlocked(self.inv.inventory, "entry-duplicate",
                           self.root, [entry, dict(entry)])


class LeafGuardTests(Base):
    """Non-regular and aliased leaves are refused before any open."""

    def entry(self, rel: str, data: bytes = b"y") -> dict:
        return {"mode": 0o100644, "sha": blob_sha(data), "path": rel}

    def test_fifo_leaf_is_refused_before_open(self):
        os.mkfifo(os.path.join(self.root, "pipe"))
        with mock.patch("os.open", side_effect=AssertionError("opened")):
            self.assertBlocked(self.inv.inventory, "leaf-not-regular",
                               self.root, [self.entry("pipe")])

    def test_directory_leaf_is_refused_before_open(self):
        os.mkdir(os.path.join(self.root, "dir"))
        with mock.patch("os.open", side_effect=AssertionError("opened")):
            self.assertBlocked(self.inv.inventory, "leaf-not-regular",
                               self.root, [self.entry("dir")])

    def test_symlink_leaf_is_refused(self):
        os.symlink(os.path.join(self.root, "target"),
                   os.path.join(self.root, "link"))
        with mock.patch("os.open", side_effect=AssertionError("opened")):
            self.assertBlocked(self.inv.inventory, "leaf-symlink",
                               self.root, [self.entry("link")])

    def test_symlink_ancestor_is_refused(self):
        os.makedirs(os.path.join(self.root, "real"))
        with open(os.path.join(self.root, "real", "f.txt"), "wb") as fh:
            fh.write(b"real")
        os.symlink(os.path.join(self.root, "real"),
                   os.path.join(self.root, "alias"))
        with mock.patch("os.open", side_effect=AssertionError("opened")):
            self.assertBlocked(self.inv.inventory, "ancestor-symlink",
                               self.root, [self.entry("alias/f.txt")])

    def test_missing_leaf_is_refused(self):
        self.assertBlocked(self.inv.inventory, "leaf-missing",
                           self.root, [self.entry("gone.txt")])

    def test_open_uses_nofollow_and_nonblock(self):
        entry = self.make("nf.txt", b"nf")
        seen = {}
        real_open = os.open

        def spy(path, flags, *args):
            seen["flags"] = flags
            return real_open(path, flags, *args)

        with mock.patch("os.open", side_effect=spy):
            self.inv.inventory(self.root, [entry])
        self.assertTrue(seen["flags"] & os.O_NOFOLLOW)
        self.assertTrue(seen["flags"] & os.O_NONBLOCK)
        self.assertEqual(seen["flags"] & os.O_ACCMODE, os.O_RDONLY)


class ModeTests(Base):
    """Owner-exec and special-bit rules bind the mask to the git mode."""

    def prepare(self, mode: int, data: bytes) -> dict:
        leaf = os.path.join(self.root, "f.bin")
        with open(leaf, "wb") as handle:
            handle.write(data)
        os.chmod(leaf, mode)
        return {"mode": 0o100644, "sha": blob_sha(data), "path": "f.bin"}

    def test_owner_exec_bit_must_match_git_mode(self):
        cases = (
            (0o744, 0o100644, "leaf-exec"),
            (0o644, 0o100755, "leaf-exec"),
            (0o674, 0o100755, "leaf-exec"),
        )
        for mode, git_mode, code in cases:
            with self.subTest(oct(mode), git_mode=oct(git_mode)):
                entry = self.prepare(mode, b"mode rule")
                entry["mode"] = git_mode
                self.assertBlocked(self.inv.inventory, code,
                                   self.root, [entry])

    def test_special_bits_are_refused(self):
        cases = ((0o4755, "suid"), (0o2755, "sgid"), (0o1755, "sticky"))
        for mode, label in cases:
            with self.subTest(label):
                entry = self.prepare(mode, b"special")
                self.assertBlocked(self.inv.inventory, "leaf-special",
                                   self.root, [entry])


class BlobTests(Base):
    """The index sha is verified against the real blob preimage."""

    def test_preimage_failure_is_coded_without_logging_contents(self):
        data = b"secret payload \0\xff\n tail"
        leaf = os.path.join(self.root, "s.bin")
        with open(leaf, "wb") as handle:
            handle.write(data)
        entry = {"mode": 0o100644, "sha": "0" * 40, "path": "s.bin"}
        exc = self.assertBlocked(self.inv.inventory, "blob-sha",
                                 self.root, [entry])
        for fragment in (repr(data), data.hex(), data.decode("latin-1")):
            self.assertNotIn(fragment, exc.detail)

    def test_truncated_or_rewritten_content_fails_index_match(self):
        entry = self.make("w.bin", b"original bytes")
        with open(os.path.join(self.root, "w.bin"), "wb") as handle:
            handle.write(b"original bytes and more")
        self.assertBlocked(self.inv.inventory, "blob-sha",
                           self.root, [entry])


class ReadEntryTests(Base):
    """read_entry validates a single core entry and returns bytes+snapshot."""

    def test_read_entry_returns_bytes_and_exact_snapshot(self):
        data = b"payload bytes"
        item = self.make("r.txt", data, 0o640)
        got, snap = self.inv.read_entry(self.root, item)
        self.assertEqual(got, data)
        self.assertEqual(snap, self.inv.inventory(self.root, [item])[0])
        self.assertEqual(snap["mask"], 0o640)

    def test_snapshot_entry_is_not_a_core_entry(self):
        item = self.make("r.txt", b"x")
        full = self.inv.inventory(self.root, [item])[0]
        self.assertBlocked(self.inv.read_entry, "entry-keys-extra",
                            self.root, full)

    def test_copy_read_rewalks_an_ancestor_after_a_valid_inventory(self):
        item = self.make("dir/r.txt", b"same bytes")
        self.inv.inventory(self.root, [item])
        kept = os.path.join(self.root, "kept-dir")
        os.rename(os.path.join(self.root, "dir"), kept)
        os.symlink(kept, os.path.join(self.root, "dir"))
        with mock.patch("os.open", wraps=os.open) as opened:
            self.assertBlocked(self.inv.read_entry, "ancestor-symlink",
                               self.root, item)
        opened.assert_not_called()

    def test_copy_read_binds_the_real_opened_fixture_descriptor(self):
        item = self.make("first.txt", b"same bytes")
        other = self.make("other.txt", b"same bytes")
        first_path = os.path.join(self.root, item["path"])
        other_path = os.path.join(self.root, other["path"])
        self.assertNotEqual(os.lstat(first_path).st_ino,
                            os.lstat(other_path).st_ino)
        real_open, real_close = os.open, os.close

        def redirect(path, flags):
            self.assertEqual(path, first_path)
            return real_open(other_path, flags)

        with mock.patch("os.open", side_effect=redirect) as opened:
            with mock.patch("os.close", side_effect=real_close) as closer:
                self.assertBlocked(self.inv.read_entry, "leaf-identity",
                                   self.root, item)
        opened.assert_called_once()
        closer.assert_called_once()

    def test_copy_read_post_fstat_error_closes_the_owned_fd(self):
        item = self.make("r.txt", b"payload")
        first = os.lstat(os.path.join(self.root, item["path"]))
        with mock.patch("os.fstat", side_effect=[first, OSError(5, "fixture poststat")]) as stats:
            with mock.patch("os.close", side_effect=os.close) as closer:
                self.assertBlocked(self.inv.read_entry, "leaf-postfstat",
                                   self.root, item)
        self.assertEqual(stats.call_count, 2)
        closer.assert_called_once()

    def test_copy_read_consumes_progressing_partial_chunks(self):
        data = b"partial chunks are not an early EOF"
        item = self.make("chunks.txt", data)
        real_read = os.read
        with mock.patch("os.read", side_effect=lambda fd, size: real_read(fd, min(size, 2))) as read:
            got, snapshot = self.inv.read_entry(self.root, item)
        self.assertGreater(read.call_count, 1)
        self.assertEqual(got, data)
        self.assertEqual(snapshot["content_sha256"], hashlib.sha256(data).hexdigest())


class HashTests(Base):
    """inventory_hash is strict, stable, order-free and sensitive."""

    def entry(self, path: str, mode: int = 0o100644, mask: int = 0o644,
              sha: str = _SHA_A, digest: str = _DIGEST) -> dict:
        return {"mode": mode, "sha": sha, "path": path, "mask": mask,
                "content_sha256": digest}

    def test_hash_format_is_length_prefixed_and_sorted(self):
        rows = (
            (b"a.txt", b"100755", _SHA_B.encode(), b"755", (b"0" * 64)
             .replace(b"0", b"d")),
            (b"z.txt", b"100644", _SHA_A.encode(), b"644",
             _DIGEST.encode()),
        )
        sink = b""
        for row in rows:
            for field in row:
                sink += len(field).to_bytes(4, "big") + field
        snapshot = [self.entry("z.txt"),
                    self.entry("a.txt", mode=0o100755, mask=0o755,
                               sha=_SHA_B, digest="d" * 64)]
        self.assertEqual(self.inv.inventory_hash(snapshot),
                         hashlib.sha256(sink).hexdigest())

    def test_hash_is_order_stable_and_does_not_mutate_input(self):
        first = self.entry("a.txt")
        second = self.entry("z.txt")
        pair = [second, first]
        digest = self.inv.inventory_hash(pair)
        self.assertEqual(digest, self.inv.inventory_hash([first, second]))
        self.assertEqual(pair, [second, first])

    def test_hash_changes_with_content_mask_exec_and_path(self):
        base = self.inv.inventory_hash([self.entry("a.txt")])
        variants = (
            ("content", [self.entry("a.txt", digest="1" * 64)]),
            ("rw-mask", [self.entry("a.txt", mask=0o600)]),
            ("exec", [self.entry("a.txt", mode=0o100755, mask=0o755)]),
            ("path", [self.entry("b.txt")]),
            ("sha", [self.entry("a.txt", sha=_SHA_B)]),
        )
        for label, snapshot in variants:
            with self.subTest(label):
                self.assertNotEqual(self.inv.inventory_hash(snapshot), base)

    def test_consistent_exec_mask_is_accepted(self):
        digest = self.inv.inventory_hash(
            [self.entry("e.sh", mode=0o100755, mask=0o700)])
        self.assertEqual(len(digest), 64)

    def test_snapshot_container_types_are_strict(self):
        for bad in (None, "x", 7, {"a": 1}, (item for item in [])):
            with self.subTest(bad=type(bad).__name__):
                self.assertBlocked(self.inv.inventory_hash, "snap-type", bad)

    def test_snapshot_entry_matrix_is_refused(self):
        good = self.entry("p")
        cases = (
            (dict(good, mask=True), "snap-mask"),
            (dict(good, mask=float(0o644)), "snap-mask"),
            (dict(good, mask="644"), "snap-mask"),
            (dict(good, mask=-1), "snap-mask"),
            (dict(good, mask=0o10000), "snap-mask"),
            (dict(good, mask=0o755), "snap-exec"),
            (dict(good, mode=0o100755, mask=0o644), "snap-exec"),
            (dict(good, content_sha256="B" * 64), "snap-digest"),
            (dict(good, content_sha256="b" * 63), "snap-digest"),
            (dict(good, content_sha256="g" * 64), "snap-digest"),
            (dict(good, content_sha256=None), "snap-digest"),
            (dict(good, sha="a" * 39), "entry-sha"),
            (dict(good, mode=float(0o100644)), "entry-mode"),
            (dict(good, path="a/../b"), "snap-component"),
            (dict(good, path=".git/x"), "snap-component"),
            (dict(good, path="/etc/x"), "snap-absolute"),
            (dict(good, path="\ud800x"), "snap-surrogate"),
            (dict(good, path="a\0b"), "snap-nul"),
            ({key: value for key, value in good.items() if key != "mask"},
             "entry-keys-missing"),
            (dict(good, extra=1), "entry-keys-extra"),
            ("nope", "item-type"),
            (None, "item-type"),
        )
        for bad, code in cases:
            with self.subTest(code=code):
                self.assertBlocked(self.inv.inventory_hash, code, [bad])

    def test_duplicate_snapshot_paths_are_refused(self):
        entry = self.entry("dup")
        self.assertBlocked(self.inv.inventory_hash, "snap-duplicate",
                           [entry, dict(entry)])


class SeamTests(Base):
    """FD seams are coded, close the owned descriptor and never leak."""

    def setUp(self) -> None:
        super().setUp()
        self.data = b"seam bytes !!"
        self.entry = self.make("s.txt", self.data, 0o644)
        self.leaf = os.path.join(self.root, "s.txt")

    def wrap_close(self):
        return mock.patch("os.close", side_effect=os.close)

    def test_open_failure_is_coded_and_closes_nothing(self):
        with mock.patch("os.open", side_effect=OSError(5, "boom")), \
                mock.patch("os.close") as closer:
            self.assertBlocked(self.inv.inventory, "leaf-open",
                               self.root, [self.entry])
        closer.assert_not_called()

    def test_fstat_failure_closes_the_fake_fd_exactly_once(self):
        with mock.patch("os.open", return_value=42), \
                mock.patch("os.fstat", side_effect=OSError(5, "boom")), \
                mock.patch("os.close") as closer:
            self.assertBlocked(self.inv.inventory, "leaf-fstat",
                               self.root, [self.entry])
        closer.assert_called_once_with(42)

    def test_read_failure_is_coded_and_closes_the_owned_fd(self):
        with mock.patch("os.read", side_effect=OSError(5, "io")), \
                self.wrap_close() as closer:
            self.assertBlocked(self.inv.inventory, "leaf-read",
                               self.root, [self.entry])
        self.assertEqual(closer.call_count, 1)
        self.assertIsInstance(closer.call_args[0][0], int)

    def test_short_read_is_refused_as_a_size_mismatch(self):
        with mock.patch("os.read", side_effect=[b"ab", b""]), \
                self.wrap_close() as closer:
            self.assertBlocked(self.inv.inventory, "leaf-size",
                               self.root, [self.entry])
        self.assertEqual(closer.call_count, 1)

    def test_identity_bind_refuses_a_different_inode(self):
        real = list(os.lstat(self.leaf))
        real[1] += 1
        with mock.patch("os.fstat", return_value=os.stat_result(real)), \
                self.wrap_close() as closer:
            self.assertBlocked(self.inv.inventory, "leaf-identity",
                               self.root, [self.entry])
        self.assertEqual(closer.call_count, 1)

    def test_post_read_drift_is_refused_and_fd_closed(self):
        first = list(os.lstat(self.leaf))
        drifted = list(os.lstat(self.leaf))
        drifted[6] += 1
        with mock.patch("os.fstat", side_effect=[os.stat_result(first),
                                                 os.stat_result(drifted)]), \
                self.wrap_close() as closer:
            self.assertBlocked(self.inv.inventory, "leaf-drift",
                               self.root, [self.entry])
        self.assertEqual(closer.call_count, 1)

    def test_close_failure_on_success_is_coded(self):
        real_close, retained = os.close, []

        def fail_close(fd):
            retained.append(fd)
            raise OSError(9, "fixture bad close")

        try:
            with mock.patch("os.close", side_effect=fail_close) as closer:
                self.assertBlocked(self.inv.inventory, "leaf-close",
                                   self.root, [self.entry])
            closer.assert_called_once()
        finally:
            for fd in retained:
                real_close(fd)  # Only the known fixture fd retained by this fake.

    def test_close_failure_never_masks_the_primary_error(self):
        real_close, retained = os.close, []

        def fail_close(fd):
            retained.append(fd)
            raise OSError(9, "fixture bad close")

        try:
            with mock.patch("os.read", side_effect=OSError(5, "fixture io")) as read:
                with mock.patch("os.close", side_effect=fail_close) as closer:
                    self.assertBlocked(self.inv.inventory, "leaf-read",
                                       self.root, [self.entry])
            read.assert_called_once()
            closer.assert_called_once()
        finally:
            for fd in retained:
                real_close(fd)  # Test-only cleanup, never a product close retry.

    def test_same_inode_hardlink_reads_identically(self):
        entry = self.make("h.txt", b"same bytes", 0o644)
        os.link(os.path.join(self.root, "h.txt"),
                os.path.join(self.root, "h2.txt"))
        snaps = self.inv.inventory(self.root,
                                   [entry, dict(entry, path="h2.txt")])
        self.assertEqual(snaps[0]["content_sha256"],
                         snaps[1]["content_sha256"])
        self.assertEqual([snap["path"] for snap in snaps],
                         ["h.txt", "h2.txt"])


if __name__ == "__main__":
    unittest.main()
