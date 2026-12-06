#!/usr/bin/env python3
"""Ledger quality gates. Missing or stale evidence fails closed.

These checks validate evidence, not its authorship. The deployment must additionally
protect the control plane, credentials and CI writers; see docs/ai-governance.md.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys

REPO = "ningningzed-hash/ledger"
CHECKLIST = {"security", "error_handling", "boundaries", "concurrency", "performance", "maintainability"}
OUTPUTS = {"knowledge-context.json", "requirements.json", "design.json", "implementation.json", "snapshot.json", "consistency.json", "review.json", "runtime.json", "runtime-execution.json", "delivery.json", "mr.json", "security.json", "knowledge-candidates.json"}
EXCLUDED = {".git", ".agentflow", "node_modules", "target", "dist"}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def command(args, cwd=None):
    result = subprocess.run(args, cwd=cwd, text=True, capture_output=True)
    require(result.returncode == 0, f"命令失败: {args[0]} {args[1] if len(args) > 1 else ''} (exit={result.returncode})")
    return result.stdout.strip()


def repository():
    rows = [row.split("\t") for row in os.getenv("AGENTFLOW_WORK_BRANCHES", "").splitlines() if row]
    if rows:
        require(len(rows) == 1 and len(rows[0]) == 3, "本 LOOP 仅支持绑定 ledger 单一仓库")
        return Path(rows[0][0]).resolve()
    return Path(command(["git", "rev-parse", "--show-toplevel"])).resolve()


def read_json(path):
    require(path.is_file() and not path.is_symlink(), f"缺少普通 JSON 文件: {path}")
    require(path.stat().st_size <= 2_000_000, f"证据过大: {path}")
    return json.loads(path.read_text())


def artifact(name, producer):
    path = Path(".agentflow/inputs") / producer / (name + ".json")
    # Never fall back to a similarly named working file: it can be stale/forged.
    return read_json(path)


def digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(",", ":")).encode()).hexdigest()


def write_json(path, value):
    Path(path).parent.mkdir(parents=True, exist_ok=True)
    Path(path).write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n")


def fingerprint(root):
    raw = subprocess.check_output(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=root)
    paths = sorted(set(raw.decode().split("\0")) - {""})
    entries = []
    for rel in paths:
        path = Path(rel)
        if any(part in EXCLUDED for part in path.parts) or rel in OUTPUTS:
            continue
        full = root / path
        if full.is_symlink():
            content, mode = os.readlink(full).encode(), "symlink"
        elif full.is_file():
            content, mode = full.read_bytes(), str(full.stat().st_mode & 0o111)
        else:
            # Fingerprint the resulting tree: a deleted path is absent both
            # before staging and after committing the reviewed deletion.
            continue
        entries.append([rel, mode, hashlib.sha256(content).hexdigest()])
    return {"sha256": digest(entries), "files": entries}


def committed_fingerprint(root):
    entries = []
    raw = subprocess.check_output(["git", "ls-tree", "-r", "-z", "--full-tree", "HEAD"], cwd=root)
    for row in raw.decode().split("\0"):
        if not row:
            continue
        metadata, rel = row.split("\t", 1)
        mode, kind, oid = metadata.split()
        if any(part in EXCLUDED for part in Path(rel).parts) or rel in OUTPUTS:
            continue
        require(kind == "blob", "源码快照暂不支持 submodule，需单独审查")
        data = subprocess.check_output(["git", "cat-file", "blob", oid], cwd=root)
        mode_value = "symlink" if mode == "120000" else str(int(mode, 8) & 0o111)
        entries.append([rel, mode_value, hashlib.sha256(data).hexdigest()])
    entries.sort()
    return {"sha256": digest(entries), "files": entries}


def validate_published_commit(root, snapshot, report, pr):
    require(committed_fingerprint(root)["sha256"] == snapshot["sha256"], "实际提交树与已审代码不同，禁止发布通过证据")
    head = command(["git", "rev-parse", "HEAD"], root)
    require(report.get("headSha") == head and pr.get("head", {}).get("sha") == head, "PR 或报告没有绑定实际提交 SHA")
    require(pr.get("base", {}).get("ref") == "main" and pr.get("base", {}).get("repo", {}).get("full_name") == REPO, "PR 目标不是 ledger/main")
    require(pr.get("state") == "open" and pr.get("draft") is True, "交付必须是待评审的草稿 PR")


def validate_execution(execution, snapshot, design):
    require(execution.get("snapshotSha256") == snapshot["sha256"], "原始运行记录来自旧代码快照")
    require(execution.get("boundary") == design["verificationBoundary"], "原始运行记录验证边界不符")
    require(execution.get("status") == "passed", "原始运行记录没有通过")


def validate_requirements(value):
    items = value.get("requirements", [])
    require(isinstance(items, list) and items, "需求列表不能为空")
    ids = []
    for item in items:
        require(isinstance(item, dict), "需求必须是对象")
        for key in ("id", "scenario", "acceptance", "verification"):
            require(isinstance(item.get(key), str) and item[key].strip(), f"需求缺少 {key}")
        ids.append(item["id"])
    require(len(ids) == len(set(ids)), "需求 ID 重复")
    return set(ids)


def validate_design(requirements, design):
    ids = validate_requirements(requirements)
    require(design.get("requirementsSha256") == digest(requirements), "设计未绑定当前需求")
    rows = design.get("coverage", [])
    require(isinstance(rows, list) and all(isinstance(row, dict) for row in rows), "设计 coverage 格式错误")
    require({row.get("requirementId") for row in rows} == ids and len(rows) == len(ids), "设计必须逐条覆盖需求，不能遗漏或增加未批准需求")
    for row in rows:
        require(row.get("paths") and row.get("tests"), "设计覆盖项必须包含实现路径和运行验证场景")
    require(design.get("verificationBoundary") == "contract_and_stub", "Ledger 跨 Tauri/React/MySQL，使用契约测试 + 依赖桩 + 隔离 MySQL 验证")
    require(isinstance(design.get("outOfScope"), list), "设计必须列明范围外事项")


def validate_consistency(report, design, snapshot):
    require(report.get("snapshotSha256") == snapshot["sha256"], "一致性报告对应的代码已过期")
    require(report.get("designSha256") == digest(design), "一致性报告未绑定已确认设计")
    require(report.get("verdict") == "pass", "一致性审查未通过")
    for key in ("omissions", "deviations", "extras"):
        require(key in report and report[key] == [], f"存在未解决偏差或缺少分类: {key}")
    rows = report.get("coverage", [])
    expected = {row["requirementId"] for row in design["coverage"]}
    require({row.get("requirementId") for row in rows} == expected and len(rows) == len(expected), "一致性审查未逐条覆盖设计")
    require(all(row.get("evidence") and row.get("status") == "implemented" for row in rows), "缺少实现位置证据")


def validate_review(report, snapshot):
    require(report.get("snapshotSha256") == snapshot["sha256"], "评审结果对应的代码已过期")
    require(report.get("verdict") == "pass", "独立代码评审未通过")
    rows = report.get("checklist", [])
    require({row.get("id") for row in rows} == CHECKLIST and len(rows) == len(CHECKLIST), "评审清单必须完整覆盖六个维度")
    for row in rows:
        require(row.get("result") in {"pass", "not_applicable"} and row.get("evidence"), "每项评审必须有客观证据，不适用也需理由")
    require(isinstance(report.get("findings"), list), "缺少 findings")
    require(not any(f.get("severity") in {"critical", "high", "medium"} and f.get("status") != "resolved" for f in report["findings"]), "存在未解决的中高风险缺陷")


def validate_runtime(report, snapshot, design):
    require(report.get("snapshotSha256") == snapshot["sha256"], "运行结果对应的代码已过期")
    require(report.get("status") == "passed", "实际运行验证未通过")
    require(report.get("boundary") == design["verificationBoundary"], "运行验证边界与设计不同")
    runs = report.get("executions", [])
    require({x.get("id") for x in runs} == {"frontend-contract", "frontend-build", "rust-integration"}, "必须实际执行前端契约、构建和 Rust/MySQL 集成测试")
    require(all(x.get("exitCode") == 0 and x.get("logSha256") and x.get("command") for x in runs), "运行证据不完整")
    expected = {x["requirementId"] for x in design["coverage"]}
    cases = report.get("scenarios", [])
    require({x.get("requirementId") for x in cases} == expected and len(cases) == len(expected), "核心业务场景未全部验证")
    require(all(x.get("passed") is True and x.get("testLocation") for x in cases), "业务场景缺少实际测试位置")


def check_knowledge_use(report, context):
    selected = {x["id"] for x in context.get("cards", [])}
    refs = report.get("knowledgeRefs", [])
    require(isinstance(refs, list) and set(refs) <= selected, "引用了未检索或未确认知识")
    required = {x["id"] for x in context.get("cards", []) if x["layer"] == "general"}
    require(required <= set(refs), "通用规范未实际注入/引用")


def github(path):
    return json.loads(command(["gh", "api", path]))


def security_gate():
    protection = github(f"repos/{REPO}/branches/main/protection")
    require(protection.get("enforce_admins", {}).get("enabled") is True, "主分支保护未覆盖管理员")
    require(not protection.get("allow_force_pushes", {}).get("enabled"), "主分支允许强推")
    require(not protection.get("allow_deletions", {}).get("enabled"), "主分支允许删除")
    checks = protection.get("required_status_checks") or {}
    require(checks.get("strict") is True and {"governance", "frontend-contract", "rust-integration"} <= set(checks.get("contexts", [])), "必需 CI 检查未安装或未要求最新基线")
    require((protection.get("required_pull_request_reviews") or {}).get("required_approving_review_count", 0) >= 1, "缺少独立合并批准")
    # Deliberately fail until deployment isolation is independently established.
    # A repository JSON or model-authored approval is NOT accepted as proof.
    raise ValueError("部署准入未接通：需要管理员提供不可由项目开发者修改的出口白名单、生产凭据隔离及控制平面权限证据；普通 Hook/提示词不作为达标证据。详见 docs/ai-governance.md")


def run_runtime(root, snapshot, design):
    require(fingerprint(root)["sha256"] == snapshot["sha256"], "测试前代码快照已改变")
    require(os.getenv("LEDGER_TEST_DB_URL") and os.getenv("LEDGER_ISOLATED_TEST_DB") == "1", "必须显式提供隔离测试 MySQL，禁止回退到本机应用数据库")
    steps = [("frontend-contract", ["pnpm", "test"], root), ("frontend-build", ["pnpm", "build"], root), ("rust-integration", ["cargo", "test", "--locked", "--lib", "--", "--test-threads=1"], root / "src-tauri")]
    executions = []
    for identity, args, cwd in steps:
        log = Path(".agentflow/evidence") / (identity + ".log")
        log.parent.mkdir(parents=True, exist_ok=True)
        with log.open("wb") as stream:
            result = subprocess.run(args, cwd=cwd, stdout=stream, stderr=subprocess.STDOUT, timeout=1800)
        executions.append({"id": identity, "command": args, "exitCode": result.returncode, "logSha256": hashlib.sha256(log.read_bytes()).hexdigest(), "logPath": str(log)})
        if result.returncode:
            break
    report = {"snapshotSha256": snapshot["sha256"], "boundary": design["verificationBoundary"], "status": "passed" if len(executions) == 3 and all(x["exitCode"] == 0 for x in executions) else "failed", "executions": executions}
    write_json("runtime-execution.json", report)
    require(report["status"] == "passed", "运行验证失败，查看真实日志")
    require(fingerprint(root)["sha256"] == snapshot["sha256"], "测试修改了源代码，需要重新审查")


def check_secrets(root):
    patterns = [rb"-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----", rb"gh[pousr]_[A-Za-z0-9]{30,}", rb"github_pat_[A-Za-z0-9_]{30,}", rb"AKIA[0-9A-Z]{16}", rb"sk-[A-Za-z0-9_-]{32,}"]
    for rel, _, _ in fingerprint(root)["files"]:
        path = root / rel
        if path.is_file() and not path.is_symlink():
            data = path.read_bytes()
            require(not any(re.search(pattern, data) for pattern in patterns), f"疑似密钥材料: {rel}（不回显内容）")
    print("secret-pattern scan passed (not an egress boundary)")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=["security", "requirements", "design", "snapshot", "consistency", "review", "execute", "runtime", "final", "publish", "scan"])
    action = parser.parse_args().action
    if action == "security":
        security_gate()
        return
    root = repository()
    if action == "scan":
        check_secrets(root)
        return
    if action == "requirements":
        validate_requirements(artifact("requirements", "requirements"))
        return
    requirements = artifact("requirements", "requirements")
    design = artifact("design", "design")
    validate_design(requirements, design)
    context = artifact("knowledge-context", "knowledge")
    check_knowledge_use(design, context)
    if action == "design":
        return
    if action == "snapshot":
        check_secrets(root)
        write_json("snapshot.json", fingerprint(root))
        return
    snapshot = artifact("snapshot", "snapshot")
    require(fingerprint(root)["sha256"] == snapshot["sha256"], "代码在评审后发生变化，必须从快照开始重新执行")
    if action == "execute":
        run_runtime(root, snapshot, design)
        return
    if action in {"consistency", "final", "publish"}:
        validate_consistency(artifact("consistency", "consistency"), design, snapshot)
    if action in {"review", "final", "publish"}:
        validate_review(artifact("review", "review"), snapshot)
    if action in {"runtime", "final", "publish"}:
        report = artifact("runtime", "runtime-report")
        execution = artifact("runtime-execution", "execute")
        validate_execution(execution, snapshot, design)
        require(report.get("executions") == execution.get("executions") and report.get("status") == execution.get("status"), "场景验收篡改了实际执行结果")
        validate_runtime(report, snapshot, design)
    if action == "publish":
        report = read_json(Path("mr.json"))
        match = re.fullmatch(r"https://github\.com/ningningzed-hash/ledger/pull/(\d+)", report.get("url", ""))
        require(match, "MR 产物不是绑定仓库的 PR")
        pr = github(f"repos/{REPO}/pulls/{match.group(1)}")
        validate_published_commit(root, snapshot, report, pr)
    print(f"{action}: passed")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, TypeError, OSError, subprocess.TimeoutExpired) as error:
        print(f"BLOCKED: {error}", file=sys.stderr)
        sys.exit(1)
