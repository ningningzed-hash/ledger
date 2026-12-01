import copy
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
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp)
            remote, root = base / "remote.git", base / "work"
            subprocess.run(["git", "init", "--bare", "-q", str(remote)], check=True)
            subprocess.run(["git", "init", "-q", "-b", "main", str(root)], check=True)
            for args in (["config", "user.email", "test@example.invalid"], ["config", "user.name", "Test"], ["remote", "add", "origin", str(remote)], ["commit", "--allow-empty", "-m", "baseline"]):
                g.command(["git", *args], root)
            merges = {}
            def merged_card(identity):
                card = {**self.card(), "id": identity}
                card.pop("provenance")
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
                k.publish(root, first)
                missed = merged_card("missed-card")
                latest = merged_card("latest-card")
                k.publish(root, latest)
                g.command(["git", "fetch", "origin", k.BRANCH], root)
                index = __import__("json").loads(g.command(["git", "show", "FETCH_HEAD:index.json"], root))
                self.assertEqual({x["id"] for x in index["cards"]}, {"first-card", "missed-card", "latest-card"})
                restored = __import__("json").loads(g.command(["git", "show", "FETCH_HEAD:domain/missed-card.json"], root))
                self.assertEqual(restored["provenance"]["mergedCommit"], missed)
                before = g.command(["git", "ls-remote", "origin", k.BRANCH], root)
                k.publish(root, first)
                self.assertEqual(before, g.command(["git", "ls-remote", "origin", k.BRANCH], root))


if __name__ == "__main__":
    unittest.main()
