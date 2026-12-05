//! 量化交易模块:历史前复权日线缓存、内置策略与回测引擎、隔离模拟盘及策略信号提醒。
pub mod backtest;
pub mod bars;
pub mod indicators;
pub mod paper;
pub mod signals;
pub mod strategies;

use crate::core::{self, Error, Result};
use crate::db::Conn;
use crate::market;
use mysql::prelude::Queryable;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

pub use backtest::{BacktestMetrics, BacktestResult, EquityPoint, TradeRecord};
pub use strategies::{CostConfig, ExecMode, StrategyKind, SymbolSpec, ValidatedStrategy};

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct StrategyRecord {
    pub id: i64,
    pub name: String,
    pub kind: StrategyKind,
    pub symbols: Vec<SymbolSpec>,
    pub params: Value,
    pub cost: CostConfig,
    pub paper_enabled: bool,
    pub signal_enabled: bool,
    pub last_paper_day: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct StrategyInput {
    pub name: String,
    pub kind: StrategyKind,
    pub symbols: Vec<SymbolSpec>,
    pub params: Value,
    #[serde(default)]
    pub cost: CostConfig,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct BacktestRequest {
    pub strategy_id: Option<i64>,
    pub strategy_name: String,
    pub kind: StrategyKind,
    pub symbols: Vec<SymbolSpec>,
    pub params: Value,
    #[serde(default)]
    pub cost: CostConfig,
    pub start_date: String,
    pub end_date: String,
    pub initial_cash: f64,
    #[serde(default)]
    pub force_refresh: bool,
    #[serde(default)]
    pub save: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SavedBacktest {
    pub id: i64,
    pub strategy_id: Option<i64>,
    pub strategy_name: String,
    pub kind: StrategyKind,
    pub symbols: Vec<SymbolSpec>,
    pub params: Value,
    pub start_date: String,
    pub end_date: String,
    pub initial_cash: f64,
    pub metrics: BacktestMetrics,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SavedBacktestDetail {
    pub summary: SavedBacktest,
    pub equity_curve: Vec<EquityPoint>,
    pub trades: Vec<TradeRecord>,
}

fn now_iso() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

pub fn resolve_symbol(code: &str) -> Result<SymbolSpec> {
    if code.trim().to_ascii_uppercase().starts_with(market::FUND_PREFIX) {
        return Err(Error::Invalid("当前仅支持 A 股 / 场内 ETF 与港美股场内证券，不支持场外基金".into()));
    }
    let q = market::resolve(code)?;
    Ok(SymbolSpec { secid: q.secid, code: q.code, name: q.name, weight: None })
}

type StratRow = (i64, String, String, String, String, String, i8, i8, Option<String>, String, String);

fn map_strategy((id, name, kind, sym_j, par_j, cost_j, pe, se, lpd, ca, ua): StratRow) -> Result<StrategyRecord> {
    Ok(StrategyRecord {
        id,
        name,
        kind: StrategyKind::parse(&kind)?,
        symbols: serde_json::from_str(&sym_j).unwrap_or_default(),
        params: serde_json::from_str(&par_j).unwrap_or(Value::Null),
        cost: serde_json::from_str(&cost_j).unwrap_or_default(),
        paper_enabled: pe != 0,
        signal_enabled: se != 0,
        last_paper_day: lpd,
        created_at: ca,
        updated_at: ua,
    })
}

pub fn list_strategies(c: &mut Conn) -> Result<Vec<StrategyRecord>> {
    let rows: Vec<StratRow> = c.query(
        "SELECT id, name, kind, symbols_json, params_json, cost_json, paper_enabled, signal_enabled, last_paper_day, created_at, updated_at
         FROM quant_strategy ORDER BY updated_at DESC, id DESC",
    )?;
    rows.into_iter().map(map_strategy).collect()
}

pub fn get_strategy(c: &mut Conn, id: i64) -> Result<StrategyRecord> {
    let row: Option<StratRow> = c.exec_first(
        "SELECT id, name, kind, symbols_json, params_json, cost_json, paper_enabled, signal_enabled, last_paper_day, created_at, updated_at
         FROM quant_strategy WHERE id=?",
        (id,),
    )?;
    map_strategy(row.ok_or_else(|| Error::Invalid("策略不存在".into()))?)
}

pub fn save_strategy(c: &mut Conn, input: &StrategyInput) -> Result<StrategyRecord> {
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(Error::Invalid("策略名称需为 1–80 个字符".into()));
    }
    strategies::validate(input.kind, &input.symbols, &input.params, &input.cost)?;
    let now = now_iso();
    c.exec_drop(
        "INSERT INTO quant_strategy (name, kind, symbols_json, params_json, cost_json, created_at, updated_at)
         VALUES (?,?,?,?,?,?,?)",
        (
            name,
            input.kind.as_str(),
            serde_json::to_string(&input.symbols).unwrap(),
            serde_json::to_string(&input.params).unwrap(),
            serde_json::to_string(&input.cost).unwrap(),
            &now,
            &now,
        ),
    )?;
    let id = core::last_id(c)?;
    get_strategy(c, id)
}

pub fn update_strategy(c: &mut Conn, id: i64, input: &StrategyInput) -> Result<StrategyRecord> {
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(Error::Invalid("策略名称需为 1–80 个字符".into()));
    }
    strategies::validate(input.kind, &input.symbols, &input.params, &input.cost)?;
    let now = now_iso();
    c.exec_drop(
        "UPDATE quant_strategy SET name=?, kind=?, symbols_json=?, params_json=?, cost_json=?, updated_at=? WHERE id=?",
        (
            name,
            input.kind.as_str(),
            serde_json::to_string(&input.symbols).unwrap(),
            serde_json::to_string(&input.params).unwrap(),
            serde_json::to_string(&input.cost).unwrap(),
            &now,
            id,
        ),
    )?;
    get_strategy(c, id)
}

pub fn set_strategy_flags(c: &mut Conn, id: i64, paper_enabled: Option<bool>, signal_enabled: Option<bool>) -> Result<StrategyRecord> {
    let cur = get_strategy(c, id)?;
    let pe = paper_enabled.unwrap_or(cur.paper_enabled);
    let se = signal_enabled.unwrap_or(cur.signal_enabled);
    c.exec_drop(
        "UPDATE quant_strategy SET paper_enabled=?, signal_enabled=?, updated_at=? WHERE id=?",
        (if pe { 1 } else { 0 }, if se { 1 } else { 0 }, now_iso(), id),
    )?;
    get_strategy(c, id)
}

pub fn delete_strategy(c: &mut Conn, id: i64) -> Result<()> {
    c.exec_drop("DELETE FROM quant_strategy WHERE id=?", (id,))?;
    Ok(())
}

/// 运行回测(自动拉取/复用本地 `quant_bar` 缓存);可选保存快照到 `quant_backtest`
pub fn run_backtest_with(
    c: &mut Conn,
    req: &BacktestRequest,
    today: &str,
    fetcher: &impl Fn(&str, &str, &str) -> Result<Vec<market::Bar>>,
) -> Result<(BacktestResult, Option<i64>)> {
    let validated = strategies::validate(req.kind, &req.symbols, &req.params, &req.cost)?;
    let warm_start = bars::warmup_start_date(&req.start_date, validated.warmup_bars())?;
    if req.start_date > req.end_date {
        return Err(Error::Invalid("开始日期不能晚于结束日期".into()));
    }
    let now_ts = chrono::Utc::now().timestamp();
    let mut series = HashMap::new();
    for s in &validated.symbols {
        let b = bars::ensure_bars_with(c, &s.secid, &warm_start, &req.end_date, today, now_ts, req.force_refresh, fetcher)?;
        series.insert(s.secid.clone(), b);
    }
    let res = backtest::run(&validated, &series, &req.start_date, &req.end_date, req.initial_cash)?;
    let saved_id = if req.save {
        Some(save_backtest_record(c, req, &res)?)
    } else {
        None
    };
    Ok((res, saved_id))
}

pub fn run_backtest(c: &mut Conn, req: &BacktestRequest, today: &str) -> Result<(BacktestResult, Option<i64>)> {
    let lp = crate::longport::get_config(c).ok();
    run_backtest_with(c, req, today, &|s, a, b| market::fetch_ohlcv_with_longport(lp.as_ref(), s, a, b))
}

pub fn save_backtest_record(c: &mut Conn, req: &BacktestRequest, res: &BacktestResult) -> Result<i64> {
    let name = if req.strategy_name.trim().is_empty() {
        "未命名回测".to_string()
    } else {
        req.strategy_name.trim().chars().take(80).collect()
    };
    let initial_cents = (req.initial_cash * 100.0).round() as i64;
    c.exec_drop(
        "INSERT INTO quant_backtest
         (strategy_id, strategy_name, kind, symbols_json, params_json, start_date, end_date, initial_cash, metrics_json, equity_json, trades_json, created_at)
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
        (
            req.strategy_id,
            &name,
            req.kind.as_str(),
            serde_json::to_string(&req.symbols).unwrap(),
            serde_json::to_string(&req.params).unwrap(),
            &res.start_date,
            &res.end_date,
            initial_cents,
            serde_json::to_string(&res.metrics).unwrap(),
            serde_json::to_string(&res.equity_curve).unwrap(),
            serde_json::to_string(&res.trades).unwrap(),
            now_iso(),
        ),
    )?;
    core::last_id(c)
}

type BtSummaryRow = (i64, Option<i64>, String, String, String, String, String, String, i64, String, String);

fn map_bt_summary((id, sid, name, kind, sj, pj, sd, ed, ic, mj, ca): BtSummaryRow) -> Result<SavedBacktest> {
    Ok(SavedBacktest {
        id,
        strategy_id: sid,
        strategy_name: name,
        kind: StrategyKind::parse(&kind)?,
        symbols: serde_json::from_str(&sj).unwrap_or_default(),
        params: serde_json::from_str(&pj).unwrap_or(Value::Null),
        start_date: sd,
        end_date: ed,
        initial_cash: ic as f64 / 100.0,
        metrics: serde_json::from_str(&mj).map_err(|e| Error::Db(format!("回测指标解析失败:{e}")))?,
        created_at: ca,
    })
}

pub fn list_backtests(c: &mut Conn, limit: usize) -> Result<Vec<SavedBacktest>> {
    let rows: Vec<BtSummaryRow> = c.exec(
        "SELECT id, strategy_id, strategy_name, kind, symbols_json, params_json, start_date, end_date, initial_cash, metrics_json, created_at
         FROM quant_backtest ORDER BY id DESC LIMIT ?",
        (limit.clamp(1, 100),),
    )?;
    rows.into_iter().map(map_bt_summary).collect()
}

pub fn get_backtest_detail(c: &mut Conn, id: i64) -> Result<SavedBacktestDetail> {
    let row: Option<mysql::Row> = c.exec_first(
        "SELECT id, strategy_id, strategy_name, kind, symbols_json, params_json, start_date, end_date, initial_cash, metrics_json, equity_json, trades_json, created_at
         FROM quant_backtest WHERE id=?",
        (id,),
    )?;
    let r = row.ok_or_else(|| Error::Invalid("回测记录不存在".into()))?;
    let summary = map_bt_summary((
        r.get(0).unwrap(),
        r.get(1).unwrap_or(None),
        r.get(2).unwrap(),
        r.get(3).unwrap(),
        r.get(4).unwrap(),
        r.get(5).unwrap(),
        r.get(6).unwrap(),
        r.get(7).unwrap(),
        r.get(8).unwrap(),
        r.get(9).unwrap(),
        r.get(12).unwrap(),
    ))?;
    let eqj: String = r.get(10).unwrap_or_default();
    let trj: String = r.get(11).unwrap_or_default();
    Ok(SavedBacktestDetail {
        summary,
        equity_curve: serde_json::from_str(&eqj).unwrap_or_default(),
        trades: serde_json::from_str(&trj).unwrap_or_default(),
    })
}

pub fn delete_backtest(c: &mut Conn, id: i64) -> Result<()> {
    c.exec_drop("DELETE FROM quant_backtest WHERE id=?", (id,))?;
    Ok(())
}

/// 供 AI 财务助手只读调用:工具定义与只读查询分发
pub fn tool_defs() -> Vec<Value> {
    vec![
        crate::agent::tool(
            "quant_overview",
            "只读查询量化模块总览:已保存策略及最近回测绩效、模拟盘虚拟总资产/现金/累计收益/模拟持仓、近期策略信号。这些均为历史回测或模拟盘虚拟数据,绝不是真实账本资产,也不构成投资建议。",
            serde_json::json!({}),
            &[],
        ),
        crate::agent::tool(
            "quant_backtest_detail",
            "只读查询指定回测记录(backtest_id)的详细参数、核心绩效指标(年化、基准、最大回撤、夏普、胜率、盈亏比、成本)与最近成交记录,用于分析策略风险与过拟合。",
            serde_json::json!({
                "backtest_id": {"type": "integer", "description": "回测记录 ID(从 quant_overview 获取)"}
            }),
            &["backtest_id"],
        ),
    ]
}

pub fn run_agent_tool(c: &mut Conn, name: &str, args: &Value) -> Option<Result<Value>> {
    match name {
        "quant_overview" => Some(agent_quant_overview(c)),
        "quant_backtest_detail" => Some(agent_backtest_detail(c, args)),
        _ => None,
    }
}

fn agent_quant_overview(c: &mut Conn) -> Result<Value> {
    let strategies = list_strategies(c)?;
    let backtests = list_backtests(c, 10)?;
    let paper = paper::get_view_cached(c)?;
    let signals = signals::list_signals(c, None, 10)?;
    Ok(serde_json::json!({
        "disclaimer": "以下均为历史回测或模拟盘虚拟数据，不代表真实账本资产，也不构成投资建议。",
        "strategy_count": strategies.len(),
        "strategies": strategies.iter().map(|s| serde_json::json!({
            "id": s.id, "name": s.name, "kind": s.kind,
            "symbols": s.symbols.iter().map(|x| &x.name).collect::<Vec<_>>(),
            "paper_enabled": s.paper_enabled, "signal_enabled": s.signal_enabled,
        })).collect::<Vec<_>>(),
        "recent_backtests": backtests.iter().map(|b| serde_json::json!({
            "id": b.id, "name": b.strategy_name, "kind": b.kind,
            "range": format!("{} 至 {}", b.start_date, b.end_date),
            "total_return_pct": b.metrics.total_return_pct,
            "cagr_pct": b.metrics.cagr_pct,
            "benchmark_return_pct": b.metrics.benchmark_return_pct,
            "max_drawdown_pct": b.metrics.max_drawdown_pct,
            "sharpe_ratio": b.metrics.sharpe_ratio,
            "trade_count": b.metrics.trade_count,
            "total_fee": b.metrics.total_fee,
        })).collect::<Vec<_>>(),
        "paper_account": paper.map(|p| serde_json::json!({
            "name": p.account.name,
            "initial_cash_yuan": p.account.initial_cash as f64 / 100.0,
            "cash_yuan": p.account.cash as f64 / 100.0,
            "market_value_yuan": p.market_value as f64 / 100.0,
            "total_equity_yuan": p.total_equity as f64 / 100.0,
            "total_pnl_yuan": p.total_pnl as f64 / 100.0,
            "total_return_pct": p.total_return_pct,
            "positions": p.positions.iter().map(|pos| serde_json::json!({
                "name": pos.name, "code": pos.code, "shares": pos.shares,
                "market_value_yuan": pos.market_value_cny as f64 / 100.0,
                "pnl_yuan": pos.pnl_cny as f64 / 100.0, "pnl_pct": pos.pnl_pct,
            })).collect::<Vec<_>>(),
        })),
        "recent_signals": signals.iter().map(|s| serde_json::json!({
            "date": s.quote_day, "strategy": s.strategy_name, "name": s.name,
            "side": s.side, "ref_price": s.ref_price, "status": s.status, "reason": s.reason,
        })).collect::<Vec<_>>(),
    }))
}

fn agent_backtest_detail(c: &mut Conn, args: &Value) -> Result<Value> {
    let id = args.get("backtest_id").and_then(Value::as_i64)
        .or_else(|| args.get("backtest_id").and_then(Value::as_str).and_then(|s| s.parse().ok()))
        .ok_or_else(|| Error::Invalid("缺少 backtest_id".into()))?;
    let d = get_backtest_detail(c, id)?;
    let tail_trades: Vec<_> = d.trades.iter().rev().take(20).collect();
    Ok(serde_json::json!({
        "disclaimer": "以下为历史回测结果，不代表未来收益，也不构成投资建议。请注意结合交易次数、交易成本与基准对比评估过拟合风险。",
        "id": d.summary.id,
        "strategy_name": d.summary.strategy_name,
        "kind": d.summary.kind,
        "symbols": d.summary.symbols,
        "params": d.summary.params,
        "range": format!("{} 至 {}", d.summary.start_date, d.summary.end_date),
        "initial_cash_yuan": d.summary.initial_cash,
        "metrics": d.summary.metrics,
        "recent_trades_sample": tail_trades,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{backup, core, testdb::TestDb};
    use serde_json::json;

    fn sample_bars() -> Vec<market::Bar> {
        let start = chrono::NaiveDate::from_ymd_opt(2025, 1, 2).unwrap();
        // 先跌后涨触发双均线金叉
        let closes = [10.0, 9.8, 9.5, 9.2, 8.9, 8.7, 8.8, 9.1, 9.6, 10.2, 10.8, 11.2, 11.6, 12.0];
        closes
            .iter()
            .enumerate()
            .map(|(i, &c)| {
                let d = start + chrono::Duration::days(i as i64);
                market::Bar { date: d.format("%Y-%m-%d").to_string(), open: c * 0.99, high: c * 1.01, low: c * 0.98, close: c, volume: 10000.0 }
            })
            .collect()
    }

    #[test]
    fn agent_tools_are_readonly() {
        let defs = tool_defs();
        let names: Vec<&str> = defs.iter().filter_map(|t| t["function"]["name"].as_str()).collect();
        assert_eq!(names, vec!["quant_overview", "quant_backtest_detail"]);
    }

    #[test]
    fn db_strategy_backtest_paper_signal_and_backup_roundtrip() {
        let db = TestDb::new();
        let mut c = db.conn();
        // 先建立真实账户用于校验隔离
        let real_acc = core::add_account(&mut c, "招行储蓄卡", "deposit", "CNY", 50_000_00, "2025-01-01").unwrap();
        let real_nw_before = core::net_worth(&mut c).unwrap().net;

        // 1. 策略 CRUD
        let s = save_strategy(&mut c, &StrategyInput {
            name: "沪深300双均线".into(),
            kind: StrategyKind::MaCross,
            symbols: vec![SymbolSpec { secid: "1.510300".into(), code: "510300".into(), name: "沪深300ETF".into(), weight: None }],
            params: json!({"ma_type":"sma","short_window":2,"long_window":4}),
            cost: CostConfig::default(),
        }).unwrap();
        assert_eq!(list_strategies(&mut c).unwrap().len(), 1);
        set_strategy_flags(&mut c, s.id, Some(true), Some(true)).unwrap();

        // 2. 运行回测并保存 + 验证缓存命中(fetcher 仅被调一次)
        let fetch_count = std::cell::Cell::new(0usize);
        let fetcher = |_secid: &str, _a: &str, _b: &str| -> Result<Vec<market::Bar>> {
            fetch_count.set(fetch_count.get() + 1);
            Ok(sample_bars())
        };
        let req = BacktestRequest {
            strategy_id: Some(s.id), strategy_name: s.name.clone(), kind: s.kind,
            symbols: s.symbols.clone(), params: s.params.clone(), cost: s.cost.clone(),
            start_date: "2025-01-06".into(), end_date: "2025-01-15".into(),
            initial_cash: 100_000.0, force_refresh: false, save: true,
        };
        let (res, saved_id) = run_backtest_with(&mut c, &req, "2025-01-15", &fetcher).unwrap();
        assert!(saved_id.is_some());
        assert_eq!(fetch_count.get(), 1);
        let _ = run_backtest_with(&mut c, &req, "2025-01-15", &fetcher).unwrap();
        assert_eq!(fetch_count.get(), 1, "同区间二次回测应命中 quant_bar 缓存");
        assert_eq!(list_backtests(&mut c, 10).unwrap().len(), 2);
        assert_eq!(get_backtest_detail(&mut c, saved_id.unwrap()).unwrap().equity_curve.len(), res.equity_curve.len());

        // 3. 模拟盘初始化、美股跨币种折算、A股 T+1 拒绝、幂等步进与真实账本隔离
        let pv = paper::init_account(&mut c, &paper::PaperInitInput {
            name: None, initial_cash: 100_000_00, commission_bps: Some(3), stamp_duty_bps: Some(5), slippage_bps: Some(0),
        }, "2025-01-15").unwrap();
        assert_eq!(pv.total_equity, 100_000_00);

        // 买入美股 10 股 @ 500 USD, 汇率 7.2 -> 36,000 元
        let us_order = paper::execute_order_at_price(&mut c, "2025-01-15", None, None, "105.QQQ", "QQQ", "纳指ETF", "buy", 10.0, 500.0, 7.2, "测试美股").unwrap();
        assert_eq!(us_order.amount_cny, 36_000_00);
        // 买入 A 股 100 股后当日卖出必须因 T+1 失败
        paper::execute_order_at_price(&mut c, "2025-01-15", None, None, "1.510300", "510300", "沪深300ETF", "buy", 100.0, 4.0, 1.0, "买A股").unwrap();
        assert!(paper::execute_order_at_price(&mut c, "2025-01-15", None, None, "1.510300", "510300", "沪深300ETF", "sell", 100.0, 4.0, 1.0, "当日卖").is_err());

        // 确认真实账本丝毫未动
        assert_eq!(core::net_worth(&mut c).unwrap().net, real_nw_before);
        assert_eq!(core::list_accounts(&mut c).unwrap()[0].id, real_acc);
        assert!(core::list_all_txns(&mut c).unwrap().is_empty());

        // 4. 策略步进幂等 + 信号扫描去重与一键同步/忽略
        let pricer = |secids: &[String]| -> HashMap<String, std::result::Result<market::Price, String>> {
            secids.iter().map(|s| (s.clone(), Ok(market::Price {
                secid: s.clone(), name: "沪深300ETF".into(), price: 12.0, currency: "CNY".into(), price_cny: 12.0, time: Some("2025-01-15 15:00".into()),
            }))).collect()
        };
        let step1 = paper::step_paper_trading_with(&mut c, "2025-01-15", &fetcher, &pricer).unwrap();
        let step2 = paper::step_paper_trading_with(&mut c, "2025-01-15", &fetcher, &pricer).unwrap();
        assert_eq!(step2.executed_orders, 0, "同一行情日重复步进不得重复下单");
        let _ = step1;

        let quote_fetcher = |secids: &[String]| -> Result<Vec<market::Quote>> {
            Ok(secids.iter().map(|s| market::Quote {
                secid: s.clone(), code: "510300".into(), name: "沪深300ETF".into(),
                price: Some(12.0), change: Some(0.2), change_pct: Some(1.7),
                open: Some(11.8), high: Some(12.1), low: Some(11.7), prev_close: Some(11.8),
                time: Some("2025-01-15 15:00".into()),
            }).collect())
        };
        let _ = signals::scan_once_with(&mut c, "2025-01-15", &fetcher, &quote_fetcher).unwrap();
        let scan2 = signals::scan_once_with(&mut c, "2025-01-15", &fetcher, &quote_fetcher).unwrap();
        assert!(scan2.new_signals.is_empty(), "同日二次扫描应命中去重不再重复写入");

        // 5. AI 只读工具输出
        let ov = run_agent_tool(&mut c, "quant_overview", &json!({})).unwrap().unwrap();
        assert!(ov["disclaimer"].as_str().unwrap().contains("不代表真实账本资产"));
        assert_eq!(ov["strategy_count"], 1);
        let det = run_agent_tool(&mut c, "quant_backtest_detail", &json!({"backtest_id": saved_id.unwrap()})).unwrap().unwrap();
        assert_eq!(det["id"], saved_id.unwrap());

        // 6. 备份与恢复往返 + 旧备份(无 quant 表)兼容
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("quant.json");
        backup::write_dump(&mut c, &f).unwrap();
        let db2 = TestDb::new();
        let mut c2 = db2.conn();
        backup::restore(&mut c2, &tmp.path().join("safety"), &f).unwrap();
        assert_eq!(list_strategies(&mut c2).unwrap().len(), 1);
        assert_eq!(list_backtests(&mut c2, 10).unwrap().len(), 2);
        assert!(paper::get_view_cached(&mut c2).unwrap().unwrap().positions.len() >= 2);

        // 剥离所有 quant_* 表模拟旧备份恢复
        let mut old_doc = backup::dump(&mut c).unwrap();
        let tbls = old_doc["tables"].as_object_mut().unwrap();
        for k in ["quant_strategy", "quant_backtest", "quant_paper_account", "quant_paper_position", "quant_signal", "quant_paper_order", "quant_paper_snapshot"] {
            tbls.remove(k);
        }
        let old_file = tmp.path().join("old.json");
        std::fs::write(&old_file, serde_json::to_vec(&old_doc).unwrap()).unwrap();
        backup::restore(&mut c2, &tmp.path().join("safety2"), &old_file).unwrap();
        assert!(list_strategies(&mut c2).unwrap().is_empty());
        assert!(paper::get_view_cached(&mut c2).unwrap().is_none());
    }
}
