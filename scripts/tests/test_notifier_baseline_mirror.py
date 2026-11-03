# SPDX-License-Identifier: FSL-1.1-Apache-2.0
"""Fixture-only guarded mirror-orchestration tests (WI-757).

Coverage map of the archived WI-755 prototype scenarios into the accepted
suites plus this module (a coverage mapping, never copied private aliases):

- raw-NUL metadata, unique complete inputs and every source-side leaf
  guard (missing, symlink alias, non-regular, special bits, exec policy,
  lstat-to-fstat identity/size bind, read drift, blob sha, snapshot shape
  and digest order) are owned by the accepted notifier_baseline_paths
  (32 PASS + 1 explicit SKIP), notifier_baseline_protocol (27) and
  notifier_baseline_inventory (48) suites; this module only re-proves the
  delegation seams into them.
- proven here: (1) delegated bad/duplicate complete input creates no
  mirror; (2) the copy-phase reread really happens and catches content,
  mask and alias drift; (3) mirror-root race, symlink alias, fresh-inode
  replacement and mode drift between writes; (4) cached-parent race,
  symlink alias and fresh-inode replacement between writes; (5) claimed
  work-leaf inode replacement between writes; (6) repeated legit nested
  parents; (7) full ordinary RW+EXEC masks, binary bytes and UTF-8
  space/tab/LF names; (8) order-independent fingerprints; (9) post-copy
  source and mirror corruption both refuse; (10) fake open/write/chmod/
  close seams, partial progress and the zero-progress stall, with any
  fake descriptor closed by the test only after unpatch (G511); (11)
  exact winner preservation for every race: no cleanup, no outside copy.

Every scenario uses owned tempfile fixtures plus the accepted paths,
protocol and inventory modules loaded once through anchored importlib;
no subprocess, Git, compiler, Cargo, Nix, env, tool, user-store, real
baseline or threading probes. Mocks hit the actual helper instance or os
seam, assert that they were called, and always delegate to real behavior.
"""

import copy
import hashlib
import importlib.util
import os
import stat
import tempfile
import unittest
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
inv_mod = _load("notifier_baseline_inventory")
mod = _load("notifier_baseline_mirror")

PROTO = proto_mod.MetadataProtocol(nbp.Blocked)


def blob_sha(data: bytes) -> str:
    """Git blob SHA1 exactly as the index stores it."""
    return hashlib.sha1(b"blob " + str(len(data)).encode("ascii")
                        + b"\0" + data).hexdigest()


def record(mode: int, sha: str, name: str) -> bytes:
    """One raw NUL ``git ls-files -z`` record for a UTF-8 name."""
    return ("%o" % mode).encode() + b" " + sha.encode() + b" 0\t" \
        + name.encode() + b"\0"


class ModuleTests(unittest.TestCase):
    """The module exposes exactly the agreed surface, anchored once."""

    def test_public_surface_is_the_agreed_api(self):
        self.assertEqual(mod.__all__, ["TrackedMirror"])
        mirror = mod.TrackedMirror(nbp, PROTO)
        self.assertTrue(callable(getattr(mirror, "make_mirror")))

    def test_inventory_sibling_loaded_anchored_once(self):
        self.assertEqual(mod._INVENTORY.__file__,
                         os.path.join(_PARENT,
                                      "notifier_baseline_inventory.py"))
        mirror = mod.TrackedMirror(nbp, PROTO)
        self.assertIs(type(mirror._inv), mod._INVENTORY.VerifiedInventory)

    def test_public_inventory_methods_are_unchanged_delegations(self):
        mirror = mod.TrackedMirror(nbp, PROTO)
        for name, args, result in [
            ("inventory", ("declared-root-only", []), []),
            ("inventory_hash", ([],), "declared-fingerprint-only"),
        ]:
            with self.subTest(method=name):
                method = getattr(mirror, name, None)
                self.assertTrue(callable(method), "the agreed public API must exist")
                with mock.patch.object(mirror._inv, name, return_value=result) as delegated:
                    self.assertIs(method(*args), result)
                delegated.assert_called_once_with(*args)
                refusal = nbp.Blocked("declared-fixture-refusal", "not a real baseline")
                with mock.patch.object(mirror._inv, name, side_effect=refusal) as delegated:
                    with self.assertRaises(nbp.Blocked) as caught:
                        method(*args)
                self.assertIs(caught.exception, refusal)
                delegated.assert_called_once_with(*args)


class ConstructorTests(unittest.TestCase):
    """Collaborator shape checks are delegated, never duplicated."""

    def test_mismatched_collaborators_are_refused(self):
        import types
        forged = types.SimpleNamespace(checked_path=nbp.checked_path,
                                       Blocked=int)
        cases = (
            (None, PROTO),
            (object(), PROTO),
            (forged, PROTO),
            (nbp, None),
            (nbp, object()),
        )
        for paths, protocol in cases:
            with self.subTest(paths=paths, protocol=protocol):
                with self.assertRaises(TypeError):
                    mod.TrackedMirror(paths, protocol)


class Base(unittest.TestCase):
    """One disposable source root, a claimed work leaf, a bound mirror."""

    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = tmp.name
        self.root = os.path.join(tmp.name, "src")
        self.outside = os.path.join(tmp.name, "outside")
        os.mkdir(self.root)
        os.mkdir(self.outside)
        self.mirror = mod.TrackedMirror(nbp, PROTO)
        self.inv = inv_mod.VerifiedInventory(nbp, PROTO)
        self.leaf = os.path.join(self.root, "desktop", "target", "wi757")
        os.makedirs(os.path.dirname(self.leaf))
        self.owned = nbp.claim_work(nbp.work_paths(self.root, self.leaf))
        self.mirror_root = self.owned["mirror"]
        self.modes = {}

    # -- fixture helpers ------------------------------------------------

    def make(self, rel: str, data: bytes = b"x", mode: int = 0o644) -> dict:
        """Create one fixture source file and its exact tracked entry."""
        leaf = os.path.join(self.root, *rel.split("/"))
        parent = os.path.dirname(leaf)
        if parent:
            os.makedirs(parent, exist_ok=True)
        with open(leaf, "wb") as handle:
            handle.write(data)
        os.chmod(leaf, mode)
        self.modes[rel] = stat.S_IMODE(os.lstat(leaf).st_mode)
        git_mode = 0o100755 if mode & stat.S_IXUSR else 0o100644
        return {"mode": git_mode, "sha": blob_sha(data), "path": rel}

    def entries(self, *items: dict) -> list:
        """Round-trip items through the real raw-NUL protocol parser."""
        raw = b"".join(record(item["mode"], item["sha"], item["path"])
                       for item in items)
        return PROTO.parse_ls_files(raw)

    def mirror_file(self, rel: str) -> str:
        return os.path.join(self.mirror_root, *rel.split("/"))

    def read(self, path: str) -> bytes:
        with open(path, "rb") as handle:
            return handle.read()

    def assertBlocked(self, func, code: str):
        """Require the ONE shared class, the exact code, nothing else."""
        with self.assertRaises(nbp.Blocked) as caught:
            func()
        self.assertIs(type(caught.exception), nbp.Blocked)
        self.assertEqual(caught.exception.code, code)
        return caught.exception

    def assertOutsideEmpty(self) -> None:
        self.assertEqual(os.listdir(self.outside), [])

    def assertSourceUntouched(self, fixtures: list) -> None:
        for item in fixtures:
            leaf = os.path.join(self.root, *item["path"].split("/"))
            self.assertEqual(blob_sha(self.read(leaf)), item["sha"])
            self.assertEqual(stat.S_IMODE(os.lstat(leaf).st_mode),
                             self.modes[item["path"]])

    def spy_reread(self, at_call: int, action):
        """Wrap the actual helper instance seam; act before real reread N."""
        real = self.mirror._inv.read_entry
        state = {"calls": 0}

        def wrapper(root, entry):
            state["calls"] += 1
            if state["calls"] == at_call:
                action(entry["path"])
            return real(root, entry)

        patcher = mock.patch.object(self.mirror._inv, "read_entry",
                                    side_effect=wrapper)
        return patcher, state

    def two_files(self):
        one = self.make("one.txt", b"first")
        two = self.make("two.txt", b"second")
        return one, two, self.entries(one, two)


class DelegatedInputTests(Base):
    """Invalid or duplicate complete input never creates the mirror."""

    def test_duplicate_tracked_path_creates_no_mirror(self):
        one = self.make("one.txt")
        tracked = [{"mode": one["mode"], "sha": one["sha"],
                    "path": "one.txt"},
                   {"mode": one["mode"], "sha": one["sha"],
                    "path": "one.txt"}]
        self.assertBlocked(lambda: self.mirror.make_mirror(
            self.root, self.owned, tracked), "entry-duplicate")
        self.assertFalse(os.path.exists(self.mirror_root))

    def test_invalid_entry_sha_creates_no_mirror(self):
        one = self.make("one.txt")
        broken = dict(one, sha="z" * 40)  # CORE dict: helper must refuse
        self.assertBlocked(lambda: self.mirror.make_mirror(
            self.root, self.owned, [broken]), "entry-sha")
        self.assertFalse(os.path.exists(self.mirror_root))

    def test_missing_source_file_creates_no_mirror(self):
        ghost = {"mode": 0o100644, "sha": blob_sha(b"ghost"),
                 "path": "ghost.txt"}
        self.assertBlocked(lambda: self.mirror.make_mirror(
            self.root, self.owned, self.entries(ghost)), "leaf-missing")
        self.assertFalse(os.path.exists(self.mirror_root))


class SuccessTests(Base):
    """Full copies preserve bytes, masks, names and the fingerprint."""

    def test_full_copy_preserves_bytes_masks_names_fingerprint(self):
        binary = bytes(range(256)) + b"\0\xff tail"
        tool = self.make("bin/tool", binary, 0o710)
        odd = self.make("docs/read me\ttab\nnl.txt",
                        "héllo wörld\n".encode("utf-8"), 0o644)
        plain = self.make("plain.txt", b"\0strictly binary\0", 0o600)
        tracked = self.entries(plain, tool, odd)  # unsorted on purpose
        real_read = self.mirror._inv.read_entry
        state = {"rereads": 0}

        def counting(root, entry):
            state["rereads"] += 1
            return real_read(root, entry)

        with mock.patch.object(self.mirror._inv, "read_entry",
                               side_effect=counting), \
                mock.patch.object(nbp, "verify_claim",
                                  wraps=nbp.verify_claim) as claim:
            snapshots = self.mirror.make_mirror(self.root, self.owned,
                                                tracked)
        self.assertEqual(state["rereads"], 3)
        # Initial claim + root mkdir + two parent mkdirs + three file writes.
        self.assertEqual(claim.call_count, 7)
        self.assertEqual([row["path"] for row in snapshots],
                         ["plain.txt", "bin/tool",
                          "docs/read me\ttab\nnl.txt"])
        self.assertEqual(stat.S_IMODE(os.lstat(self.mirror_root).st_mode),
                         0o700)
        self.assertEqual(
            stat.S_IMODE(os.lstat(self.mirror_file("bin")).st_mode), 0o700)
        for item, mode in ((plain, 0o600), (tool, 0o710), (odd, 0o644)):
            leaf = self.mirror_file(item["path"])
            self.assertEqual(self.read(leaf), self.read(
                os.path.join(self.root, *item["path"].split("/"))))
            self.assertEqual(stat.S_IMODE(os.lstat(leaf).st_mode), mode)
        mirrored = self.inv.inventory(self.mirror_root,
                                      mod.TrackedMirror._core(snapshots))
        self.assertEqual(self.inv.inventory_hash(mirrored),
                         self.inv.inventory_hash(snapshots))
        self.assertSourceUntouched((plain, tool, odd))
        self.assertOutsideEmpty()

    def test_caller_tracked_data_stays_unchanged(self):
        one = self.make("one.txt", b"stable")
        tracked = self.entries(one)
        frozen = copy.deepcopy(tracked)
        self.mirror.make_mirror(self.root, self.owned, tracked)
        self.assertEqual(tracked, frozen)
        self.assertEqual(self.read(self.mirror_file("one.txt")), b"stable")

    def test_empty_tracked_creates_only_the_exclusive_root(self):
        snapshots = self.mirror.make_mirror(self.root, self.owned, [])
        self.assertEqual(snapshots, [])
        self.assertTrue(os.path.isdir(self.mirror_root))
        self.assertEqual(os.listdir(self.mirror_root), [])
        self.assertEqual(stat.S_IMODE(os.lstat(self.mirror_root).st_mode),
                         0o700)

    def test_repeated_legit_nested_parents_are_reused(self):
        deep = self.make("a/b/c/one.txt", b"one")
        deep_too = self.make("a/b/c/two.txt", b"two")
        mid = self.make("a/b/three.txt", b"three")
        self.mirror.make_mirror(self.root, self.owned,
                                self.entries(deep, deep_too, mid))
        for rel in ("a", "a/b", "a/b/c"):
            self.assertEqual(
                stat.S_IMODE(os.lstat(self.mirror_file(rel)).st_mode),
                0o700)
        for item in (deep, deep_too, mid):
            self.assertEqual(self.read(self.mirror_file(item["path"])),
                             self.read(os.path.join(
                                 self.root, *item["path"].split("/"))))

    def test_fingerprint_is_independent_of_snapshot_order(self):
        one = self.make("one.txt", b"first")
        two = self.make("two.txt", b"second")
        snapshots = self.mirror.make_mirror(self.root, self.owned,
                                            self.entries(one, two))
        self.assertEqual(self.inv.inventory_hash(snapshots),
                         self.inv.inventory_hash(list(reversed(snapshots))))


class FrozenRowTests(Base):
    """The copy-phase reread really happens and refuses frozen drift."""

    def test_source_content_change_between_inventory_and_reread(self):
        one, two, tracked = self.two_files()
        leaf = os.path.join(self.root, "two.txt")

        def rewrite(path):
            with open(leaf, "wb") as handle:  # same length, other bytes
                handle.write(b"sec0nd")

        patcher, state = self.spy_reread(2, rewrite)
        with patcher:
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, tracked), "blob-sha")
        self.assertEqual(state["calls"], 2)
        self.assertTrue(os.path.exists(self.mirror_file("one.txt")))
        self.assertFalse(os.path.exists(self.mirror_file("two.txt")))

    def test_source_mask_change_between_inventory_and_reread(self):
        one, two, tracked = self.two_files()
        leaf = os.path.join(self.root, "two.txt")
        patcher, state = self.spy_reread(
            2, lambda path: os.chmod(leaf, 0o600))
        with patcher:
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, tracked), "source-changed")
        self.assertEqual(state["calls"], 2)
        self.assertFalse(os.path.exists(self.mirror_file("two.txt")))

    def test_copy_phase_source_alias_is_actually_reread(self):
        one, two, tracked = self.two_files()
        real = os.path.join(self.root, "two.txt")
        canary = os.path.join(self.outside, "canary.txt")
        with open(canary, "wb") as handle:
            handle.write(b"CANARY")

        def alias(path):
            os.rename(real, real + ".kept")
            os.symlink(canary, real)

        patcher, state = self.spy_reread(2, alias)
        with patcher:
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, tracked), "leaf-symlink")
        self.assertEqual(state["calls"], 2)
        self.assertEqual(self.read(canary), b"CANARY")
        self.assertFalse(os.path.exists(self.mirror_file("two.txt")))


class GuardRaceTests(Base):
    """Root, parent and claim identity hold before every write."""

    def test_mirror_root_race_keeps_winner_untouched(self):
        os.mkdir(self.mirror_root, 0o700)
        winner = self.mirror_file("winner.txt")
        with open(winner, "wb") as handle:
            handle.write(b"WINNER")
        one = self.make("one.txt")
        self.assertBlocked(lambda: self.mirror.make_mirror(
            self.root, self.owned, self.entries(one)), "mirror-exists")
        self.assertEqual(self.read(winner), b"WINNER")
        self.assertSourceUntouched((one,))
        self.assertOutsideEmpty()

    def test_root_symlink_replacement_between_writes_is_refused(self):
        one, two, tracked = self.two_files()

        def swap(path):
            os.rename(self.mirror_root, self.mirror_root + ".kept")
            os.symlink(self.outside, self.mirror_root)

        patcher, state = self.spy_reread(2, swap)
        # The accepted claim check owns slot kinds: the mirror slot is
        # now a symlink, so verify_claim refuses before the write guard.
        with patcher:
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, tracked), "verify-slot")
        self.assertEqual(state["calls"], 2)
        self.assertOutsideEmpty()
        self.assertEqual(self.read(
            os.path.join(self.mirror_root + ".kept", "one.txt")), b"first")
        self.assertFalse(os.path.exists(
            os.path.join(self.mirror_root + ".kept", "two.txt")))

    def test_root_fresh_inode_replacement_between_writes_is_refused(self):
        one, two, tracked = self.two_files()

        def swap(path):
            os.rename(self.mirror_root, self.mirror_root + ".kept")
            os.mkdir(self.mirror_root, 0o700)

        patcher, state = self.spy_reread(2, swap)
        with patcher:
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, tracked), "root-identity")
        self.assertEqual(os.listdir(self.mirror_root), [])
        self.assertEqual(self.read(
            os.path.join(self.mirror_root + ".kept", "one.txt")), b"first")

    def test_root_mode_drift_between_writes_is_refused(self):
        one, two, tracked = self.two_files()
        patcher, state = self.spy_reread(
            2, lambda path: os.chmod(self.mirror_root, 0o750))
        with patcher:
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, tracked), "root-mode")
        self.assertFalse(os.path.exists(self.mirror_file("two.txt")))

    def test_mirror_dir_race_keeps_winner_untouched(self):
        one = self.make("d/one.txt", b"first")
        tracked = self.entries(one)

        def rival(path):
            contested = self.mirror_file("d")
            os.mkdir(contested, 0o700)
            with open(os.path.join(contested, "winner.txt"), "wb") as handle:
                handle.write(b"WINNER")

        patcher, state = self.spy_reread(1, rival)
        with patcher:
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, tracked), "dir-race")
        self.assertEqual(state["calls"], 1)
        self.assertEqual(self.read(self.mirror_file("d/winner.txt")),
                         b"WINNER")
        self.assertFalse(os.path.exists(self.mirror_file("d/one.txt")))
        self.assertOutsideEmpty()

    def test_cached_parent_symlink_replacement_is_refused(self):
        one = self.make("d/one.txt", b"first")
        two = self.make("d/two.txt", b"second")
        tracked = self.entries(one, two)

        def swap(path):
            kept = self.mirror_file("d") + ".kept"
            os.rename(self.mirror_file("d"), kept)
            os.symlink(self.outside, self.mirror_file("d"))

        patcher, state = self.spy_reread(2, swap)
        with patcher:
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, tracked), "parent-alias")
        self.assertOutsideEmpty()
        self.assertEqual(self.read(
            os.path.join(self.mirror_file("d") + ".kept", "one.txt")),
            b"first")
        self.assertFalse(os.path.exists(
            os.path.join(self.mirror_file("d") + ".kept", "two.txt")))

    def test_cached_parent_fresh_inode_replacement_is_refused(self):
        one = self.make("d/one.txt", b"first")
        two = self.make("d/two.txt", b"second")
        tracked = self.entries(one, two)

        def swap(path):
            kept = self.mirror_file("d") + ".kept"
            os.rename(self.mirror_file("d"), kept)
            os.mkdir(self.mirror_file("d"), 0o700)

        patcher, state = self.spy_reread(2, swap)
        with patcher:
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, tracked), "parent-identity")
        self.assertEqual(os.listdir(self.mirror_file("d")), [])
        self.assertEqual(self.read(
            os.path.join(self.mirror_file("d") + ".kept", "one.txt")),
            b"first")

    def test_work_leaf_inode_replacement_is_refused(self):
        one, two, tracked = self.two_files()

        def swap(path):
            os.rename(self.leaf, self.leaf + ".kept")
            os.mkdir(self.leaf, 0o700)

        patcher, state = self.spy_reread(2, swap)
        with patcher:
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, tracked), "verify-dev-ino")
        self.assertEqual(os.listdir(self.leaf), [])
        self.assertEqual(self.read(
            os.path.join(self.leaf + ".kept", "mirror", "one.txt")),
            b"first")

    def test_mirror_file_race_keeps_winner_bytes(self):
        one, two, tracked = self.two_files()
        contested = self.mirror_file("two.txt")

        def rival(path):
            with open(contested, "wb") as handle:
                handle.write(b"WINNER")

        patcher, state = self.spy_reread(2, rival)
        with patcher:
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, tracked), "file-race")
        self.assertEqual(self.read(contested), b"WINNER")
        self.assertEqual(self.read(self.mirror_file("one.txt")), b"first")
        self.assertOutsideEmpty()


class PostCopyTests(Base):
    """Post-copy corruption on either side refuses the whole mirror."""

    def corrupt_after_last_chmod(self, action, code):
        """Run action once the last fchmod landed; expect refusal ``code``."""
        one, two, tracked = self.two_files()
        real = os.fchmod
        state = {"calls": 0}

        def wrapper(fd, mode):
            real(fd, mode)
            state["calls"] += 1
            if state["calls"] == 2:
                action()

        with mock.patch("os.fchmod", side_effect=wrapper):
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, tracked), code)
        self.assertEqual(state["calls"], 2)

    @staticmethod
    def overwrite(path: str, data: bytes):
        def action():
            with open(path, "wb") as handle:
                handle.write(data)
        return action

    def test_post_copy_source_content_change_refuses(self):
        leaf = os.path.join(self.root, "two.txt")
        self.corrupt_after_last_chmod(
            self.overwrite(leaf, b"sec0nd"), "blob-sha")
        self.assertTrue(os.path.exists(self.mirror_file("two.txt")))

    def test_post_copy_source_mask_change_refuses(self):
        leaf = os.path.join(self.root, "two.txt")
        self.corrupt_after_last_chmod(
            lambda: os.chmod(leaf, 0o600), "source-drift")

    def test_post_copy_mirror_content_change_refuses(self):
        leaf = self.mirror_file("one.txt")
        self.corrupt_after_last_chmod(
            self.overwrite(leaf, b"farst!"), "blob-sha")

    def test_post_copy_mirror_mask_change_refuses(self):
        leaf = self.mirror_file("one.txt")
        self.corrupt_after_last_chmod(
            lambda: os.chmod(leaf, 0o600), "mirror-drift")


class SeamTests(Base):
    """Coded failures on every owned-descriptor seam; no masked exits."""

    def test_fake_open_failure_is_coded(self):
        one, two, tracked = self.two_files()
        real = os.open

        def wrapper(path, flags, mode=0o777):
            if flags & os.O_CREAT:
                raise OSError(13, "fake open denial")
            return real(path, flags, mode)

        with mock.patch("os.open", side_effect=wrapper):
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, tracked), "file-open")
        self.assertEqual(os.listdir(self.mirror_root), [])
        self.assertOutsideEmpty()

    def test_fake_write_failure_is_coded(self):
        one = self.make("one.txt", b"first")
        with mock.patch("os.write",
                        side_effect=OSError(5, "fake write denial")):
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, self.entries(one)), "file-write")
        self.assertEqual(os.path.getsize(self.mirror_file("one.txt")), 0)

    def test_zero_write_progress_is_refused_without_spinning(self):
        one = self.make("one.txt", b"first")
        with mock.patch("os.write", return_value=0):
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, self.entries(one)), "file-stall")
        self.assertEqual(os.path.getsize(self.mirror_file("one.txt")), 0)

    def test_partial_write_progress_still_completes_the_file(self):
        one = self.make("one.txt", b"first")
        real = os.write
        state = {"calls": 0}

        def wrapper(fd, buf):
            state["calls"] += 1
            if state["calls"] == 1:
                return real(fd, buf[:1])
            return real(fd, buf)

        with mock.patch("os.write", side_effect=wrapper):
            self.mirror.make_mirror(self.root, self.owned,
                                    self.entries(one))
        self.assertEqual(self.read(self.mirror_file("one.txt")), b"first")

    def test_fake_chmod_failure_is_coded(self):
        one = self.make("one.txt", b"first")
        with mock.patch("os.fchmod",
                        side_effect=OSError(1, "fake chmod denial")):
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, self.entries(one)), "file-chmod")
        leaf = self.mirror_file("one.txt")
        self.assertEqual(os.path.getsize(leaf), len(b"first"))
        self.assertEqual(stat.S_IMODE(os.lstat(leaf).st_mode), 0o600)

    def test_close_failure_is_coded_and_own_fd_closed_after_unpatch(self):
        one, two, tracked = self.two_files()
        real_read = self.mirror._inv.read_entry
        real_close = os.close
        state = {"armed": False, "captured": []}

        def reread(root, entry):
            data = real_read(root, entry)  # real source close lands here
            if entry["path"] == two["path"]:
                state["armed"] = True
            return data

        def fake_close(fd):
            if state["armed"]:
                state["armed"] = False
                state["captured"].append(fd)
                raise OSError(5, "fake close failure")
            return real_close(fd)

        try:
            with mock.patch.object(self.mirror._inv, "read_entry",
                                   side_effect=reread), \
                    mock.patch("os.close", side_effect=fake_close):
                with self.assertRaises(nbp.Blocked) as caught:
                    self.mirror.make_mirror(self.root, self.owned, tracked)
        finally:
            for fd in state["captured"]:  # own-fd cleanup, patch is gone
                try:
                    real_close(fd)
                except OSError:
                    pass
        self.assertEqual(caught.exception.code, "file-close")
        self.assertEqual(len(state["captured"]), 1)
        self.assertEqual(os.path.getsize(self.mirror_file("two.txt")),
                         len(b"second"))


class ParentDirectoryWriteRegression(Base):
    """A refused copy must not mkdir inside an unowned replacement inode."""

    def winner(self, parent):
        os.rename(parent, parent + ".kept")
        os.mkdir(parent, 0o700)
        with open(os.path.join(parent, "winner.txt"), "wb") as handle:
            handle.write(b"owned-fixture-winner")

    def assert_winner_only(self, parent):
        self.assertEqual(os.listdir(parent), ["winner.txt"])
        self.assertEqual(self.read(os.path.join(parent, "winner.txt")),
                         b"owned-fixture-winner")

    def test_parent_work_claim_is_rechecked_before_root_mkdir(self):
        one = self.make("one.txt", b"first")
        actual_inventory = self.mirror._inv.inventory
        calls = []

        def replace_after_inventory(root, tracked):
            calls.append(root)
            snapshot = actual_inventory(root, tracked)
            if len(calls) == 1:
                self.winner(self.leaf)
            return snapshot

        with mock.patch.object(self.mirror._inv, "inventory",
                               side_effect=replace_after_inventory):
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, self.entries(one)), "verify-dev-ino")
        self.assertEqual(calls, [self.root])
        self.assert_winner_only(self.leaf)

    def test_parent_new_nested_dir_does_not_touch_replaced_root(self):
        one = self.make("one.txt", b"first")
        two = self.make("new/sub/two.txt", b"second")
        patcher, state = self.spy_reread(2, lambda _: self.winner(self.mirror_root))
        with patcher:
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, self.entries(one, two)), "root-identity")
        self.assertEqual(state["calls"], 2)
        self.assert_winner_only(self.mirror_root)
        self.assertEqual(self.read(os.path.join(self.mirror_root + ".kept", "one.txt")), b"first")

    def test_parent_new_nested_dir_does_not_touch_replaced_cached_parent(self):
        one = self.make("d/one.txt", b"first")
        two = self.make("d/new/two.txt", b"second")
        parent = self.mirror_file("d")
        patcher, state = self.spy_reread(2, lambda _: self.winner(parent))
        with patcher:
            self.assertBlocked(lambda: self.mirror.make_mirror(
                self.root, self.owned, self.entries(one, two)), "parent-identity")
        self.assertEqual(state["calls"], 2)
        self.assert_winner_only(parent)
        self.assertEqual(self.read(os.path.join(parent + ".kept", "one.txt")), b"first")


if __name__ == "__main__":  # pragma: no cover
    unittest.main()
