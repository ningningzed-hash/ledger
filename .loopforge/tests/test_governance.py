import json
import sys
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import governance as g
import knowledge as k


class Gates(unittest.TestCase):
    def setUp(self):
        self.requirements = {"requirements": [{"id": "R1", "scenario": "切换用户", "acceptance": "旧会话无法写新账本", "verification": "契约测试"}]}
        self.design = {"requirementsSha256": g.digest(self.requirements), "coverage": [{"requirementId": "R1", "paths": ["src/api.ts"], "tests": ["src/api.test.ts"]}], "verificationBoundary": "contract_and_stub", "outOfScope": []}
        self.snapshot = {"sha256": "current"}

    def test_design_requires_exact_coverage(self):
        g.validate_design(self.requirements, self.design)
        for coverage in ([], self.design["coverage"] * 2, [{"requirementId": "EXTRA", "paths": ["x"], "tests": ["x"]}]):
            with self.subTest(coverage=coverage), self.assertRaises(ValueError):
                g.validate_design(self.requirements, {**self.design, "coverage": coverage})

    def test_consistency_blocks_each_deviation_and_stale_review(self):
        report = {"snapshotSha256": "current", "designSha256": g.digest(self.design), "verdict": "pass", "omissions": [], "deviations": [], "extras": [], "coverage": [{"requirementId": "R1", "status": "implemented", "evidence": ["src/api.ts:12"]}]}
        g.validate_consistency(report, self.design, self.snapshot)
        for field in ("omissions", "deviations", "extras"):
            with self.subTest(field=field), self.assertRaises(ValueError):
                g.validate_consistency({**report, field: ["unresolved"]}, self.design, self.snapshot)
        with self.assertRaises(ValueError):
            g.validate_consistency({**report, "snapshotSha256": "old"}, self.design, self.snapshot)

    def test_review_is_checklist_based_and_blocks_high_findings(self):
        report = {"snapshotSha256": "current", "verdict": "pass", "checklist": [{"id": key, "result": "pass", "evidence": "file:line + reason"} for key in g.CHECKLIST], "findings": []}
        g.validate_review(report, self.snapshot)
        for change in ({"checklist": report["checklist"][:-1]}, {"findings": [{"severity": "high", "status": "open"}]}, {"snapshotSha256": "old"}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                g.validate_review({**report, **change}, self.snapshot)

    def test_runtime_needs_all_executions_and_scenarios(self):
        report = {"snapshotSha256": "current", "status": "passed", "boundary": "contract_and_stub", "executions": [{"id": key, "exitCode": 0, "logSha256": "hash", "command": ["real-test"]} for key in ("frontend-contract", "frontend-build", "rust-integration")], "scenarios": [{"requirementId": "R1", "passed": True, "testLocation": "src/api.test.ts:10"}]}
        g.validate_runtime(report, self.snapshot, self.design)
        for change in ({"executions": report["executions"][:-1]}, {"scenarios": []}, {"status": "not_run"}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                g.validate_runtime({**report, **change}, self.snapshot, self.design)

    def test_original_runtime_record_cannot_be_relabelled(self):
        original = {"snapshotSha256": "current", "boundary": "contract_and_stub", "status": "passed"}
        g.validate_execution(original, self.snapshot, self.design)
        for change in ({"snapshotSha256": "old"}, {"boundary": "code_reading"}, {"status": "failed"}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                g.validate_execution({**original, **change}, self.snapshot, self.design)

    def test_staged_unreviewed_content_cannot_pass_publication(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            subprocess.run(["git", "init", "-q", temp], check=True)
            for name, value in (("user.name", "Test"), ("user.email", "test@example.invalid")):
                g.command(["git", "config", name, value], root)
            source = root / "source.py"
            source.write_text("reviewed")
            g.command(["git", "add", "."], root)
            g.command(["git", "commit", "-m", "reviewed"], root)
            snapshot = g.fingerprint(root)
            source.write_text("unreviewed")
            g.command(["git", "add", "."], root)
            source.write_text("reviewed")
            g.command(["git", "commit", "-m", "staged divergence"], root)
            self.assertEqual(g.fingerprint(root), snapshot)
            head = g.command(["git", "rev-parse", "HEAD"], root)
            pr = {"head": {"sha": head}, "base": {"ref": "main", "repo": {"full_name": g.REPO}}, "state": "open", "draft": True}
            with self.assertRaises(ValueError):
                g.validate_published_commit(root, snapshot, {"headSha": head}, pr)
            g.command(["git", "add", "."], root)
            g.command(["git", "commit", "-m", "commit reviewed tree"], root)
            head = g.command(["git", "rev-parse", "HEAD"], root)
            pr["head"]["sha"] = head
            g.validate_published_commit(root, snapshot, {"headSha": head}, pr)
            with self.assertRaises(ValueError):
                g.validate_published_commit(root, snapshot, {"headSha": "stale"}, pr)

    def test_fingerprint_detects_untracked_deleted_and_edited_source(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            subprocess.run(["git", "init", "-q", temp], check=True)
            (root / "source.py").write_text("a")
            initial = g.fingerprint(root)["sha256"]
            (root / "source.py").write_text("b")
            self.assertNotEqual(initial, g.fingerprint(root)["sha256"])
            subprocess.run(["git", "add", "source.py"], cwd=root, check=True)
            edited = g.fingerprint(root)["sha256"]
            (root / "source.py").unlink()
            self.assertNotEqual(edited, g.fingerprint(root)["sha256"])

    def test_reviewed_deletion_has_same_fingerprint_after_commit(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            subprocess.run(["git", "init", "-q", temp], check=True)
            for name, value in (("user.name", "Test"), ("user.email", "test@example.invalid")):
                g.command(["git", "config", name, value], root)
            (root / "remove-me").write_text("old")
            g.command(["git", "add", "."], root)
            g.command(["git", "commit", "-m", "initial"], root)
            (root / "remove-me").unlink()
            reviewed = g.fingerprint(root)
            g.command(["git", "add", "-u"], root)
            g.command(["git", "commit", "-m", "reviewed deletion"], root)
            self.assertEqual(reviewed, g.fingerprint(root))
            self.assertEqual(reviewed, g.committed_fingerprint(root))


class Knowledge(unittest.TestCase):
    def card(self):
        return {"id": "session-isolation", "layer": "domain", "status": "active", "title": "用户隔离", "appliesWhen": "修改用户会话", "conclusion": "会话绑定发起者", "do": ["使用 createApi(token)"], "dont": ["复用其他用户 token"], "tags": ["auth"], "evidence": ["src/api.test.ts"], "provenance": {"mergedCommit": "abc", "pullRequest": 1}}

    def test_premerge_and_wrong_branch_never_publish(self):
        pr = {"state": "closed", "merged_at": "2026-12-02", "merge_commit_sha": "abc", "base": {"ref": "main", "repo": {"full_name": g.REPO}}}
        k.verify_merged_pr(pr, "abc", True)
        for changed, sha, ancestor in [({**pr, "merged_at": None}, "abc", True), (pr, "wrong", True), (pr, "abc", False), ({**pr, "base": {"ref": "feature"}}, "abc", True)]:
            with self.subTest(pr=changed), self.assertRaises(ValueError):
                k.verify_merged_pr(changed, sha, ancestor)

    def test_retired_and_unconfirmed_cards_are_not_injected(self):
        card = self.card()
        context = k.confirmed_context([card, {**card, "id": "old-rule", "status": "retired"}], "auth")
        self.assertEqual(context["retrievedIds"], ["session-isolation"])
        with self.assertRaises(ValueError):
            k.confirmed_context([{**card, "provenance": {}}], "auth")

    def test_cards_must_be_actionable_and_path_safe(self):
        for change in ({"dont": []}, {"id": "../../escape"}, {"layer": "random"}, {"appliesWhen": ""}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                k.validate_card({**self.card(), **change})

    def test_publish_replays_missed_merges_and_ignores_older_events(self):
        self.exercise_publication("missed")

    def test_failed_bootstrap_is_replayed_before_cursor_advances(self):
        self.exercise_publication("bootstrap")

    def test_rebase_pr_uses_last_merge_sha_and_each_source_commit(self):
        self.exercise_publication("rebase")

    def test_rebase_intermediate_draft_is_validated_at_pr_final_state(self):
        self.exercise_publication("rebase-corrected")

    def test_rebase_abandoned_candidate_does_not_enter_knowledge(self):
        self.exercise_publication("rebase-discarded")

    def test_renamed_existing_card_requires_explicit_retirement(self):
        self.exercise_publication("rename-existing")

    def exercise_publication(self, mode):
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp)
            remote, root = base / "remote.git", base / "work"
            subprocess.run(["git", "init", "--bare", "-q", str(remote)], check=True)
            subprocess.run(["git", "init", "-q", "-b", "main", str(root)], check=True)
            for args in (["config", "user.email", "test@example.invalid"], ["config", "user.name", "Test"], ["remote", "add", "origin", str(remote)], ["commit", "--allow-empty", "-m", "baseline"]):
                g.command(["git", *args], root)
            merges = {}
            def merged_card(identity, draft=False):
                card = {**self.card(), "id": identity}
                card.pop("provenance")
                if draft:
                    card.pop("dont")
                g.write_json(root / ".loopforge/knowledge-candidates" / (identity + ".json"), card)
                g.command(["git", "add", "."], root)
                g.command(["git", "commit", "-m", identity], root)
                sha = g.command(["git", "rev-parse", "HEAD"], root)
                g.command(["git", "push", "origin", "main"], root)
                merges[sha] = {"number": len(merges) + 1, "state": "closed", "merged_at": "2026-12-02T00:00:00Z", "merge_commit_sha": sha, "base": {"ref": "main", "repo": {"full_name": g.REPO}}}
                return sha
            def local_transport(args, cwd=None):
                if args == ["git", "remote", "get-url", "origin"]:
                    return f"https://github.com/{g.REPO}.git"
                if args[:4] == ["git", "remote", "add", "origin"]:
                    args = [*args[:4], str(remote)]
                return g.command(args, cwd)
            def fake_api(path):
                sha = path.split("/")[-2]
                return [merges[sha]]
            first = merged_card("first-card")
            with patch.object(k, "command", side_effect=local_transport), patch.object(k, "github", side_effect=fake_api):
                if mode != "bootstrap":
                    k.publish(root, first)
                if mode == "rename-existing":
                    before = g.command(["git", "ls-remote", "origin", k.BRANCH], root)
                    g.command(["git", "rm", ".loopforge/knowledge-candidates/first-card.json"], root)
                    latest = merged_card("latest-card")
                    changes = g.command(["git", "diff", "--find-renames=50%", "--name-status", first, latest], root)
                    self.assertTrue(changes.startswith("R"), changes)
                    with self.assertRaisesRegex(ValueError, "retired"):
                        k.publish(root, latest)
                    self.assertEqual(before, g.command(["git", "ls-remote", "origin", k.BRANCH], root))
                    return
                missed = merged_card("missed-card", draft=mode in {"rebase-corrected", "rebase-discarded"})
                if mode == "rebase-discarded":
                    g.command(["git", "rm", ".loopforge/knowledge-candidates/missed-card.json"], root)
                latest = merged_card("missed-card" if mode == "rebase-corrected" else "latest-card")
                if mode.startswith("rebase"):
                    merges[missed] = merges[latest]
                k.publish(root, latest)
                g.command(["git", "fetch", "origin", k.BRANCH], root)
                index = json.loads(g.command(["git", "show", "FETCH_HEAD:index.json"], root))
                expected = {"first-card", "missed-card", "latest-card"}
                if mode == "rebase-corrected":
                    expected.remove("latest-card")
                if mode == "rebase-discarded":
                    expected.remove("missed-card")
                self.assertEqual({x["id"] for x in index["cards"]}, expected)
                if mode != "rebase-discarded":
                    restored = json.loads(g.command(["git", "show", "FETCH_HEAD:domain/missed-card.json"], root))
                    self.assertEqual(restored["provenance"]["mergedCommit"], latest if mode.startswith("rebase") else missed)
                    self.assertEqual(restored["provenance"]["sourceCommit"], latest if mode == "rebase-corrected" else missed)
                before = g.command(["git", "ls-remote", "origin", k.BRANCH], root)
                k.publish(root, first)
                self.assertEqual(before, g.command(["git", "ls-remote", "origin", k.BRANCH], root))


if __name__ == "__main__":
    unittest.main()
