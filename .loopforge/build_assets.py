#!/usr/bin/env python3
"""Produce reviewable LoopForge assets from the repository's gate implementation."""
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent
PROJECT = "proj-i8us"
WORKFLOW = "ledger-governed-development"
POLICY = (ROOT / "governance.py").read_text()
KNOWLEDGE = (ROOT / "knowledge.py").read_text()
agents, nodes = [], []


def script(identity, name, action, outputs=None):
    code = "import sys\nsys.argv = ['governance', " + repr(action) + "]\n" + POLICY
    node = {"id": identity, "name": name, "type": "script", "scriptLanguage": "python", "script": code, "executionScope": "run", "maxAttempts": 1, "maxReworks": 0, "onFailure": "fail"}
    if outputs:
        node["artifactOutputs"] = outputs
    nodes.append(node)


def output(name):
    return {"name": name, "path": name + ".json", "mediaType": "application/json", "required": True}


def agent(identity, name, prompt, outputs):
    agent_id = "ledger-quality-" + identity
    brief = ("你是猪猪存钱的" + name + "。这是一个独立 CLI 上下文；不要调用或续接其他节点的会话。\n"
             "只通过平台归档的上游文件接收上下文，路径见 {{artifacts}} / {{upstream}}。不要信任实现者自称通过的结论。\n"
             "JSON 产物写在当前任务工作区根目录；代码只在绑定的 ledger 仓库目录修改。\n"
             "必须阅读 knowledge 节点归档的 knowledge-context.json；在报告 knowledgeRefs 中列出实际使用的卡片 ID。\n"
             "所有 sha256 使用 Python json.dumps(sort_keys=True, ensure_ascii=False, separators=(',',':')) 的 UTF-8 SHA256，与治理脚本一致。\n"
             "失败、缺少权限或证据时提交 human/fail 并指出具体阻塞，不得制造通过数据。\n\n" + prompt +
             "\n\n任务：{{input}}\n仓库：{{repository}}\n反馈：{{feedback}}")
    agents.append({"id": agent_id, "projectId": PROJECT, "name": name, "description": "项目专用研发治理角色；结构化产物由后续脚本检查", "executorId": "codebuddy", "prompt": brief, "rules": ["ledger-quality-policy"], "skills": [], "mcpServers": [], "loop": {"enabled": False}, "version": 1})
    nodes.append({"id": identity, "name": name, "type": "agent", "agentId": agent_id, "artifactOutputs": [output(x) for x in outputs], "maxAttempts": 2, "maxReworks": 0, "onFailure": "fail"})


script("security", "01 环境准入：强制红线检查", "security")
knowledge_code = "import types,sys\ng=types.ModuleType('governance')\nexec(" + repr(POLICY) + ",g.__dict__)\nsys.modules['governance']=g\nsys.argv=['knowledge','retrieve']\nexec(" + repr(KNOWLEDGE) + ",{'__name__':'__main__'})\n"
nodes.append({"id": "knowledge", "name": "02 检索已合入主干的知识", "type": "script", "scriptLanguage": "python", "script": knowledge_code, "executionScope": "run", "artifactOutputs": [output("knowledge-context")], "maxAttempts": 1, "maxReworks": 0})
agent("requirements", "03 需求与验收标准", "输出 requirements.json：requirements=[{id,scenario,acceptance,verification}]，每项必须具体可测试；记录 knowledgeRefs。明确用户、数据边界、核心业务场景和不做的事情。不要编码。", ["requirements"])
script("requirements-gate", "04 需求完整性校验", "requirements")
agent("design", "05 设计与需求追踪", "输出 design.json：requirementsSha256、coverage=[{requirementId,paths:[实现文件],tests:[实际测试场景及文件]}]、verificationBoundary='contract_and_stub'、outOfScope=[]、knowledgeRefs=[]。逐条覆盖需求，不允许新增未确认需求。Ledger 是 React/Tauri/Rust/MySQL 桌面应用：界面和 IPC 用契约+桩验证，数据库逻辑使用隔离 MySQL 集成测试；需要真实模型或第三方时用可复现桩补齐核心场景，区分额外 live 测试。", ["design"])
script("design-gate", "06 设计覆盖率校验", "design")
nodes.append({"id": "design-approval", "name": "07 确认设计与范围", "type": "approval", "taskPrompt": "检查已归档需求与设计：验收是否可运行、范围外事项是否明确、跨端契约与隔离数据库验证是否完整。批准后才允许实现。", "rejectTo": "design", "maxAttempts": 1, "maxReworks": 2})
agent("implement", "08 按已确认设计实现", "依据已归档 requirements/design 实现并补齐设计中的测试。只能修改任务范围内文件，不可改治理脚本、CI、工作流资产、权限或分支保护；这类治理变更走独立受控评审。不得推送或合并。输出 implementation.json：changes、requirementMapping、testLocations、knowledgeRefs；如设计不适用则请求退回设计，不得自行扩范围。", ["implementation"])
agent("knowledge-candidates", "09 生成待合并知识候选", "基于实现和设计，自动创建或更新仓库 .loopforge/knowledge-candidates/<id>.json。每条包含 id、layer(general/domain)、status(active/retired)、title、appliesWhen、conclusion、do[]、dont[]、tags[]、evidence[]。只记录本次可验证结论；无新知识可明确 none。候选区不是知识库，不能被检索，合并后才由 CI 发布。废弃结论标 retired。输出 knowledge-candidates.json 记录候选文件和来源；不要修改业务代码。", ["knowledge-candidates"])
script("snapshot", "10 冻结待审代码快照", "snapshot", [output("snapshot")])
agent("consistency", "11 独立设计一致性审查", "独立阅读已确认设计和实际源码，不修改任何源码或候选卡。输出 consistency.json：snapshotSha256、designSha256、verdict(pass/fail)、coverage=[{requirementId,status:'implemented',evidence:[文件:行号及理由]}]、omissions[]、deviations[]、extras[]、knowledgeRefs。分别识别遗漏、偏离、越界；有任一未解决项 verdict 必须 fail。不要照抄 implementation 的自评。", ["consistency"])
script("consistency-gate", "12 拦截遗漏、偏离、越界", "consistency")
agent("review", "13 独立代码评审", "独立审查真实 diff、源码和测试，禁止修改源文件。输出 review.json：snapshotSha256、verdict(pass/fail)、checklist=[{id,result(pass/not_applicable/fail),evidence:文件:行号+客观理由}]、findings=[{severity(critical/high/medium/low),status(open/resolved),file,line,impact,fix}]、knowledgeRefs。checklist 必须且只能包含 security,error_handling,boundaries,concurrency,performance,maintainability 六项。关注用户账本隔离、金额精度、失效会话、错误回滚、空/极值、并发切换、超时及敏感信息；不适用也需解释，中高风险未解决不得 pass。", ["review"])
script("review-gate", "14 校验清单与阻断缺陷", "review")
script("execute", "15 实际运行契约与集成测试", "execute", [output("runtime-execution")] + [{"name": "log-" + name, "path": ".agentflow/evidence/" + name + ".log", "mediaType": "text/plain", "required": True} for name in ("frontend-contract", "frontend-build", "rust-integration")])
agent("runtime-report", "16 核对核心业务运行证据", "只读核验 execute 的 runtime-execution.json 和真实日志，必须原样复制 executions/status，不得自行把失败改成通过。输出 runtime.json：snapshotSha256、boundary='contract_and_stub'、status、executions、scenarios=[{requirementId,passed:true/false,testLocation:实际执行的测试文件:行号,evidence:日志位置}]、knowledgeRefs。逐条验证所有设计核心场景确实包含于运行测试；缺失场景不得通过。不要执行代码修复；需要修复应退回 implement 后重跑快照和全部审查。", ["runtime"])
script("runtime-gate", "17 校验实际运行与场景覆盖", "runtime")
script("final-gate", "18 复核证据与代码未漂移", "final")
nodes.append({"id": "acceptance", "name": "19 人工验收运行证据", "type": "approval", "taskPrompt": "核对设计一致性、独立清单评审、真实命令日志与核心场景均通过且对应同一代码快照。此处批准只允许创建 PR；不代表批准合并或生产发布。", "rejectTo": "implement", "maxAttempts": 1, "maxReworks": 2})
agent("mr", "20 创建待评审 PR", "仅提交当前工作分支本任务代码和 .loopforge/knowledge-candidates，禁止提交 .agentflow 或任务根目录报告，禁止强推/主干推送/合并。先重新执行 final 门禁（使用平台预置脚本），失败不得提交。创建或更新同分支 draft PR，描述包含设计追踪、独立评审摘要、真实测试命令和限制；不要公开 token、用户数据或敏感日志。输出 mr.json：url,headSha,base='main',status='awaiting_merge'。GitHub 必需 CI 与合并批准通过后，由有权限的维护者处理合并。", ["mr"])
agents[-1]["verification"] = [{"id": "final-evidence", "name": "核对已审源码、提交树和远端 PR", "mode": "command", "stage": "before_publish", "executionScope": "run", "required": True, "onFailure": "fail", "commands": ["python3 - <<'LEDGER_GATE'\nimport sys\nsys.argv=['governance','publish']\n" + POLICY + "\nLEDGER_GATE"]}]
agent("delivery", "21 交付与合并后知识说明", "只读输出 delivery.json：PR 链接、提交、各项验证结果、未验证项、state='awaiting_merge'、knowledgeStatus='pending_merge'、knowledgeRefs。不得把创建 PR 说成已交付上线或已完成知识沉淀。合入 main 后，仓库 Ledger confirmed knowledge 工作流验证 GitHub 合并记录，并自动将候选条目写入 loopforge-knowledge 分支；下次 LOOP 从该分支检索。", ["delivery"])

for index, node in enumerate(nodes):
    node["position"] = {"x": 80 + (index % 4) * 310, "y": 80 + (index // 4) * 170}
workflow = {"id": WORKFLOW, "projectId": PROJECT, "name": "猪猪存钱 · 研发质量闭环", "status": "draft", "version": 1, "owner": "ning", "tags": ["研发治理", "独立评审", "运行验收", "合并后知识"], "description": "七项规范逐项映射的项目专用流程。当前为接入草稿：环境准入在强制隔离证据未接通时明确阻断；不宣称已达到不可绕过或团队复用验收。详见仓库 docs/ai-governance.md。", "sandboxProfileId": "ledger-quality-docker", "autoSelectSandbox": False, "nodes": nodes, "edges": [{"id": f"e-{i}", "source": a["id"], "target": b["id"], "when": "success"} for i, (a, b) in enumerate(zip(nodes, nodes[1:]))]}
sandbox = {"id": "ledger-quality-docker", "name": "猪猪存钱 · 受限研发容器", "projectId": PROJECT, "driver": "docker", "shared": False, "readOnlyRootFS": True, "privileged": False, "cpuMillicores": 4000, "memoryMiB": 8192, "description": "只读根文件系统、非特权容器；不等价于出站白名单或生产凭据隔离。当前准入保持阻断，需管理员补齐受控执行机。", "toolchain": "Node 22, pnpm 11.28.5, Rust 1.99.1, Python 3, gh, GTK/WebKit; MySQL must be isolated", "environment": {"CARGO_HOME": "/workspace/.agentflow/cargo", "RUSTUP_HOME": "/opt/rustup", "PNPM_HOME": "/workspace/.agentflow/pnpm"}, "dockerfile": {"content": "FROM node:22-bookworm\nENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo\nENV PATH=/opt/cargo/bin:$PATH\nRUN apt-get update && apt-get install -y --no-install-recommends git gh python3 ripgrep curl ca-certificates build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev patchelf libssl-dev default-mysql-client && rm -rf /var/lib/apt/lists/*\nRUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.99.1\nRUN npm install -g pnpm@11.28.5 @tencent-ai/codebuddy-code\nWORKDIR /workspace\n"}}
rule = {"id": "ledger-quality-policy", "projectId": PROJECT, "name": "猪猪存钱研发证据规范", "global": False, "shared": False, "content": "不同角色必须使用独立上下文。所有结论绑定归档需求、设计、源码指纹与真实测试日志。禁止把提示词、普通 Hook、脚本成功或人工跳过节点称为不可绕过的安全机制。禁止合并未获批准的 PR。候选知识只有主干合并后的自动流水线才可发布，废弃方案不进入检索。权限或证据缺失必须阻断并说明。"}
bundle = {"projectId": PROJECT, "workflow": workflow, "agents": agents, "sandbox": sandbox, "rule": rule}
(ROOT / "assets.json").write_text(json.dumps(bundle, ensure_ascii=False, indent=2) + "\n")
print(json.dumps({"workflow": WORKFLOW, "nodes": len(nodes), "agents": len(agents)}, ensure_ascii=False))
