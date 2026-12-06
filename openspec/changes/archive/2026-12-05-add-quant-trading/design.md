# Design

## Context

- `market.rs` 已封装证券代码解析（`resolve` / `candidates`）与东方财富 / 新浪实时报价（`fetch_quotes`），并已通过 `KLINE_URL`（`push2his.eastmoney.com/api/qt/stock/kline/get`，`fqt=1` 前复权）拉取收盘价序列（`fetch_series`），港股/美股汇率通过 `133.HKDCNH`、`133.USDCNH` 实时获取。
- `alerts.rs` 已实现按行情日去重的涨跌提醒（美股跨北京时间午夜通过 `quote_day` 往前推 12 小时归属同一交易日），`lib.rs` 的 `spawn_alert_loop` 每小时运行一次后台线程并通过 `auth.active()` / `auth.if_current(&token, ...)` 保证多用户切换安全，经 `tauri-plugin-notification` 发送系统通知。
- `db.rs` 通过 `STATEMENTS` 建表（每位用户拥有独立 MySQL 数据库），金额统一用 `BIGINT` 整数“分”或明确标注缩放倍率；`backup.rs` 按外键顺序逐表导出 JSON，`OPTIONAL` 列表中的表在旧备份缺失时视为空表。
- `agent.rs` 通过 `tool_defs()` 暴露工具，所有读分析类工具均为纯只读，测试 `no_destructive_tools_exposed` 守护写操作边界。
- 前端「理财」页（`src/invest.tsx`）采用顶部 `seg` 切换栏组织 `行情 / 组合建议 / 利息计算`，图表统一复用 `src/charts.ts` 与 `src/viz.tsx` 原生 SVG 体系，不引入重型第三方图表库。

## Goals / Non-Goals

**Goals:**
- 全 Rust 原生实现策略与回测引擎，零外部运行时依赖（不需要 Python/Node 沙箱），回测毫秒级完成且核心计算全部纯函数可单测。
- 复用现有 A 股/ETF、港股、美股代码解析与前复权行情能力，通过本地 `quant_bar` 缓存大幅减少重复联网与限流。
- 模拟盘与真实账本在数据表、API、UI 和 AI 助手口径上彻底隔离，避免虚拟交易污染真实净资产与记账报表。
- 代码模块化拆分：后端拆为 `src-tauri/src/quant/` 子模块目录，前端拆为 `quant.tsx` + 子视图组件 + `quantText.ts` 纯函数，避免再产生千行单文件。

**Non-Goals:**
- 不接真实券商或交易所下单接口，不保存券商账号密码。
- 不支持自定义脚本语言执行（Python/JS/WASM 留待后续独立变更）。
- 不支持做空、杠杆融资融券、衍生品或分钟级高频回测。
- 不自动把模拟盘成交转为真实账本流水，不把模拟盘收益混入月度复盘的真实“投资”一节。

## Decisions

### 1. 数据结构与表设计（9 张 `quant_*` 表）

为避免耦合现有账本表，新增以下独立表（均创建于用户独立 MySQL 库）：

1. **`quant_bar`**（日线 OHLCV 缓存，不进备份）
   - `(secid VARCHAR(32), trade_date VARCHAR(10), open DOUBLE, high DOUBLE, low DOUBLE, close DOUBLE, volume DOUBLE, fetched_at BIGINT, PRIMARY KEY (secid, trade_date))`
   - 使用前复权价格（`fqt=1`），并在缓存过期或区间缺口时增量拉取覆盖。
2. **`quant_strategy`**（已保存策略定义）
   - `(id BIGINT PK AI, name VARCHAR(100), kind VARCHAR(32), symbols_json MEDIUMTEXT, params_json MEDIUMTEXT, cost_json MEDIUMTEXT, paper_enabled TINYINT DEFAULT 0, signal_enabled TINYINT DEFAULT 0, last_paper_day VARCHAR(10) NULL, created_at VARCHAR(32), updated_at VARCHAR(32))`
   - `kind` 枚举：`ma_cross | grid | mean_reversion | momentum_rotation | dca_rebalance`。
   - `symbols_json` 存 `[{ secid, code, name, weight? }]`；`params_json` 存策略强类型参数 JSON；`cost_json` 存佣金率、最低佣金、印花税率、滑点 bps、成交价模式（`next_open | close`）。
3. **`quant_backtest`**（保存的回测快照，便于历史对比）
   - `(id BIGINT PK AI, strategy_id BIGINT NULL, strategy_name VARCHAR(100), kind VARCHAR(32), symbols_json MEDIUMTEXT, params_json MEDIUMTEXT, start_date VARCHAR(10), end_date VARCHAR(10), initial_cash BIGINT, metrics_json MEDIUMTEXT, equity_json MEDIUMTEXT, trades_json MEDIUMTEXT, created_at VARCHAR(32))`
   - `strategy_id` 外键 `ON DELETE SET NULL`，删除策略后历史对比记录仍可保留。
4. **`quant_paper_account`**（模拟盘账户，当前每用户单默认账户，结构保留多账户扩展位）
   - `(id BIGINT PK AI, name VARCHAR(64), initial_cash BIGINT, cash BIGINT, commission_bps INT DEFAULT 3, stamp_duty_bps INT DEFAULT 5, slippage_bps INT DEFAULT 5, created_at VARCHAR(32), updated_at VARCHAR(32))`
   - `initial_cash` / `cash` 为人民币整数“分”。
5. **`quant_paper_position`**（模拟持仓）
   - `(id BIGINT PK AI, account_id BIGINT, secid VARCHAR(32), code VARCHAR(16), name VARCHAR(100), currency VARCHAR(8), shares BIGINT, avg_cost_cny DOUBLE, last_price_native DOUBLE NULL, last_fx DOUBLE NULL, last_buy_day VARCHAR(10) NULL, updated_at VARCHAR(32), UNIQUE (account_id, secid))`
   - `shares` 沿用 `portfolio::SHARE_SCALE`（× 10000）定点数；`last_buy_day` 用于校验 A 股模拟盘 T+1 可卖约束。
6. **`quant_paper_order`**（模拟委托与成交流水）
   - `(id BIGINT PK AI, account_id BIGINT, strategy_id BIGINT NULL, signal_id BIGINT NULL, secid VARCHAR(32), name VARCHAR(100), side VARCHAR(8), trade_date VARCHAR(10), shares BIGINT, price_native DOUBLE, fx_rate DOUBLE, price_cny DOUBLE, amount_cny BIGINT, fee_cny BIGINT, reason VARCHAR(255), created_at VARCHAR(32))`
   - `side` 为 `buy | sell`；金额与手续费均为人民币分。
7. **`quant_paper_snapshot`**（模拟盘每日净值快照）
   - `(account_id BIGINT, date VARCHAR(10), equity BIGINT, cash BIGINT, market_value BIGINT, PRIMARY KEY (account_id, date))`
8. **`quant_signal`**（策略信号历史）
   - `(id BIGINT PK AI, strategy_id BIGINT, strategy_name VARCHAR(100), secid VARCHAR(32), name VARCHAR(100), quote_day VARCHAR(10), side VARCHAR(16), ref_price DOUBLE, suggested_weight DOUBLE NULL, reason VARCHAR(255), status VARCHAR(16) DEFAULT 'pending', created_at VARCHAR(32))`
   - `side`：`buy | sell | rebalance`；`status`：`pending | executed | ignored`。
9. **`quant_signal_sent`**（通知去重运行状态，不进备份）
   - `(strategy_id BIGINT, secid VARCHAR(32), quote_day VARCHAR(10), side VARCHAR(16), PRIMARY KEY (strategy_id, secid, quote_day, side))`

### 2. Rust 模块组织（`src-tauri/src/quant/`）

避免把千行逻辑塞进单文件，按职责拆分为子模块：
- `src-tauri/src/quant/mod.rs`：公共 DTO、参数校验与统一导出。
- `src-tauri/src/quant/bars.rs`：`quant_bar` 缓存读写、区间缺口判定、调用 `market::fetch_ohlcv` 补拉与多标的时间轴对齐（按交易日并集/交集处理港美股与 A 股休市差异：多标的策略按共同交易日或前向填充最近有效收盘价，并在停牌/休市日禁止撮合该标的）。
- `src-tauri/src/quant/indicators.rs`：纯函数技术指标（SMA、EMA、RSI、布林带、区间动量收益率），全部独立单测。
- `src-tauri/src/quant/strategies.rs`：5 套内置策略的统一 `Strategy` 逻辑，给定截至 `T` 日（含）的历史 K 线切片输出目标动作 / 目标权重与中文触发理由；**策略接口物理上只接收 `bars[..=t]` 切片，从类型层面杜绝访问未来数据**。
- `src-tauri/src/quant/backtest.rs`：撮合引擎（次日开盘/当日收盘执行、滑点/佣金/印花税、A 股 100 股整数倍与 T+1 锁定）、基准净值生成与绩效指标计算（CAGR、最大回撤与修复天数、年化波动率、夏普比率、按完整买卖闭环统计胜率与盈亏比）。
- `src-tauri/src/quant/paper.rs`：模拟盘账户 CRUD、重置、手动模拟下单、策略步进执行（`step_paper_trading`，按 `(strategy_id, trade_date)` 幂等防重）、估值更新与每日净值快照。
- `src-tauri/src/quant/signals.rs`：信号评估纯函数、去重写入 `quant_signal` / `quant_signal_sent`、7 天旧记录清理、与 `alerts.rs` 共享行情日判定与通知文案格式化。

### 3. 前复权 OHLCV 拉取（扩展 `market.rs`）

- 在 `market.rs` 新增 `Bar { date, open, high, low, close, volume }` 与 `fetch_ohlcv(secid, start_date, end_date)`。
- 请求东方财富 `KLINE_URL`：`klt=101`（日线）、`fqt=1`（前复权）、`beg=YYYYMMDD`、`end=YYYYMMDD`、`fields2=f51,f52,f53,f54,f55,f56`（日期,开,收,高,低,量）。注意东方财富字段顺序 `f52=开, f53=收, f54=高, f55=低, f56=量`，解析函数必须附完整单元测试防字段错位。
- 对回测请求自动向前多拉取 `warmup_bars * 2` 个自然日，确保回测起点第一天就有完整均线/RSI 预热数据。
- 若多标的跨市场（如 A 股 ETF + 美股 ETF），回测引擎统一把单只标的按自身币种净值或按标的价格归一化（单标的按原币回测，避免历史每日汇率缺失引入噪音；跨币种多标的组合在回测说明中注明“按各标的自身币种价格等权/目标权重回测，不含历史汇率波动”；模拟盘则用 `market.rs` 实时离岸汇率折算人民币记账）。

### 4. 后台信号轮询复用

- 不另起第二个后台线程，直接在 `lib.rs` 现有 `spawn_alert_loop` 每小时循环中串行执行两步：
  1. `check_alerts(&app)`（现有涨跌提醒）
  2. `check_quant_signals(&app)`（新增策略信号扫描）
- `check_quant_signals` 先查询是否存在 `signal_enabled = 1` 的策略，无则直接 `Ok(())` 不联网；有则增量更新对应标的日线/报价并评估信号，发送通知前同样通过 `auth.if_current(&token, ...)` 校验当前登录会话，杜绝跨用户泄漏。

### 5. 前端集成与组件拆分

- `src/invest.tsx`：`Tab` 扩展为 `"market" | "advice" | "interest" | "quant"`，顶部切换栏新增「量化」。
- 量化页面拆分为 4 个小文件，保持单文件轻量易维护：
  - `src/quant.tsx`：子标签切换（`策略回测` | `模拟盘` | `信号提醒`）与数据加载编排。
  - `src/quantBacktest.tsx`：策略模板/参数表单（支持从自选/持仓一键选标的）、历史回测对比、KPI 卡片、复用 `src/viz.tsx` 与 `src/charts.ts` 绘制“策略 vs 基准”双折线图和回撤面积图、成交明细表。
  - `src/quantPaper.tsx`：模拟账户卡、策略启用/暂停与“按最新行情步进”按钮、手动模拟买卖弹窗、模拟持仓表、模拟净值走势与成交流水、重置确认弹窗。
  - `src/quantSignals.tsx`：立即检查按钮、信号时间线、状态筛选以及“执行到模拟盘 / 忽略”操作。
  - `src/quantText.ts` + `src/quantText.test.ts`：策略名称、参数摘要、收益/回撤/夏普比率格式化、信号方向文案及纯逻辑单测。

### 6. AI 助手只读工具（扩展 `agent.rs`）

- 新增两个只读工具：
  - `quant_overview`：返回策略清单（含最近回测摘要）、模拟盘总资产/现金/盈亏/持仓、近期 10 条信号。
  - `quant_backtest_detail(backtest_id)`：返回指定回测的完整指标、参数与最近成交摘要，辅助分析最大回撤原因、胜率/盈亏比与过拟合风险。
- 工具输出携带 `disclaimer` 字段，明确声明属于历史回测/模拟盘数据，不代表真实账本资产、不构成投资建议。

## Risks / Trade-offs

- **[东方财富历史 K 线偶尔限流或断连]** → 本地 `quant_bar` 缓存大幅减少重复请求；拉取沿用 `market.rs` 的退避重试，失败时给出明确提示并保留已有缓存数据。
- **[前复权随未来分红拆股变动]** → `quant_bar` 可在用户点击“强制刷新行情缓存”或尾部收盘价与新拉取重叠日偏差 > 0.5% 时自动全量重刷该标的缓存，防止复权因子变化造成价格断崖。
- **[跨市场日历差异（A 股 vs 美股/港股休市不同）]** → 多标的轮动/再平衡按交易日并集推进，某标的休市日沿用最近收盘价估算净值但禁止在该日成交，并在成交/信号中说明顺延至下一交易日。
- **[策略过拟合误导用户]** → 回测结果页固定展示基准买入持有对比、交易次数、总交易成本与“历史回测不代表未来收益”风险提示；AI 助手分析工具显式引导检查样本外与成本敏感性。
- **[每小时轮询无法覆盖盘中秒级信号]** → 本版本定位日线级策略研究与收盘/定时信号提醒，接受小时级粒度，换取低功耗与不触发行情源封禁。

## Migration Plan

- `db::migrate`：在 `STATEMENTS` 中新增 9 张 `quant_*` 表（全部 `CREATE TABLE IF NOT EXISTS`），对已有用户库完全向后兼容，无需修改任何既有表结构。
- `backup.rs`：将 7 张需持久化的量化表（`quant_strategy`、`quant_backtest`、`quant_paper_account`、`quant_paper_position`、`quant_paper_order`、`quant_paper_snapshot`、`quant_signal`）按外键依赖顺序加入 `TABLES` 与 `OPTIONAL`；`quant_bar` 与 `quant_signal_sent` 不进备份。
- 回滚：旧版本完全忽略新增表，回滚代码不会损坏任何既有记账、资产或持仓数据。
