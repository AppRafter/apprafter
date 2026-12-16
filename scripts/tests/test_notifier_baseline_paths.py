# SPDX-License-Identifier: FSL-1.1-Apache-2.0
"""Fixture-only unit tests for the guarded baseline path module (WI-745).

Every scenario runs inside tempfile.TemporaryDirectory fixtures: no
subprocess, no Git/compiler/Cargo/Nix probes, no user resources, no real
baseline and no mutant claims. Only owned fixture paths are ever touched,
and the module under test is the sole project import.
"""

import json
import importlib.util
import os
import stat
import tempfile
import unittest
from unittest import mock

_MODULE_FILE = os.path.join(
    os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
    "notifier_baseline_paths.py")
_SPEC = importlib.util.spec_from_file_location("notifier_baseline_paths",
                                               _MODULE_FILE)
nbp = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(nbp)


class Base(unittest.TestCase):
    """A disposable fake source root shaped like <src>/desktop/target."""

    def setUp(self) -> None:
        self.src, self.work = self.fresh()

    def fresh(self, leaf="wi745-run"):
        """Return (source_root, work_dir) inside one fresh temp fixture."""
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        src = os.path.join(tmp.name, "src")
        os.makedirs(os.path.join(src, "desktop", "target"))
        return src, os.path.join(src, "desktop", "target", leaf)

    def claim(self, report=None):
        """Derive paths for self.work and claim them."""
        return nbp.claim_work(nbp.work_paths(self.src, self.work, report))

    def assertBlocked(self, func, code, *args):
        """Assert the call is refused with exactly the expected code."""
        with self.assertRaises(nbp.Blocked) as caught:
            func(*args)
        self.assertEqual(caught.exception.code, code, caught.exception.detail)
        return caught.exception


class CheckedPathTests(Base):
    def test_lexical_traversal_and_alias_forms_are_refused(self):
        cases = (
            ("rel/path", "path-relative"),
            ("a\0b", "path-nul"),
            (self.target_join("/../target/x"), "path-unnormalized"),
            ("/" + self.target_join("/x"), "path-alias"),
            (self.target_join("//x"), "path-unnormalized"),
            (self.target_join("/x/"), "path-unnormalized"),
            ("/", "path-root"),
        )
        for bad, code in cases:
            with self.subTest(bad=bad):
                self.assertBlocked(nbp.checked_path, code, bad)

    def target_join(self, suffix):
        return os.path.join(self.src, "desktop", "target") + suffix

    def test_missing_leaf_is_none_but_missing_intermediate_is_blocked(self):
        self.assertIsNone(nbp.checked_path(self.work))
        deep = os.path.join(self.src, "desktop", "target", "nope", "leaf")
        self.assertBlocked(nbp.checked_path, "ancestor-missing", deep)

    def test_existing_leaf_stat_and_alias_intermediates_are_refused(self):
        os.mkdir(self.work)
        st = nbp.checked_path(self.work)
        self.assertTrue(stat.S_ISDIR(st.st_mode))
        victim = os.path.join(self.src, "victim")
        os.mkdir(victim)
        alias = os.path.join(self.src, "desktop", "target", "alias")
        os.symlink(victim, alias)
        self.assertBlocked(nbp.checked_path, "ancestor-symlink",
                           os.path.join(alias, "x"))
        plain = os.path.join(self.src, "desktop", "target", "plain")
        with open(plain, "w", encoding="utf-8") as fh:
            fh.write("x")
        self.assertBlocked(nbp.checked_path, "ancestor-not-dir",
                           os.path.join(plain, "x"))


class WorkPathsTests(Base):
    def test_slots_are_derived_purely(self):
        before = sorted(os.listdir(os.path.dirname(self.work)))
        paths = nbp.work_paths(self.src, self.work)
        self.assertEqual(sorted(paths), [
            "build", "log_dir", "mirror", "report", "source_root", "work"])
        self.assertEqual(paths["source_root"], self.src)
        self.assertEqual(paths["work"], self.work)
        self.assertEqual(paths["mirror"], os.path.join(self.work, "mirror"))
        self.assertEqual(paths["build"], os.path.join(self.work, "build"))
        self.assertEqual(paths["log_dir"], os.path.join(self.work, "logs"))
        self.assertEqual(paths["report"],
                         os.path.join(self.work, "reports", "report.json"))
        self.assertEqual(sorted(os.listdir(os.path.dirname(self.work))), before)

    def test_scope_is_strictly_desktop_target_descendants(self):
        for bad in (self.src,
                    self.src + "/desktop",
                    self.src + "/desktop/target",
                    self.src + "/desktop/run",
                    self.src + "/target/run",
                    self.src + "/arbitrary",
                    os.path.join(tempfile.gettempdir(), "elsewhere")):
            with self.subTest(bad=bad):
                self.assertBlocked(nbp.work_paths, "work-outside-scope",
                                   self.src, bad)

    def test_source_root_must_be_a_real_directory(self):
        ghost = os.path.join(self.src, "ghost")
        self.assertBlocked(nbp.work_paths, "source-missing", ghost,
                           os.path.join(ghost, "desktop", "target", "w"))

    def test_renamed_desktop_to_symlink_is_refused_at_validation(self):
        desktop = os.path.join(self.src, "desktop")
        real = os.path.join(self.src, "desktop-real")
        os.rename(desktop, real)
        os.symlink(real, desktop)
        self.assertBlocked(nbp.work_paths, "ancestor-symlink", self.src,
                           self.work)


class ReportShapeTests(Base):
    def test_custom_names_resolve_direct_or_under_reports(self):
        direct = nbp.work_paths(self.src, self.work, "safe.report.json")
        self.assertEqual(direct["report"],
                         os.path.join(self.work, "safe.report.json"))
        nested = nbp.work_paths(self.src, self.work, "reports/keep.json")
        self.assertEqual(nested["report"],
                         os.path.join(self.work, "reports", "keep.json"))

    def test_reserved_and_deeper_layouts_are_refused(self):
        for bad in ("mirror/r.json", "build/r.json", "logs/r.json",
                    "reports/a/r.json", "a/b/r.json", "plain", ".json",
                    ".hidden.json", "reports/.", "reports/..", "/abs/r.json",
                    "reports//r.json", "reports/", "", "re\0ports/r.json",
                    "safe\0.report.json"):
            with self.subTest(bad=bad):
                self.assertBlocked(nbp.work_paths, "report-shape",
                                   self.src, self.work, bad)


class ClaimTests(Base):
    def test_happy_claim_records_identity_and_mode(self):
        owned = self.claim()
        self.assertTrue(os.path.isdir(self.work))
        st = os.lstat(self.work)
        self.assertEqual(stat.S_IMODE(st.st_mode), 0o700)
        self.assertEqual(owned["work_dev"], st.st_dev)
        self.assertEqual(owned["work_ino"], st.st_ino)
        self.assertEqual(owned["work_mode"], 0o700)

    def test_claim_reconstructs_and_refuses_forged_slots(self):
        paths = nbp.work_paths(self.src, self.work)
        forgeries = (
            ("mirror", os.path.join(self.work, "m2"), "paths-forged"),
            ("build", os.path.join(self.work, "b2"), "paths-forged"),
            ("log_dir", os.path.join(self.src, "logs"), "paths-forged"),
            ("report", os.path.join(self.src, "r.json"), "report-outside"),
        )
        for key, forged, code in forgeries:
            with self.subTest(key=key):
                broken = dict(paths)
                broken[key] = forged
                self.assertBlocked(nbp.claim_work, code, broken)
        other = os.path.join(self.src, "desktop", "target", "other")
        swapped = dict(paths)
        swapped["work"] = other
        swapped["report"] = os.path.join(other, "reports", "report.json")
        self.assertBlocked(nbp.claim_work, "paths-forged", swapped)

    def test_claim_refuses_existing_leaf_and_preserves_its_files(self):
        os.makedirs(os.path.join(self.work, "mirror"))
        winner = os.path.join(self.work, "mirror", "winner")
        with open(winner, "w", encoding="utf-8") as fh:
            fh.write("winner-bytes-745")
        self.assertBlocked(nbp.claim_work, "work-exists",
                           nbp.work_paths(self.src, self.work))
        with open(winner, "rb") as fh:
            self.assertEqual(fh.read(), b"winner-bytes-745")
        self.assertFalse(
            os.path.exists(os.path.join(self.work, "reports", "report.json")))

    def test_mocked_claim_race_preserves_the_contested_winner(self):
        real_mkdir = os.mkdir
        winner = os.path.join(self.work, "winner.dat")

        def race(path, mode=0o777):
            self.assertEqual(path, self.work)
            real_mkdir(path, mode)
            with open(winner, "wb") as handle:
                handle.write(b"claim-race-winner")
            raise FileExistsError(17, "race", path)

        seam = mock.patch.object(nbp.os, "mkdir", side_effect=race)
        with seam as fake_mkdir:
            self.assertBlocked(nbp.claim_work, "claim-race",
                               nbp.work_paths(self.src, self.work))
        self.assertTrue(fake_mkdir.called)
        with open(winner, "rb") as handle:
            self.assertEqual(handle.read(), b"claim-race-winner")
        self.assertEqual(os.listdir(self.work), ["winner.dat"])

    def test_claim_refuses_missing_intermediate(self):
        deep = os.path.join(self.src, "desktop", "target", "later", "leaf")
        self.assertBlocked(nbp.work_paths, "ancestor-missing", self.src, deep)
        os.mkdir(os.path.dirname(deep))
        paths = nbp.work_paths(self.src, deep)
        os.rmdir(os.path.dirname(deep))
        self.assertBlocked(nbp.claim_work, "ancestor-missing", paths)


class VerifyTests(Base):
    def test_verify_accepts_a_fresh_claim(self):
        self.assertIsNone(nbp.verify_claim(self.claim()))

    def test_verify_refuses_mode_drift(self):
        owned = self.claim()
        os.chmod(self.work, 0o755)
        self.assertBlocked(nbp.verify_claim, "verify-mode", owned)

    def test_verify_refuses_recreated_leaf_identity(self):
        owned = self.claim()
        original = os.lstat(self.work)
        moved = self.work + "-original"
        os.rename(self.work, moved)
        os.mkdir(self.work, 0o700)
        kept = os.lstat(moved)
        self.assertEqual((original.st_dev, original.st_ino),
                         (kept.st_dev, kept.st_ino))
        self.assertNotEqual(original.st_ino, os.lstat(self.work).st_ino)
        self.assertBlocked(nbp.verify_claim, "verify-dev-ino", owned)

    def test_verify_refuses_lost_leaf(self):
        owned = self.claim()
        os.rmdir(self.work)
        self.assertBlocked(nbp.verify_claim, "verify-gone", owned)

    def test_verify_refuses_renamed_parent_symlink_despite_same_inode(self):
        owned = self.claim()
        target_real = os.path.join(self.src, "desktop", "target-real")
        os.rename(os.path.join(self.src, "desktop", "target"), target_real)
        os.symlink(target_real, os.path.join(self.src, "desktop", "target"))
        self.assertBlocked(nbp.verify_claim, "target-alias", owned)

    def test_verify_refuses_symlink_leaf_file_leaf_and_forged_dict(self):
        owned = self.claim()
        real = self.work + "-real"
        os.rename(self.work, real)
        os.symlink(real, self.work)
        self.assertBlocked(nbp.verify_claim, "work-alias", owned)
        os.unlink(self.work)
        os.rename(real, self.work)
        os.rmdir(self.work)
        with open(self.work, "w", encoding="utf-8") as fh:
            fh.write("not a dir")
        self.assertBlocked(nbp.verify_claim, "verify-identity", owned)
        broken = dict(owned)
        broken["log_dir"] = os.path.join(self.src, "elsewhere", "logs")
        self.assertBlocked(nbp.verify_claim, "paths-forged", broken)


class PublishTests(Base):
    def test_publish_writes_exclusive_json_reports(self):
        for name, suffix in ((None, "reports/report.json"),
                             ("safe.report.json", "safe.report.json"),
                             ("reports/keep.json", "reports/keep.json")):
            with self.subTest(name=name):
                src, work = self.fresh()
                owned = nbp.claim_work(nbp.work_paths(src, work, name))
                path = nbp.publish_report(owned, {"ok": [1]})
                self.assertEqual(path, os.path.join(work, *suffix.split("/")))
                self.assertEqual(stat.S_IMODE(os.lstat(path).st_mode), 0o600)
                reports_dir = os.path.join(work, "reports")
                if os.path.isdir(reports_dir):
                    self.assertEqual(
                        stat.S_IMODE(os.lstat(reports_dir).st_mode), 0o700)
                with open(path, encoding="utf-8") as fh:
                    self.assertEqual(json.load(fh), {"ok": [1]})

    def test_payload_is_serialized_before_any_directory_is_created(self):
        owned = self.claim()
        self.assertBlocked(nbp.publish_report, "report-payload", owned,
                           object())
        self.assertFalse(os.path.exists(os.path.join(self.work, "reports")))

    def test_existing_report_is_never_overwritten(self):
        owned = self.claim()
        path = nbp.publish_report(owned, {"n": 1})
        self.assertBlocked(nbp.publish_report, "report-exists", owned,
                           {"n": 2})
        with open(path, encoding="utf-8") as fh:
            self.assertEqual(json.load(fh), {"n": 1})

    def test_reports_alias_outside_work_is_refused_and_victim_kept(self):
        victim = os.path.join(self.src, "victim-dir")
        os.mkdir(victim)
        sentinel = os.path.join(victim, "sentinel")
        with open(sentinel, "w", encoding="utf-8") as fh:
            fh.write("keep")
        owned = self.claim()
        os.symlink(victim, os.path.join(self.work, "reports"))
        self.assertBlocked(nbp.publish_report, "ancestor-symlink", owned,
                           {"x": 1})
        with open(sentinel, encoding="utf-8") as fh:
            self.assertEqual(fh.read(), "keep")
        self.assertEqual(os.listdir(victim), ["sentinel"])

    def test_reports_mkdir_race_is_refused_and_winner_kept(self):
        owned = self.claim()
        reports = os.path.join(self.work, "reports")
        winner = os.path.join(reports, "winner.dat")
        real_mkdir = os.mkdir

        def race(path, mode=0o777):
            self.assertEqual(path, reports)
            real_mkdir(path, mode)
            with open(winner, "wb") as handle:
                handle.write(b"mkdir-winner-bytes")
            raise FileExistsError(17, "won", path)

        with mock.patch.object(nbp.os, "mkdir", side_effect=race) as mk:
            self.assertBlocked(nbp.publish_report, "reports-race", owned,
                               {"x": 1})
        self.assertTrue(mk.called)
        with open(winner, "rb") as fh:
            self.assertEqual(fh.read(), b"mkdir-winner-bytes")
        self.assertEqual(os.listdir(reports), ["winner.dat"])

    def test_open_race_loser_preserves_winner_bytes(self):
        owned = self.claim()
        os.mkdir(os.path.join(self.work, "reports"))
        contested = owned["report"]
        real_open = os.open

        def race(path, flags, mode=0o777):
            self.assertEqual(path, contested)
            with os.fdopen(real_open(path, flags, mode), "wb") as handle:
                handle.write(b"open-race-winner-bytes")
            raise FileExistsError(17, "won", path)

        with mock.patch.object(nbp.os, "open", side_effect=race) as op:
            self.assertBlocked(nbp.publish_report, "report-race", owned,
                               {"x": 1})
        self.assertTrue(op.called)
        with open(contested, "rb") as fh:
            self.assertEqual(fh.read(), b"open-race-winner-bytes")
        self.assertEqual(os.listdir(os.path.dirname(contested)), ["report.json"])

    def test_report_close_failure_is_coded_at_fdopen_seam(self):
        owned = self.claim()
        stream = mock.MagicMock()
        stream.__enter__.return_value = stream
        stream.__exit__.side_effect = OSError(5, "injected close failure")
        with mock.patch.object(nbp.os, "fdopen", return_value=stream) as fd:
            try:
                self.assertBlocked(nbp.publish_report, "report-io", owned,
                                   {"x": 1})
            finally:
                if fd.called:
                    os.close(fd.call_args.args[0])
        self.assertTrue(fd.called)
        self.assertTrue(stream.write.called)
        self.assertTrue(stream.__exit__.called)

    def test_post_mkdir_lstat_failure_is_coded(self):
        owned = self.claim()
        reports = os.path.join(self.work, "reports")
        real_lstat = os.lstat
        seen = []

        def flaky(path, *args, **kwargs):
            if path == reports and os.path.isdir(reports):
                seen.append(path)
                raise OSError(5, "injected post-mkdir lstat failure")
            return real_lstat(path, *args, **kwargs)

        with mock.patch.object(nbp.os, "lstat", side_effect=flaky):
            self.assertBlocked(nbp.publish_report, "reports-lstat", owned,
                               {"x": 1})
        self.assertTrue(seen)
        self.assertTrue(os.path.isdir(reports))
        self.assertFalse(os.path.exists(os.path.join(reports, "report.json")))

    def test_publish_refuses_forged_ownership_without_writing(self):
        owned = self.claim()
        broken = dict(owned)
        broken["log_dir"] = os.path.join(self.src, "elsewhere", "logs")
        self.assertBlocked(nbp.publish_report, "paths-forged", broken, {"x": 1})
        missing = dict(owned)
        del missing["work_ino"]
        self.assertBlocked(nbp.publish_report, "verify-dev-ino", missing,
                           {"x": 1})
        self.assertEqual(os.listdir(self.work), [])


class VersionRehomeTests(Base):
    """The compiler-version protocol is intentionally NOT in this module."""

    def test_version_api_is_not_in_the_path_module(self):
        self.assertFalse(hasattr(nbp, "exact_version"))
        self.assertFalse(hasattr(nbp, "EXACT_VERSION"))

    @unittest.skip(
        "exact_version + real-stdout metadata/near-miss fixtures are rehomed "
        "to the WI-746 protocol facade; deferred explicitly, never a pass")
    def test_exact_version_fixtures_deferred_to_wi746(self):
        raise AssertionError("skipped placeholder must never run")


class ParentReportProtocolRegression(Base):
    """Declared compiler stdout and owned filesystem failures only."""

    def test_parent_report_write_oserror_is_coded(self):
        """Migrated to the actual buffered-IO seam (fdopen/write/close)."""
        owned = self.claim()
        stream = mock.MagicMock()
        stream.__enter__.return_value = stream
        stream.__exit__.return_value = False
        stream.write.side_effect = OSError(28, "fixture disk-full")
        with mock.patch.object(nbp.os, "fdopen",
                                return_value=stream) as fake_fdopen:
            try:
                with self.assertRaises(nbp.Blocked) as caught:
                    nbp.publish_report(owned, {"fixture": True})
            finally:
                if fake_fdopen.called:
                    os.close(fake_fdopen.call_args.args[0])
        self.assertEqual(caught.exception.code, "report-io")
        self.assertTrue(fake_fdopen.called)
        self.assertTrue(stream.write.called)
        self.assertTrue(stream.__exit__.called)

    def test_parent_post_mkdir_stat_oserror_is_coded(self):
        owned = self.claim()
        area = os.path.join(self.work, "reports")
        real_mkdir, real_lstat = os.mkdir, os.lstat
        created = []

        def mkdir(path, mode=0o777):
            real_mkdir(path, mode)
            if path == area:
                created.append(path)

        def lstat(path, *args, **kwargs):
            if path == area and created:
                raise OSError(5, "fixture reports-stat failure")
            return real_lstat(path, *args, **kwargs)

        with mock.patch.object(nbp.os, "mkdir", side_effect=mkdir):
            with mock.patch.object(nbp.os, "lstat", side_effect=lstat):
                with self.assertRaises(nbp.Blocked):
                    nbp.publish_report(owned, {"fixture": True})


if __name__ == "__main__":  # pragma: no cover
    unittest.main()
