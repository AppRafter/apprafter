# SPDX-License-Identifier: FSL-1.1-Apache-2.0
"""Fixture-only composition and regression tests for the WI-753 facade.

Coverage map (honest actual cases; the raw-NUL parse, version, inventory
and digest internals stay with the accepted sibling suites, run SEPARATELY:
paths 32 PASS + 1 explicit SKIP, protocol 27, inventory 48, mirror 37).
Proven here: the exact 12-name public surface bound to ONE paths module /
ONE protocol instance / ONE mirror instance whose own inventory is the
only one; ONE Blocked identity across the parse, path, source, mirror and
report layers; declared (never probed) version stdout cases executed
here; the full public composition raw NUL metadata -> claim -> inventory
-> hash -> mirror -> own DECLARED_FIXTURE_ONLY report with the observed
version string, an unchanged source and a 0600 report; contested-claim
winner-only listing; rename with the live old inode; duplicate, float,
missing-key and surrogate refusals plus honestly named input
preconditions; exec-bit preconditions (0755 on a plain entry refused;
group-only 0610 refused on an exec entry, accepted on a plain one; the
0755 vs 0700 owner-exec-true fingerprints differ); copy-phase snapshot
drift (exec mask 755->700 and content) through the real reread; source
ancestor alias both in plain inventory and in the copy phase through the
actual _inv.read_entry seam; cached parent alias, mirror root alias and
read-only winner kept between writes through the real _install seam;
corruption planted after the last install and refused by make_mirror's
own automatic post-confirmation checks (source mask drift, mirror mask
drift, source content flip; never manual after-the-fact re-inventory);
three G512 fresh-inode race guards on PUBLIC make_mirror with the actual
_inv.inventory/_inv.read_entry seams spied exactly in phase - work-leaf
swap before root mkdir (no mirror at all), mirror-root fresh inode
before a new nested parent, cached-parent fresh inode before a new
subdir - each keeping the live old inode and a winner-only exact
listing; the G511 failure path where the actual mirror _close seam makes
EXACTLY one (fd, False) attempt with no production retry and no
test-side fd retry; report collisions, forged slots, symlink ancestors
and selectors that create nothing outside the owned work leaf. Fresh
owned work leaves per case; tempfile fixtures and real NUL fixture bytes
only: no subprocess, Git, compiler, Cargo, Nix, env, tool, user-store,
real baseline, mutation testing or threading probes.
"""

import hashlib
import importlib.util
import json
import os
import stat
import tempfile
import types
import unittest
from unittest import mock

_HERE = os.path.dirname(os.path.abspath(__file__))
_PARENT = os.path.dirname(_HERE)
_PUBLIC = ["Blocked", "checked_path", "work_paths", "claim_work",
           "verify_claim", "publish_report", "parse_ls_files", "inventory",
           "inventory_hash", "make_mirror", "exact_version", "EXACT_VERSION"]
# Declared fixture stdout lines (previously observed tarball / cargo
# metadata shapes with one terminal LF; no live tool is ever probed).
RUSTC_LINE = "rustc 1.95.0 (598 tarball)\n"
CARGO_LINE = "cargo 1.95.0 (f2 metadata)\n"


def _load(name: str):
    """Load one scripts/ module through an anchored file location."""
    spec = importlib.util.spec_from_file_location(
        name, os.path.join(_PARENT, name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


guard = _load("notifier_baseline_guard")


class GuardCase(unittest.TestCase):
    """Owned-tempdir fixtures; every work leaf sits inside desktop/target."""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.source_root = os.path.join(self._tmp.name, "src")
        os.makedirs(os.path.join(self.source_root, "desktop", "target"))
        self.work = os.path.join(self.source_root, "desktop", "target",
                                 "guard753")

    def track(self, rel, data, git_mode):
        """Write one fixture file with its disk mask; return its record."""
        leaf = os.path.join(self.source_root, *rel.split("/"))
        parent = os.path.dirname(leaf)
        if parent and not os.path.isdir(parent):
            os.makedirs(parent)
        with open(leaf, "wb") as handle:
            handle.write(data)
        os.chmod(leaf, 0o755 if git_mode == 0o100755 else 0o644)
        sha = hashlib.sha1(b"blob " + str(len(data)).encode("ascii")
                           + b"\0" + data).hexdigest()
        return ("%o" % git_mode, sha, rel)

    def raw_ls(self, records):
        """Build fake `git ls-files -z` bytes with real NUL terminators."""
        out = b""
        for mode, sha, name in records:
            out += ("%s %s 0\t" % (mode, sha)).encode("ascii") \
                + name.encode("utf-8") + b"\0"
        return out

    def entries(self, *recs):
        """Parse fixture records through the public raw-NUL parser."""
        return guard.parse_ls_files(self.raw_ls(recs))

    def claim(self, name="guard753", report=None):
        """Claim a fresh work leaf through the public facade only."""
        self.work = os.path.join(self.source_root, "desktop", "target", name)
        return guard.claim_work(
            guard.work_paths(self.source_root, self.work, report))

    def mirror_root(self):
        """The claimed mirror slot of the current work leaf."""
        return os.path.join(self.work, "mirror")

    def refuses(self, boom, code):
        """Assert boom() raises the ONE Blocked with the exact code."""
        with self.assertRaises(guard.Blocked) as caught:
            boom()
        self.assertEqual(caught.exception.code, code)
        return caught.exception

    def swap_dir(self, path, live):
        """Replace `path` with a fresh 0700 inode; old stays at `live`."""
        os.rename(path, live)
        os.mkdir(path, 0o700)
        with open(os.path.join(path, "winner.txt"), "wb") as handle:
            handle.write(b"winner")

    def poisoned_mirror(self, recs, poison, name="guard753", after=1):
        """Run PUBLIC make_mirror with the real _install seam wrapped.

        `poison(mirror_root)` fires after the `after`-th completed
        install; returns ``(Blocked error, installed paths in order)``
        and asserts the seam actually drove the copy.
        """
        tracked = self.entries(*recs)
        owned = self.claim(name=name)
        real_install = guard._mirror._install
        done = []

        def wrapped(mirror_root, rel, data, mask):
            real_install(mirror_root, rel, data, mask)
            done.append(rel)
            if len(done) == after:
                poison(mirror_root)
        with mock.patch.object(guard._mirror, "_install",
                               side_effect=wrapped) as fake:
            with self.assertRaises(guard.Blocked) as caught:
                guard.make_mirror(self.source_root, owned, tracked)
        fake.assert_called()
        return caught.exception, done

    def test_public_surface_binds_single_instances(self):
        self.assertEqual(list(guard.__all__), _PUBLIC)
        for name in _PUBLIC[:-1]:
            self.assertTrue(callable(getattr(guard, name)), name)
        self.assertEqual(guard.EXACT_VERSION, "1.95.0")
        loaded = sorted(value.__name__ for value in vars(guard).values()
                        if isinstance(value, types.ModuleType))
        self.assertEqual(loaded, ["importlib", "notifier_baseline_mirror",
                                  "notifier_baseline_paths",
                                  "notifier_baseline_protocol", "os"])
        self.assertIs(guard.Blocked, guard._paths.Blocked)
        for name in ("checked_path", "work_paths", "claim_work",
                     "verify_claim", "publish_report"):
            self.assertIs(getattr(guard, name), getattr(guard._paths, name))
        for name in ("parse_ls_files", "exact_version"):
            self.assertIs(getattr(guard, name).__self__, guard._protocol)
        for name in ("inventory", "inventory_hash", "make_mirror"):
            self.assertIs(getattr(guard, name).__self__, guard._mirror)
        inv = guard._mirror._inv
        self.assertEqual(type(inv).__name__, "VerifiedInventory")
        self.assertIs(inv._paths, guard._paths)
        self.assertIs(inv._protocol, guard._protocol)
        self.assertIs(guard._mirror._paths, guard._paths)

    def test_one_blocked_identity_across_layers(self):
        absent = os.path.join(self._tmp.name, "absent")
        cases = (("parse", lambda: guard.parse_ls_files(b"junk")),
                 ("path", lambda: guard.work_paths("rel", "rel")),
                 ("source", lambda: guard.inventory(absent, [])),
                 ("mirror", lambda: guard.make_mirror("/other", {}, [])),
                 ("report", lambda: guard.publish_report({}, {})))
        for label, boom in cases:
            with self.subTest(layer=label):
                with self.assertRaises(guard.Blocked) as caught:
                    boom()
                self.assertIs(type(caught.exception), guard.Blocked)

    def test_version_cases_execute_here(self):
        self.assertEqual(guard.exact_version("rustc", RUSTC_LINE), "1.95.0")
        self.assertEqual(guard.exact_version("cargo", CARGO_LINE), "1.95.0")
        bad = (("rustc 1.95.01", "version-token"),
               ("rustc 1.95.0-nightly x", "version-nightly"),
               ("cargo 1.95.0", "version-tool"),
               ("rustc 1.95.0\r\n", "version-line"), ("", "version-empty"))
        for text, code in bad:
            with self.subTest(case=code):
                self.refuses(lambda text=text: guard.exact_version(
                    "rustc", text), code)

    def test_composition_to_own_declared_fixture_report(self):
        binary = bytes(range(256)) * 3
        script = b"#!/fixture\nprintf ok\n"
        recs = [self.track("docs/deep/plan v2.bin", binary, 0o100644),
                self.track("tools/run tool.sh", script, 0o100755),
                self.track("admin/hook.sh", script, 0o100755),
                self.track("setup.sh", script, 0o100755)]
        os.chmod(os.path.join(self.source_root, "docs/deep/plan v2.bin"),
                 0o666)
        os.chmod(os.path.join(self.source_root, "tools/run tool.sh"),
                 0o710)
        os.chmod(os.path.join(self.source_root, "admin/hook.sh"), 0o700)
        os.chmod(os.path.join(self.source_root, "setup.sh"), 0o755)

        def source_state():
            state = {}
            for rel in ("docs/deep/plan v2.bin", "tools/run tool.sh",
                        "admin/hook.sh", "setup.sh"):
                leaf = os.path.join(self.source_root, *rel.split("/"))
                info = os.lstat(leaf)
                with open(leaf, "rb") as handle:
                    state[rel] = (handle.read(), info.st_dev, info.st_ino,
                                  info.st_size, info.st_mode)
            return state
        tracked = self.entries(*recs)
        owned = self.claim()
        observed = guard.exact_version(
            "fixture-guard", "fixture-guard 1.95.0 owned-sandbox\n")
        self.assertEqual(observed, guard.EXACT_VERSION)
        snapshots = guard.inventory(self.source_root, tracked)
        fingerprint = guard.inventory_hash(snapshots)
        self.assertEqual(guard.inventory_hash(list(reversed(snapshots))),
                         fingerprint)
        masks = {row["path"]: row["mask"] for row in snapshots}
        self.assertEqual(masks, {"docs/deep/plan v2.bin": 0o666,
                                 "tools/run tool.sh": 0o710,
                                 "admin/hook.sh": 0o700,
                                 "setup.sh": 0o755})
        before = source_state()
        mirrored = guard.make_mirror(self.source_root, owned, tracked)
        self.assertEqual(mirrored, snapshots)
        self.assertEqual(guard.inventory_hash(mirrored), fingerprint)
        guard.verify_claim(owned)
        self.assertEqual(source_state(), before)
        self.assertEqual(sorted(os.listdir(self.mirror_root())),
                         ["admin", "docs", "setup.sh", "tools"])
        self.assertTrue(os.path.isdir(os.path.join(self.mirror_root(),
                                                   "docs", "deep")))
        for rel, mask in (("docs/deep/plan v2.bin", 0o666),
                          ("tools/run tool.sh", 0o710),
                          ("admin/hook.sh", 0o700), ("setup.sh", 0o755)):
            disk = os.path.join(self.mirror_root(), *rel.split("/"))
            self.assertEqual(stat.S_IMODE(os.lstat(disk).st_mode), mask)
        with open(os.path.join(self.mirror_root(),
                               "docs/deep/plan v2.bin"), "rb") as handle:
            self.assertEqual(handle.read(), binary)
        payload = {"status": "DECLARED_FIXTURE_ONLY", "mutantsRun": 0,
                   "killed": 0, "versionString": "Fixture " + observed,
                   "fingerprint": fingerprint}
        report = guard.publish_report(owned, payload)
        self.assertEqual(report,
                         os.path.join(self.work, "reports/report.json"))
        self.assertEqual(stat.S_IMODE(os.lstat(report).st_mode), 0o600)
        with open(report, "rb") as handle:
            blob = handle.read()
        self.assertNotIn(b"BASELINE_PASS", blob)
        self.assertIn(b'"status": "DECLARED_FIXTURE_ONLY"', blob)
        back = json.loads(blob.decode("utf-8"))
        self.assertEqual((back["mutantsRun"], back["killed"]), (0, 0))
        self.assertEqual(back["versionString"], "Fixture 1.95.0")

    def test_claim_race_and_rename_keep_winner_and_old_inode(self):
        os.makedirs(self.work, 0o700)
        with open(os.path.join(self.work, "winner.txt"), "wb") as handle:
            handle.write(b"winner")
        with self.subTest(case="contested-claim-winner-only"):
            self.refuses(lambda: self.claim(), "work-exists")
            self.assertEqual(os.listdir(self.work), ["winner.txt"])
            self.assertEqual(os.listdir(os.path.dirname(self.work)),
                             ["guard753"])
        owned = self.claim(name="guard753b")
        moved = self.work + "-moved"
        os.rename(self.work, moved)
        os.mkdir(self.work, 0o700)
        with self.subTest(case="rename-live-old-inode"):
            self.refuses(lambda: guard.verify_claim(owned), "verify-dev-ino")
        self.assertEqual(os.stat(moved).st_ino, owned["work_ino"])

    def test_duplicate_input_makes_no_mirror(self):
        tracked = self.entries(self.track("a.txt", b"one", 0o100644))
        owned = self.claim()
        self.assertEqual(os.listdir(self.work), [])
        self.refuses(lambda: guard.make_mirror(
            self.source_root, owned, [tracked[0], dict(tracked[0])]),
            "entry-duplicate")
        self.assertEqual(os.listdir(self.work), [])

    def test_input_precondition_refusals(self):
        tracked = self.entries(self.track("a.txt", b"one", 0o100644))
        absent = os.path.join(self._tmp.name, "absent")
        with self.subTest(case="missing-root"):
            self.refuses(lambda: guard.inventory(absent, tracked),
                         "root-missing")
        owned = self.claim(name="precond")
        foreign = dict(owned)
        foreign["source_root"] = os.path.join(self._tmp.name, "elsewhere")
        with self.subTest(case="foreign-source-root"):
            self.refuses(lambda: guard.make_mirror(
                self.source_root, foreign, []), "root-mismatch")

    def test_bad_entry_shapes_refused(self):
        base = self.entries(self.track("a.txt", b"x", 0o100644))[0]
        float_mode, missing = dict(base), {"mode": 0o100644, "path": "a.txt"}
        float_mode["mode"] = 100644.0
        surrogate = dict(base)
        surrogate["path"] = "bad\ud800path"
        cases = (("float", float_mode, "entry-mode"),
                 ("missing", missing, "entry-keys-missing"),
                 ("surrogate", surrogate, "entry-surrogate"))
        for label, entry, code in cases:
            with self.subTest(case=label):
                self.refuses(
                    lambda entry=entry: guard.inventory(self.source_root,
                                                        [entry]), code)

    def test_exec_bit_preconditions(self):
        sha40 = self.entries(self.track("s.txt", b"x", 0o100644))[0]["sha"]
        high = {"mode": 0o100755, "sha": sha40, "path": "p", "mask": 0o755,
                "content_sha256": hashlib.sha256(b"x").hexdigest()}
        low = dict(high, mask=0o700)
        with self.subTest(case="755-700-owner-exec-true-hash-differs"):
            self.assertNotEqual(guard.inventory_hash([high]),
                                guard.inventory_hash([low]))
        exec_disk = self.entries(self.track("s2.txt", b"x", 0o100644))
        os.chmod(os.path.join(self.source_root, "s2.txt"), 0o755)
        with self.subTest(case="index-plain-disk-0755"):
            self.refuses(
                lambda: guard.inventory(self.source_root, exec_disk),
                "leaf-exec")
        tracked = self.entries(self.track("g.sh", b"x", 0o100755))
        os.chmod(os.path.join(self.source_root, "g.sh"), 0o610)
        disk = stat.S_IMODE(os.lstat(os.path.join(self.source_root,
                                                  "g.sh")).st_mode)
        self.assertEqual(disk & stat.S_IXUSR, 0)
        self.assertNotEqual(disk & stat.S_IXGRP, 0)
        with self.subTest(case="index-exec-group-only-0610"):
            self.refuses(
                lambda: guard.inventory(self.source_root, tracked),
                "leaf-exec")
        plain = self.entries(self.track("q.bin", b"x", 0o100644))
        os.chmod(os.path.join(self.source_root, "q.bin"), 0o610)
        with self.subTest(case="group-exec-bit-accepted-on-plain"):
            snapshots = guard.inventory(self.source_root, plain)
            self.assertEqual(snapshots[0]["mask"], 0o610)

    def test_copy_phase_snapshot_drift_refused(self):
        plain = self.track("f1.txt", b"one", 0o100644)
        exec_rec = self.track("f2.txt", b"two", 0o100755)

        def drift_mask(_mirror_root):
            os.chmod(os.path.join(self.source_root, "f2.txt"), 0o700)

        def drift_content(_mirror_root):
            with open(os.path.join(self.source_root, "f2.txt"),
                      "ab") as handle:
                handle.write(b"!")
        with self.subTest(case="exec-mask-755-700-reread"):
            error, done = self.poisoned_mirror([plain, exec_rec], drift_mask,
                                               name="drift-mask")
            self.assertEqual(done, ["f1.txt"])
            self.assertEqual(error.code, "source-changed")
        with self.subTest(case="content-drift-reread"):
            error, done = self.poisoned_mirror(
                [plain, exec_rec], drift_content, name="drift-content")
            self.assertEqual(done, ["f1.txt"])
            self.assertEqual(error.code, "blob-sha")

    def test_source_ancestor_alias_refused(self):
        tracked = self.entries(self.track("d/nested.txt", b"x", 0o100644))
        hidden = os.path.join(self._tmp.name, "hidden")
        os.makedirs(hidden)
        source_dir = os.path.join(self.source_root, "d")
        os.rename(source_dir, os.path.join(hidden, "d"))
        os.symlink(os.path.join(hidden, "d"), source_dir)
        self.refuses(lambda: guard.inventory(self.source_root, tracked),
                     "ancestor-symlink")

    def test_copy_phase_source_ancestor_alias_refused(self):
        real_read = guard._mirror._inv.read_entry
        reads = []

        def aliasing_read(root, entry):
            result = real_read(root, entry)
            reads.append(entry["path"])
            if reads == ["f1.txt"]:
                live = os.path.join(self._tmp.name, "alias-live")
                os.makedirs(live)
                source_dir = os.path.join(self.source_root, "d")
                os.rename(source_dir, os.path.join(live, "d"))
                os.symlink(os.path.join(live, "d"), source_dir)
            return result
        tracked = self.entries(self.track("f1.txt", b"one", 0o100644),
                               self.track("d/nested.txt", b"x", 0o100644))
        owned = self.claim(name="copy-alias")
        with mock.patch.object(guard._mirror._inv, "read_entry",
                               side_effect=aliasing_read) as fake:
            self.refuses(lambda: guard.make_mirror(
                self.source_root, owned, tracked), "ancestor-symlink")
        fake.assert_called()
        self.assertEqual(reads, ["f1.txt"])
        self.assertEqual(os.listdir(os.path.join(self._tmp.name,
                                                 "alias-live")), ["d"])
        self.assertEqual(os.listdir(self.mirror_root()), ["f1.txt"])

    def test_cached_parent_alias_between_writes(self):
        def swap(_mirror_root):
            cached = os.path.join(self.mirror_root(), "a", "b")
            live = os.path.join(self._tmp.name, "b-live")
            os.rename(cached, live)
            os.symlink(live, cached)
        error, done = self.poisoned_mirror(
            [self.track("a/b/f1.txt", b"one", 0o100644),
             self.track("f2.txt", b"two", 0o100644)], swap,
            name="cache-alias")
        self.assertEqual(done, ["a/b/f1.txt"])
        self.assertEqual(error.code, "parent-alias")
        self.assertEqual(os.listdir(os.path.join(self._tmp.name, "b-live")),
                         ["f1.txt"])

    def test_mirror_root_alias_between_writes(self):
        live = os.path.join(self._tmp.name, "mirror-live")

        def swap(mirror_root):
            os.rename(mirror_root, live)
            os.symlink(live, mirror_root)
        error, done = self.poisoned_mirror(
            [self.track("f1.txt", b"one", 0o100644),
             self.track("f2.txt", b"two", 0o100644)], swap,
            name="root-alias")
        self.assertEqual(done, ["f1.txt"])
        self.assertEqual(error.code, "verify-slot")
        self.assertEqual(os.listdir(live), ["f1.txt"])

    def test_readonly_winner_kept_on_file_race(self):
        def plant(mirror_root):
            fd = os.open(os.path.join(mirror_root, "f2.txt"),
                         os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o400)
            os.write(fd, b"winner")
            os.close(fd)
        error, done = self.poisoned_mirror(
            [self.track("f1.txt", b"one", 0o100644),
             self.track("f2.txt", b"two", 0o100644)], plant,
            name="file-race")
        self.assertEqual(done, ["f1.txt"])
        self.assertEqual(error.code, "file-race")
        winner = os.path.join(self.mirror_root(), "f2.txt")
        with open(winner, "rb") as handle:
            self.assertEqual(handle.read(), b"winner")
        self.assertEqual(sorted(os.listdir(self.mirror_root())),
                         ["f1.txt", "f2.txt"])

    def test_automatic_postcheck_refusals_during_copy(self):
        def scenario(tag, poison, code):
            recs = [self.track(tag + "1.txt", b"one", 0o100644),
                    self.track(tag + "2.txt", b"two", 0o100755)]
            error, done = self.poisoned_mirror(recs, poison,
                                               name="post-" + tag, after=2)
            self.assertEqual(done, [tag + "1.txt", tag + "2.txt"])
            self.assertEqual(error.code, code)

        def drift_source(_mirror_root):
            os.chmod(os.path.join(self.source_root, "sa2.txt"), 0o700)

        def drift_mirror(mirror_root):
            os.chmod(os.path.join(mirror_root, "sb2.txt"), 0o700)

        def flip_source(_mirror_root):
            with open(os.path.join(self.source_root, "sc1.txt"),
                      "r+b") as handle:
                handle.write(b"X")
        with self.subTest(case="source-mask-755-700-automatic"):
            scenario("sa", drift_source, "source-drift")
        with self.subTest(case="mirror-mask-755-700-automatic"):
            scenario("sb", drift_mirror, "mirror-drift")
        with self.subTest(case="source-content-flip-automatic"):
            scenario("sc", flip_source, "blob-sha")

    def test_g512_fresh_inode_race_guards(self):
        with self.subTest(case="leaf-swap-between-inventory-and-root"):
            owned = self.claim(name="g512-leaf")
            live = self.work + "-live-old"
            real_inventory = guard._mirror._inv.inventory
            calls = []

            def swapping_inventory(root, tracked):
                result = real_inventory(root, tracked)
                calls.append(root)
                if len(calls) == 1:
                    self.swap_dir(self.work, live)
                return result
            tracked = self.entries(self.track("f1.txt", b"one", 0o100644),
                                   self.track("f2.txt", b"two", 0o100644))
            with mock.patch.object(guard._mirror._inv, "inventory",
                                   side_effect=swapping_inventory) as fake:
                self.refuses(lambda: guard.make_mirror(
                    self.source_root, owned, tracked), "verify-dev-ino")
            fake.assert_called_once()
            self.assertEqual(calls, [self.source_root])
            self.assertEqual(os.stat(live).st_ino, owned["work_ino"])
            self.assertEqual(os.listdir(self.work), ["winner.txt"])
        with self.subTest(case="mirror-root-fresh-inode-before-parent"):
            owned = self.claim(name="g512-root")
            live = os.path.join(self._tmp.name, "g512-root-live")
            real_read = guard._mirror._inv.read_entry
            reads = []

            def swapping_read(root, entry):
                result = real_read(root, entry)
                reads.append(entry["path"])
                if len(reads) == 2:
                    self.swap_dir(self.mirror_root(), live)
                return result
            tracked = self.entries(self.track("f1.txt", b"one", 0o100644),
                                   self.track("a/b/f2.txt", b"two",
                                              0o100644))
            with mock.patch.object(guard._mirror._inv, "read_entry",
                                   side_effect=swapping_read) as fake:
                self.refuses(lambda: guard.make_mirror(
                    self.source_root, owned, tracked), "root-identity")
            fake.assert_called()
            self.assertEqual(reads, ["f1.txt", "a/b/f2.txt"])
            self.assertEqual(os.listdir(live), ["f1.txt"])
            self.assertEqual(os.listdir(self.mirror_root()), ["winner.txt"])
        with self.subTest(case="cached-parent-fresh-inode-before-subdir"):
            owned = self.claim(name="g512-cache")
            live = os.path.join(self._tmp.name, "g512-cache-live")
            real_read = guard._mirror._inv.read_entry
            reads = []

            def cache_swapping_read(root, entry):
                result = real_read(root, entry)
                reads.append(entry["path"])
                if len(reads) == 2:
                    self.swap_dir(os.path.join(self.mirror_root(), "a"),
                                  live)
                return result
            tracked = self.entries(self.track("a/f1.txt", b"one",
                                              0o100644),
                                   self.track("a/b/f2.txt", b"two",
                                              0o100644))
            with mock.patch.object(guard._mirror._inv, "read_entry",
                                   side_effect=cache_swapping_read) as fake:
                self.refuses(lambda: guard.make_mirror(
                    self.source_root, owned, tracked), "parent-identity")
            fake.assert_called()
            self.assertEqual(reads, ["a/f1.txt", "a/b/f2.txt"])
            self.assertEqual(os.listdir(live), ["f1.txt"])
            self.assertEqual(os.listdir(self.mirror_root()), ["a"])
            self.assertEqual(os.listdir(
                os.path.join(self.mirror_root(), "a")), ["winner.txt"])

    def test_g511_close_attempted_exactly_once(self):
        tracked = self.entries(self.track("f1.txt", b"payload", 0o100644))
        owned = self.claim()
        real_close, attempts = guard._mirror._close, []

        def spy_close(fd, strict):
            attempts.append((fd, strict))
            real_close(fd, strict)
        with mock.patch("os.write",
                        side_effect=OSError(5, "fixture io error")) as failed:
            with mock.patch.object(guard._mirror, "_close",
                                   side_effect=spy_close) as closed:
                with self.assertRaises(guard.Blocked) as caught:
                    guard.make_mirror(self.source_root, owned, tracked)
        self.assertEqual(caught.exception.code, "file-write")
        failed.assert_called_once()
        closed.assert_called_once()
        self.assertEqual(len(attempts), 1)
        self.assertFalse(attempts[0][1])
        self.assertEqual(os.path.getsize(
            os.path.join(self.mirror_root(), "f1.txt")), 0)

    def test_report_refusals_keep_winner_and_outside_intact(self):
        owned = self.claim()
        first = guard.publish_report(owned, {"n": 1})
        with self.subTest(case="collision"):
            self.refuses(lambda: guard.publish_report(owned, {"n": 2}),
                         "report-exists")
        outside = os.path.join(self._tmp.name, "outside")
        os.makedirs(outside)
        forged = dict(owned)
        forged["report"] = os.path.join(outside, "evil.json")
        with self.subTest(case="forged-slot"):
            self.refuses(lambda: guard.publish_report(forged, {"x": 1}),
                         "report-outside")
        self.assertEqual(os.listdir(outside), [])
        with self.subTest(case="symlink-ancestor"):
            owned = self.claim(name="leaf-reports")
            live = os.path.join(self._tmp.name, "reports-live")
            os.makedirs(live)
            os.symlink(live, os.path.join(self.work, "reports"))
            self.refuses(lambda: guard.publish_report(owned, {"x": 1}),
                         "ancestor-symlink")
            self.assertEqual(os.listdir(live), [])
        with open(first, "rb") as handle:
            self.assertIn(b'"n": 1', handle.read())

    def test_report_selectors_delegated(self):
        direct = self.claim(name="leaf-a", report="direct.json")
        self.assertEqual(guard.publish_report(direct, {"n": 1}),
                         os.path.join(self.work, "direct.json"))
        nested = self.claim(name="leaf-b", report="reports/nested.json")
        self.assertEqual(guard.publish_report(nested, {"n": 2}),
                         os.path.join(self.work, "reports/nested.json"))
        for label, selector in (("absolute", "/tmp/evil.json"),
                                ("nested", "a/b/c.json"),
                                ("non-json", "x.txt")):
            with self.subTest(case=label):
                self.refuses(lambda selector=selector: guard.work_paths(
                    self.source_root, self.work, selector), "report-shape")


if __name__ == "__main__":
    unittest.main()
