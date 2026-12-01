#!/usr/bin/env python3
"""Confirmed knowledge is published only from a GitHub-verified main merge."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from governance import REPO, command, github, read_json, repository, require, write_json

BRANCH = "loopforge-knowledge"
LAYERS = {"general", "domain"}


def validate_card(card):
    require(isinstance(card, dict), "知识卡片必须是对象")
    require(re.fullmatch(r"[a-z][a-z0-9-]{2,79}", card.get("id", "")), "知识 ID 必须稳定且不包含路径")
    require(card.get("layer") in LAYERS, "知识必须区分 general/domain")
    require(card.get("status") in {"active", "retired"}, "知识必须标注 active/retired")
    for field in ("title", "appliesWhen", "conclusion"):
        require(isinstance(card.get(field), str) and card[field].strip(), f"知识缺少 {field}")
    for field in ("do", "dont", "tags", "evidence"):
        require(isinstance(card.get(field), list) and card[field] and all(isinstance(v, str) and v.strip() for v in card[field]), f"知识缺少具体的 {field}")
    require(len(json.dumps(card)) <= 20000, "知识卡片过大，需拆成可引用条目")


def verify_merged_pr(pr, sha, is_ancestor):
    require(pr.get("merged_at") and pr.get("state") == "closed", "PR 尚未合并，不能沉淀知识")
    require(pr.get("base", {}).get("ref") == "main", "只接受 main 的已合并变更")
    require(pr.get("base", {}).get("repo", {}).get("full_name") == REPO, "PR 不属于 ledger")
    require(pr.get("merge_commit_sha") == sha and is_ancestor, "合并提交不在当前 main 历史中")


def confirmed_context(cards, query):
    words = set(re.findall(r"[\w-]+", query.lower()))
    active = [c for c in cards if c.get("status") == "active"]
    for card in active:
        validate_card(card)
        require(card.get("provenance", {}).get("mergedCommit") and card["provenance"].get("pullRequest"), "知识缺少合入主干证据")
    general = [c for c in active if c["layer"] == "general"]
    domains = [c for c in active if c["layer"] == "domain"]
    def score(card):
        text = " ".join([card["title"], card["appliesWhen"], *card["tags"]]).lower()
        return sum(word in text for word in words)
    domains.sort(key=lambda c: (-score(c), c["id"]))
    # Empty query deliberately loads a small domain baseline, never an entire KB.
    selected = general + [c for c in domains if not words or score(c) > 0][:8]
    require(selected, "没有可用的已确认知识")
    return {"schemaVersion": 1, "sourceBranch": BRANCH, "query": query, "cards": selected, "retrievedIds": [c["id"] for c in selected]}


def retrieve(root, query, output):
    command(["git", "fetch", "origin", f"refs/heads/{BRANCH}:refs/remotes/origin/{BRANCH}"], root)
    index = json.loads(command(["git", "show", f"origin/{BRANCH}:index.json"], root))
    cards = []
    for row in index["cards"]:
        rel = row["path"]
        require(re.fullmatch(r"(general|domain)/[a-z][a-z0-9-]{2,79}\.json", rel), "非法知识路径")
        card = json.loads(command(["git", "show", f"origin/{BRANCH}:{rel}"], root))
        cards.append(card)
    context = confirmed_context(cards, query)
    context["sourceCommit"] = command(["git", "rev-parse", f"origin/{BRANCH}"], root)
    write_json(output, context)
    print(json.dumps({"retrievedIds": context["retrievedIds"], "sourceCommit": context["sourceCommit"]}, ensure_ascii=False))


def publish(root, sha):
    require(re.fullmatch(r"[0-9a-f]{40}", sha), "合并 SHA 无效")
    command(["git", "fetch", "origin", "main"], root)
    ancestry = subprocess.run(["git", "merge-base", "--is-ancestor", sha, "origin/main"], cwd=root).returncode == 0
    require(ancestry, "知识事件提交不在当前 main 历史中")
    present = command(["git", "ls-remote", "--heads", "origin", BRANCH], root)
    previous = None
    if present:
        command(["git", "fetch", "origin", f"refs/heads/{BRANCH}:refs/remotes/origin/{BRANCH}"], root)
        index = json.loads(command(["git", "show", f"origin/{BRANCH}:index.json"], root))
        previous = index["lastMergedCommit"]
        require(re.fullmatch(r"[0-9a-f]{40}", previous), "知识处理游标无效")
        if subprocess.run(["git", "merge-base", "--is-ancestor", sha, previous], cwd=root).returncode == 0:
            print("此合并已由更晚的知识处理游标覆盖。")
            return
        require(subprocess.run(["git", "merge-base", "--is-ancestor", previous, sha], cwd=root).returncode == 0, "主干历史与知识游标分叉，需人工核实")
    # GitHub may replace pending jobs. Replay every first-parent commit since
    # the last successful publication, not only the latest event's diff.
    revisions = command(["git", "rev-list", "--first-parent", "--reverse", f"{previous}..{sha}" if previous else sha], root).splitlines()
    groups = {}
    for revision in revisions:
        parents = command(["git", "rev-list", "--parents", "-n", "1", revision], root).split()[1:]
        changed = command(["git", "diff", "--no-renames", "--name-only", parents[0], revision, "--", ".loopforge/knowledge-candidates"] if parents else ["git", "ls-tree", "-r", "--name-only", revision, "--", ".loopforge/knowledge-candidates"], root).splitlines()
        if not changed:
            continue
        prs = github(f"repos/{REPO}/commits/{revision}/pulls")
        merged = []
        for candidate in prs:
            merge_sha = candidate.get("merge_commit_sha", "")
            if not candidate.get("merged_at") or candidate.get("base", {}).get("ref") != "main" or not re.fullmatch(r"[0-9a-f]{40}", merge_sha):
                continue
            # For a rebase merge, the PR merge SHA is its last rebased commit.
            # GitHub's commit->pulls association plus both ancestry checks proves
            # this changed commit belongs to an already-complete merged PR.
            before_merge = subprocess.run(["git", "merge-base", "--is-ancestor", revision, merge_sha], cwd=root).returncode == 0
            fully_merged = subprocess.run(["git", "merge-base", "--is-ancestor", merge_sha, sha], cwd=root).returncode == 0
            if before_merge and fully_merged:
                merged.append(candidate)
        require(len(merged) == 1, "未找到唯一已合并 PR；禁止把直接推送或探索提交写入知识库")
        pr = merged[0]
        verify_merged_pr(pr, pr["merge_commit_sha"], True)
        group = groups.setdefault(pr["number"], {"pr": pr, "base": parents[0] if parents else None, "paths": {}})
        for path in changed:
            require(re.fullmatch(r"\.loopforge/knowledge-candidates/[a-z][a-z0-9-]{2,79}\.json", path), "候选知识文件名非法")
            group["paths"][path] = revision
    # Validate only a PR's final merged state. Rebased intermediate drafts and
    # candidates added then abandoned inside that same PR must never leak in.
    order = {revision: index for index, revision in enumerate(revisions)}
    candidates = []
    for group in sorted(groups.values(), key=lambda g: order[g["pr"]["merge_commit_sha"]]):
        pr = group["pr"]
        merged_sha = pr["merge_commit_sha"]
        for path, source_commit in group["paths"].items():
            exists = subprocess.run(["git", "cat-file", "-e", f"{merged_sha}:{path}"], cwd=root, capture_output=True).returncode == 0
            existed_before = group["base"] and subprocess.run(["git", "cat-file", "-e", f"{group['base']}:{path}"], cwd=root, capture_output=True).returncode == 0
            if not exists:
                require(not existed_before, "请将已存在知识标为 retired，不要删除候选文件丢失溯源")
                continue
            card = json.loads(command(["git", "show", f"{merged_sha}:{path}"], root))
            validate_card(card)
            require(Path(path).stem == card["id"], "知识 ID 与文件名不一致")
            card["provenance"] = {"repository": REPO, "pullRequest": pr["number"], "mergedCommit": merged_sha, "sourceCommit": source_commit, "mergedAt": pr["merged_at"]}
            candidates.append(card)
    with tempfile.TemporaryDirectory(prefix="ledger-knowledge-") as temp:
        target = Path(temp)
        command(["git", "init", "-q", str(target)])
        origin = command(["git", "remote", "get-url", "origin"], root)
        require(origin in {f"https://github.com/{REPO}.git", f"https://github.com/{REPO}", f"git@github.com:{REPO}.git"}, "知识只能推送到绑定仓库")
        command(["git", "remote", "add", "origin", origin], target)
        command(["git", "config", "user.name", "LoopForge knowledge"], target)
        command(["git", "config", "user.email", "loopforge-knowledge@users.noreply.github.com"], target)
        if present:
            command(["git", "fetch", "origin", BRANCH], target)
            command(["git", "checkout", "-b", BRANCH, "FETCH_HEAD"], target)
        else:
            command(["git", "checkout", "--orphan", BRANCH], target)
        for card in candidates:
            # Remove old layer copy on a deliberate layer migration.
            for layer in LAYERS - {card["layer"]}:
                (target / layer / (card["id"] + ".json")).unlink(missing_ok=True)
            write_json(target / card["layer"] / (card["id"] + ".json"), card)
        index = []
        for layer in sorted(LAYERS):
            for path in sorted((target / layer).glob("*.json")):
                card = read_json(path)
                validate_card(card)
                index.append({"id": card["id"], "layer": layer, "status": card["status"], "path": str(path.relative_to(target)), "title": card["title"]})
        write_json(target / "index.json", {"schemaVersion": 1, "cards": index, "lastMergedCommit": sha})
        command(["git", "add", "--all"], target)
        dirty = command(["git", "status", "--porcelain"], target)
        if dirty:
            command(["git", "commit", "-m", f"knowledge: confirmed main through {sha[:12]}"], target)
            # Non-fast-forward updates fail; never use force, even on retry.
            command(["git", "push", "origin", f"HEAD:refs/heads/{BRANCH}"], target)
        print(json.dumps({"published": [c["id"] for c in candidates], "mergedCommit": sha, "replayedCommits": len(revisions)}))


def main():
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(dest="action", required=True)
    get = sub.add_parser("retrieve")
    get.add_argument("--query", default="")
    get.add_argument("--output", default="knowledge-context.json")
    put = sub.add_parser("publish")
    put.add_argument("--sha", required=True)
    args = parser.parse_args()
    if args.action == "retrieve":
        retrieve(repository(), args.query, args.output)
    else:
        publish(repository(), args.sha)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, TypeError, OSError) as error:
        print(f"BLOCKED: {error}", file=sys.stderr)
        sys.exit(1)
