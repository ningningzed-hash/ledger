# Tasks

## 1. 数据结构、备份与历史日线缓存（Phase 1）

- [x] 1.1 `src-tauri/src/db.rs`：`STATEMENTS` 新增 9 张表（`quant_bar`、`quant_strategy`、`quant_backtest`、`quant_paper_account`、`quant_paper_position`、`quant_paper_order`、`quant_paper_snapshot`、`quant_signal`、`quant_signal_sent`）；验证：对已有数据库重复执行 `db::migrate` 无报错，`cargo test` 通过
- [x] 1.2 `src-tauri/src/backup.rs`：将 7 张需持久化的量化表（不含 `quant_bar` 和 `quant_signal_sent`）按外键顺序加入 `TABLES` 与 `OPTIONAL`；验证：新增单元测试覆盖“不含量化表的旧备份恢复成功”与“含策略/回测/模拟盘数据的导出→恢复往返逐表一致”
- [x] 1.3 `src-tauri/src/market.rs`：新增 `Bar` 结构与 `parse_ohlcv` / `fetch_ohlcv(secid, start_date, end_date)`（前复权 `fqt=1`、`fields2=f51,f52,f53,f54,f55,f56`，拒绝 `OF.` 场外基金）；验证：单元测试覆盖字段顺序解析（开/收/高/低/量）、非法行过滤、`OF.` 被拒
- [x] 1.4 新建 `src-tauri/src/quant/bars.rs`：实现 `quant_bar` 缓存读写、区间缺口与前复权漂移检测（重叠日收盘偏差 > 0.5% 自动全量重刷）、强制刷新开关以及多标的交易日对齐；验证：用桩拉取函数单测覆盖首次拉取写缓存、命中缓存不联网、尾部增量补拉、跨市场休市日对齐

## 2. Rust 原生策略与回测引擎（Phase 1）

- [x] 2.1 新建 `src-tauri/src/quant/indicators.rs`：实现纯函数技术指标 `sma`、`ema`、`rsi`、`bollinger_bands`、`momentum_return`；验证：单元测试覆盖标准手工样例、预热期前返回 `None`、平盘/零波动不产生 `NaN`
- [x] 2.2 新建 `src-tauri/src/quant/strategies.rs`：定义 5 类参数化策略（`ma_cross`、`grid`、`mean_reversion`、`momentum_rotation`、`dca_rebalance`）的强类型参数结构、参数校验与按截至 `T` 日切片评估信号接口；验证：单元测试覆盖 5 套策略的正常信号触发以及全部非法参数组合被拒（如短周期 ≥ 长周期、网格下限 ≥ 上限、目标权重之和 ≠ 100%、动量标的数不足）
- [x] 2.3 新建 `src-tauri/src/quant/backtest.rs`：实现防未来函数撮合引擎（默认 `T` 日收盘信号 → `T+1` 日开盘价成交，可选 `T` 日收盘成交）、交易成本（佣金/最低佣金/A 股卖出印花税/滑点 bps）、A 股 100 股整数倍与 T+1 锁定、基准净值对比及绩效指标（累计收益、CAGR、基准超额收益、最大回撤及修复天数、年化波动率、夏普比率、胜率、盈亏比）；验证：单元测试覆盖次日开盘防未来函数、A 股整手与 T+1 限制、成本精确扣除、零交易无 NaN、单标的与多标的动量/再平衡闭环
- [x] 2.4 新建 `src-tauri/src/quant/mod.rs`：实现策略 CRUD（保存/编辑/复制/删除）与回测快照保存/列表/删除，在 `src-tauri/src/lib.rs` 注册 Phase 1 Tauri 命令；验证：隔离 MySQL 集成测试覆盖策略 CRUD、运行回测与历史回测保存对比，且多用户库完全隔离

## 3. 前端「理财 → 量化 → 策略回测」界面（Phase 1）

- [x] 3.1 `src/api.ts`：补全量化策略、回测请求与结果的 TypeScript 类型定义和 invoke 封装；新增 `src/quantText.ts` 与 `src/quantText.test.ts`（策略标签、参数摘要、百分比/夏普/回撤格式化）；验证：`pnpm test` 通过
- [x] 3.2 `src/invest.tsx` 新增第 4 个标签页「量化」，新建 `src/quant.tsx`（子区导航：`策略回测 | 模拟盘 | 信号提醒`）与 `src/quantBacktest.tsx`：支持选择 5 类策略模板、证券代码输入与“从自选/持仓带入”、参数与成本配置、运行回测、复用 `src/viz.tsx` & `src/charts.ts` 绘制策略 vs 基准双折线图和回撤图、KPI 卡片、成交明细表、历史回测保存与对比，以及“历史回测不代表未来收益”风险声明；验证：`pnpm build` 通过，图表/表格双模式切换正常

## 4. 隔离模拟盘 Paper Trading（Phase 2）

- [x] 4.1 新建 `src-tauri/src/quant/paper.rs`：实现模拟盘账户初始化（默认 100,000 元，可配初始本金与费率）、查询总览（结合最新报价与离岸汇率折算人民币市值/盈亏）、重置模拟盘、手动模拟买入/卖出（校验可用资金、持仓可卖份额、A 股整手与 T+1、扣费）、每日净值快照 `quant_paper_snapshot`；验证：集成测试覆盖资金不足/超卖/T+1 拒绝、跨币种（港美股）人民币折算、重置清空且确认不改动任何真实账本表（`account` / `txn` / `holding`）
- [x] 4.2 `src-tauri/src/quant/paper.rs`：实现策略绑定模拟盘开关（`paper_enabled`）与 `step_paper_trading` 步进执行（拉取最新日线/报价评估所有启用策略，按 `(strategy_id, trade_date)` 幂等防重复下单，记录成交与当日快照）；在 `lib.rs` 注册模拟盘命令；验证：集成测试覆盖同一行情日重复步进幂等不重复下单、策略暂停后不再执行、多用户模拟盘隔离
- [x] 4.3 `src/api.ts` 补充模拟盘命令封装；新建 `src/quantPaper.tsx`：实现首次创建引导、账户总资产/现金/浮动盈亏卡、绑定策略启停与“按最新行情步进”按钮、手动模拟买卖弹窗、持仓明细表、模拟权益走势图、成交流水与带二次确认的“重置模拟盘”；验证：`pnpm test` 与 `pnpm build` 通过

## 5. 策略信号中心与后台通知（Phase 3）

- [x] 5.1 新建 `src-tauri/src/quant/signals.rs`：实现信号评估纯函数、按 `(strategy_id, secid, quote_day, side)` 去重写入 `quant_signal` / `quant_signal_sent`（复用 `alerts::quote_day` 处理美股跨午夜，自动清理 7 天前去重记录）、列出信号历史、忽略信号与“一键执行到模拟盘”；验证：单元测试覆盖同日不重复推送、隔日新信号触发、美股跨午夜归属、忽略与一键同步模拟盘状态流转
- [x] 5.2 `src-tauri/src/lib.rs`：在现有 `spawn_alert_loop` 每小时循环中追加 `check_quant_signals(&app)`（无监控策略时不联网，发送系统通知前通过 `auth.if_current` 防跨用户推送，通知文案带“模拟信号，非投资建议”），并暴露手动“立即检查信号”与信号管理命令；验证：测试覆盖无监控策略跳过、用户切换后不推送旧用户通知
- [x] 5.3 `src/api.ts` 补充信号命令封装；新建 `src/quantSignals.tsx`：展示各策略的信号监控开关、“立即检查信号”按钮、按时间倒序的信号历史（状态筛选：`全部 / 待处理 / 已同步 / 已忽略`）及“执行到模拟盘 / 忽略”操作；验证：`pnpm test` 与 `pnpm build` 通过

## 6. AI 财务助手只读分析联动（Phase 3）

- [x] 6.1 `src-tauri/src/agent.rs`：新增只读工具 `quant_overview` 与 `quant_backtest_detail`（返回策略回测核心绩效、模拟盘总览/持仓、近期信号，金额换算为元，附带免责声明且明确区分于真实净资产）；验证：单元测试覆盖有数据与空数据输出格式，且 `no_destructive_tools_exposed` 测试保持通过

## 7. 集成验收与文档

- [x] 7.1 运行全量校验：`pnpm test`、`pnpm build`、`cd src-tauri && cargo test --lib -- --test-threads=1`（隔离测试 MySQL）全部通过，零编译警告
- [ ] 7.2 在真实窗口（`pnpm tauri dev`）逐项验收：对 `1.510300` 和 `105.QQQ` 分别跑双均线、网格与动量轮动回测并对比历史结果；初始化模拟盘并步进执行与手动下单，确认真实总览净资产与账目完全无变化；触发一次策略信号检查并验证一键同步到模拟盘；向财务助手提问回测回撤与模拟盘表现
- [x] 7.3 更新 `README.md` 补充量化回测、模拟盘与策略信号提醒的使用说明及免责声明

## Workflow follow-up

- 全部任务实现并真机验收后，使用 `/opsx:archive` 将 `add-quant-trading` 归档并同步 delta specs 至主 `openspec/specs/`。
