# 猪猪存钱研发质量闭环

本文件逐项追踪团队提出的七项标准。第一阶段交付的是项目专用 LOOP 草稿、可执行证据门禁、仓库 CI 和知识发布机制。配置存在不等于验收通过，尤其不能把普通 Hook 或可编辑脚本宣传成不可绕过的安全边界。

## 覆盖与验收台账

| 标准 | 实现位置 | 通过条件 | 当前边界 |
| --- | --- | --- | --- |
| 过程规范：高危操作强制拦截 | `.loopforge/enforcement/`、security 节点、受限 Docker 资产 | 删除分支/强推由 GitHub 服务端拒绝；生产环境、生产数据库和密钥由组织管理的 IAM、沙箱及出口策略隔离；开发者不能修改控制策略 | 分支禁删/禁强推及 main 合并保护已在 GitHub 服务端启用；出站白名单、生产凭据隔离和控制平面权限尚未接通，security 节点明确拒绝放行 |
| 设计一致性 | requirements/design → snapshot → consistency → consistency-gate | 独立上下文逐条核对，遗漏/偏离/越界全部为空，每项提供实现位置，报告绑定批准设计与源码指纹 | 已实现格式、覆盖和过期证据检查；待真实业务任务验收 |
| 独立代码评审 | review → review-gate | 独立 CLI 会话；固定安全/错误处理/边界/并发/性能/可维护性六项；中高风险不能未解决 | 已固化节点和客观清单；普通脚本或人工 pass 不能代替服务端可信评审证明 |
| 实际运行验证 | execute → runtime-report → runtime-gate；Ledger quality CI | 实际跑前端契约、构建、Rust+隔离 MySQL；覆盖全部需求核心场景，记录命令/退出码/日志和代码指纹 | Ledger 为跨端桌面应用，采用接口契约+依赖桩及隔离 DB 集成验证；缺测试 DB 时禁止读取本机应用数据库作为回退 |
| 知识自动沉淀 | knowledge-candidates 节点、Ledger confirmed knowledge CI、knowledge.py publish | 只处理 GitHub 证明已合入 ledger/main 的 PR；校验 merge SHA 在 main 历史中 | 候选在 PR 中随变更审查；合并前绝不进入已确认知识库；本次 bootstrap 未合并前不能声称沉淀已生效 |
| 知识结构与使用 | loopforge-knowledge 分支、knowledge.py retrieve、knowledgeRefs | general/domain 分层；稳定 ID 独立卡片；适用条件/结论/应做/不应做/证据；检索实际发生且设计引用通用卡 | 退休卡不再注入，保留溯源；每次检索归档所用知识分支 commit 和 ID；待合并后首轮验证 |
| 可复用编排 | `.loopforge/assets.json`、build_assets.py、平台项目草稿 | 同一项目至少两名成员或两次真实任务使用同一流程，并保留 run ID、角色会话及产物 | 已有可重建定义；不会伪造团队实际复用记录 |

## 工作流

环境准入 → 已确认知识检索 → 需求 → 需求门禁 → 设计 → 设计门禁 → 设计确认 → 实现 → 知识候选 → 源码快照 → 独立一致性审查 → 一致性门禁 → 独立代码评审 → 评审门禁 → 实际测试 → 场景验收 → 运行门禁 → 最终复核 → 人工验收 → 草稿 PR → 交付说明。

每个 agent 节点使用独立角色和 CLI 会话。交接只使用 LoopForge 归档产物；脚本从 `.agentflow/inputs/<producer>/<artifact>.json` 读取，不回退到同名可变工作文件。实现后的源码变化使所有已归档评审过期。拒绝后从实现重跑后续节点，不能人工修改报告为通过。

快照是工作树内容指纹，包含新增/修改/删除文件及可执行位，不包含 `.agentflow`、依赖、构建产物和阶段 JSON。门禁源码直接嵌入平台工作流快照，仓库内编辑文件不会改变已启动 run 的门禁。平台维护者仍能修改定义或手动通过失败节点，这正是需要额外权限约束的地方。

## 不可绕过边界必须补齐的配置

1. GitHub：已启用规则集 `28491905`，对应 `branch-rules.json`：禁止所有分支删除和非快进更新，无 bypass actor。在草稿 PR 已产生三项实际检查后，已安装并回读确认 `main-protection.json`：`governance`、`frontend-contract`、`rust-integration` 必须由 GitHub Actions（app ID 15368）通过；要求最新基线、一次独立批准、最后推送后的批准、旧批准失效及讨论解决，管理员也受保护。治理资产仍需组织管理员持有变更权限；有权修改规则的仓库管理员不能被等同于已受组织级不可绕过约束的普通开发者。
2. 治理资产：普通成员不能编辑生效的工作流/沙箱/系统 Hook，不能手动 pass 失败的门禁。独立评审的结果需由受信控制平面签发并绑定代码 SHA；开发 agent 不持有签发或修改检查状态的凭据。平台当前可手动 pass 的能力不能作为这一条的满足证据。
3. 生产边界：执行机不得挂载真实账本、生产 MySQL、云管理凭据或 Docker socket；数据库账号只允许访问独立测试实例中的 `ledger_test_*`。生产部署使用独立主体和外部审批，不向开发沙箱提供生产权限。
4. 出口控制：由平台管理员管理网络允许列表和模型代理，限制任意 HTTP/DNS/SSH 外传，模型与 Git 凭据由代理或短期最小权限身份托管。只读根目录和非特权容器不等价于防外传。
5. 验证：在一次性资源上执行拒绝用例，保留机制返回的拒绝码；不要用真实生产库、真实密钥或真实主干强推进行破坏性探测。

`security_gate()` 目前有显式的部署准入阻断。它不是已完成的隔离证明，也不允许用仓库内的 `approved: true` 文件解除。完成上述配置后，需用经过独立评审的控制平面适配器替换阻断，并用真实拒绝测试验收。未接通前，流程保持 draft，不切换项目默认流程。

## 运行验证与知识发布

CI 使用只读仓库 token，PR 测试不接收生产 secret。MySQL 是每个 CI job 临时启动的 service，测试账号只获临时库前缀权限。普通扫描只能发现常见密钥形态，不能替代出口隔离。

知识候选必须由流程自动写入 `.loopforge/knowledge-candidates/` 并随代码审查。`Ledger confirmed knowledge` 仅由 main 的 push 触发，使用 GitHub API核实对应已合并 PR，再将同一 PR 的变更路径汇总，按该 PR 最终合入提交中的卡片状态发布；rebase 的中间草稿与同 PR 内新增后废弃的卡片不会进入知识库，重命名也不能绕过旧卡退役校验；涉及知识的直接推送和未合并分支被拒绝。发布只做普通快进推送，保留分支历史，不强推。流水线以 concurrency 串行执行，并持久保存 lastMergedCommit 游标；即使 GitHub 排队替换 pending run，下一次执行会回放上次成功游标之后的全部主干合并，保留每张卡片原始 PR 溯源。重复或晚到事件不会回退知识库。

已确认卡片存放于 `loopforge-knowledge` 分支的 `general/`、`domain/` 和 `index.json`，包含 PR、合入 SHA 和时间。检索只加载 active 卡片；通用规范全部注入，领域条目按关键词最多八条。删除结论用 retired 卡片，禁止删除候选文件导致无法撤销旧知识。实现 agent 不能把候选卡当成已确认知识。

## 本地校验

```sh
python3 -m unittest discover -s .loopforge/tests -v
python3 .loopforge/build_assets.py
python3 .loopforge/governance.py scan
pnpm test
pnpm build
```

Rust 集成验证必须显式指定一次性测试 MySQL。不要运行 `scripts/setup-mysql.sh` 去修改真实应用数据库来满足 CI。

## 上线与复用验收记录

保留：bootstrap PR、CI run、服务端规则读取结果、环境拒绝测试、第一条真实任务 run、第二条团队任务 run、每个角色会话 ID、已合并 PR、知识分支提交、下一条任务中的检索 ID。缺少哪条就保留哪条待验收状态，不因画布节点存在而打勾。

## 第一阶段已取得的证据

- 草稿 PR：`ningningzed-hash/ledger#1`；工作分支 `codex/loopforge-governance`，未合入 main。
- 治理回归：17 项通过，包含真实临时 Git 仓库中的知识补偿、rebase、废弃候选、重命名退役拦截，以及已审工作树和实际提交树的一致性验证。独立 agent 已审查实现，发现的问题逐项修复并复核。
- 远端 CI `46688929953` 与 `46690058400` 三项检查均成功。已取得实际运行结果：前端 89 项通过、构建通过；Rust/MySQL 210 项通过、15 项跳过。最终 PR head 的结果以 PR 必需检查为准；跳过项不计入已验证范围。
- 本地 security 检查已确认服务端 main 保护后，以 `部署准入未接通` 和退出码 1 拒绝放行，证明当前阻断有效，不代表生产隔离已实现。
- 平台试运行 `run-1796141715040992549` 在拉取 GitHub main 时遇到 `GnuTLS recv error (-110)`，检出阶段失败，所有 agent 尚未执行。该记录不作为准入门禁、业务执行或团队复用成功证据。
- 后续仍须取得：组织管理的隔离与权限证明、受信独立评审证明、可运行执行机、真实业务闭环、首次主干合并后的知识发布及下次任务检索、团队复用记录。七项标准继续按上表逐项验收。
