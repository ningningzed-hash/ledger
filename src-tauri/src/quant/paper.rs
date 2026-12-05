//! 隔离模拟盘(Paper Trading):独立虚拟资金、模拟持仓、模拟成交流水、每日净值快照与策略步进执行。
//!
//! 严格边界:本模块绝不读写真实账本表(account / valuation / txn / holding / budget / goal)。
use crate::core::{self, Error, Result};
use crate::db::Conn;
use crate::market::{self, Bar, Price};
use crate::portfolio::SHARE_SCALE;
use crate::quant::{backtest, bars, list_strategies, strategies};
use mysql::prelude::Queryable;
use mysql::TxOpts;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PaperAccount {
    pub id: i64,
    pub name: String,
    /// 人民币分
    pub initial_cash: i64,
    pub cash: i64,
    pub commission_bps: i32,
    pub stamp_duty_bps: i32,
    pub slippage_bps: i32,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PaperPosition {
    pub id: i64,
    pub secid: String,
    pub code: String,
    pub name: String,
    pub currency: String,
    /// 股数(前端可读浮点,库内以 SHARE_SCALE 整数存储)
    pub shares: f64,
    pub avg_cost_cny: f64,
    pub last_price_native: Option<f64>,
    pub last_fx: Option<f64>,
    pub price_cny: f64,
    pub market_value_cny: i64,
    pub pnl_cny: i64,
    pub pnl_pct: f64,
    pub last_buy_day: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PaperOrder {
    pub id: i64,
    pub strategy_id: Option<i64>,
    pub signal_id: Option<i64>,
    pub secid: String,
    pub name: String,
    pub side: String,
    pub trade_date: String,
    pub shares: f64,
    pub price_native: f64,
    pub fx_rate: f64,
    pub price_cny: f64,
    pub amount_cny: i64,
    pub fee_cny: i64,
    pub reason: String,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PaperSnapshot {
    pub date: String,
    pub equity: i64,
    pub cash: i64,
    pub market_value: i64,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PaperView {
    pub account: PaperAccount,
    pub market_value: i64,
    pub total_equity: i64,
    pub total_pnl: i64,
    pub total_return_pct: f64,
    pub positions: Vec<PaperPosition>,
    pub orders: Vec<PaperOrder>,
    pub snapshots: Vec<PaperSnapshot>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PaperInitInput {
    pub name: Option<String>,
    /// 初始资金(人民币分)
    pub initial_cash: i64,
    pub commission_bps: Option<i32>,
    pub stamp_duty_bps: Option<i32>,
    pub slippage_bps: Option<i32>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ManualOrderInput {
    pub secid: String,
    pub code: String,
    pub name: String,
    pub side: String,
    pub shares: f64,
    /// 可选成交参考原币价(不填则拉取最新价)
    pub price_native: Option<f64>,
    pub reason: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct StepSummary {
    pub executed_orders: usize,
    pub skipped_strategies: usize,
    pub messages: Vec<String>,
}

fn now_iso() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

fn load_account(c: &mut Conn) -> Result<Option<PaperAccount>> {
    let row: Option<(i64, String, i64, i64, i32, i32, i32, String, String)> = c.query_first(
        "SELECT id, name, initial_cash, cash, commission_bps, stamp_duty_bps, slippage_bps, created_at, updated_at
         FROM quant_paper_account ORDER BY id LIMIT 1",
    )?;
    Ok(row.map(|(id, name, initial_cash, cash, commission_bps, stamp_duty_bps, slippage_bps, created_at, updated_at)| {
        PaperAccount { id, name, initial_cash, cash, commission_bps, stamp_duty_bps, slippage_bps, created_at, updated_at }
    }))
}

pub fn init_account(c: &mut Conn, input: &PaperInitInput, today: &str) -> Result<PaperView> {
    if input.initial_cash < 1000_00 || input.initial_cash > 10_000_000_000_00 {
        return Err(Error::Invalid("模拟盘初始资金需在 1,000 元到 100 亿元之间".into()));
    }
    let comm = input.commission_bps.unwrap_or(3);
    let stamp = input.stamp_duty_bps.unwrap_or(5);
    let slip = input.slippage_bps.unwrap_or(5);
    if !(0..=500).contains(&comm) || !(0..=500).contains(&stamp) || !(0..=500).contains(&slip) {
        return Err(Error::Invalid("费率与滑点需在 0 到 500 bps 之间".into()));
    }
    let name = input.name.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("默认模拟盘");
    let now = now_iso();
    if let Some(acc) = load_account(c)? {
        // 已存在时直接返回现有视图
        let _ = acc;
        return get_view_cached(c)?.ok_or_else(|| Error::Db("读取模拟盘失败".into()));
    }
    c.exec_drop(
        "INSERT INTO quant_paper_account (name, initial_cash, cash, commission_bps, stamp_duty_bps, slippage_bps, created_at, updated_at)
         VALUES (?,?,?,?,?,?,?,?)",
        (name, input.initial_cash, input.initial_cash, comm, stamp, slip, &now, &now),
    )?;
    let id = core::last_id(c)?;
    write_snapshot(c, id, today, input.initial_cash, input.initial_cash, 0)?;
    get_view_cached(c)?.ok_or_else(|| Error::Db("读取模拟盘失败".into()))
}

pub fn reset_account(c: &mut Conn, new_initial_cash: Option<i64>, today: &str) -> Result<PaperView> {
    let acc = load_account(c)?.ok_or_else(|| Error::Invalid("尚未创建模拟盘".into()))?;
    let cash = new_initial_cash.unwrap_or(acc.initial_cash);
    if cash < 1000_00 || cash > 10_000_000_000_00 {
        return Err(Error::Invalid("模拟盘初始资金需在 1,000 元到 100 亿元之间".into()));
    }
    let mut tx = c.start_transaction(TxOpts::default())?;
    tx.exec_drop("DELETE FROM quant_paper_position WHERE account_id=?", (acc.id,))?;
    tx.exec_drop("DELETE FROM quant_paper_order WHERE account_id=?", (acc.id,))?;
    tx.exec_drop("DELETE FROM quant_paper_snapshot WHERE account_id=?", (acc.id,))?;
    tx.exec_drop(
        "UPDATE quant_paper_account SET initial_cash=?, cash=?, updated_at=? WHERE id=?",
        (cash, cash, now_iso(), acc.id),
    )?;
    tx.query_drop("UPDATE quant_strategy SET last_paper_day=NULL")?;
    tx.commit()?;
    write_snapshot(c, acc.id, today, cash, cash, 0)?;
    get_view_cached(c)?.ok_or_else(|| Error::Db("读取模拟盘失败".into()))
}

fn write_snapshot(c: &mut Conn, account_id: i64, date: &str, equity: i64, cash: i64, market_value: i64) -> Result<()> {
    c.exec_drop(
        "INSERT INTO quant_paper_snapshot (account_id, date, equity, cash, market_value) VALUES (?,?,?,?,?) AS new
         ON DUPLICATE KEY UPDATE equity=new.equity, cash=new.cash, market_value=new.market_value",
        (account_id, date, equity, cash, market_value),
    )?;
    Ok(())
}

/// 读取当前模拟盘视图(不联网,使用最近缓存价格)
pub fn get_view_cached(c: &mut Conn) -> Result<Option<PaperView>> {
    let Some(account) = load_account(c)? else { return Ok(None) };
    let pos_rows: Vec<(i64, String, String, String, String, i64, f64, Option<f64>, Option<f64>, Option<String>)> = c.exec(
        "SELECT id, secid, code, name, currency, shares, avg_cost_cny, last_price_native, last_fx, last_buy_day
         FROM quant_paper_position WHERE account_id=? AND shares > 0 ORDER BY id",
        (account.id,),
    )?;
    let mut positions = Vec::with_capacity(pos_rows.len());
    let mut market_value = 0_i64;
    for (id, secid, code, name, currency, sh_scaled, avg_cost_cny, lpn, lfx, lbd) in pos_rows {
        let shares = sh_scaled as f64 / SHARE_SCALE as f64;
        let price_cny = match (lpn, lfx) {
            (Some(p), Some(fx)) if p > 0.0 && fx > 0.0 => p * fx,
            _ => avg_cost_cny,
        };
        let mv = (shares * price_cny * 100.0).round() as i64;
        let cost = (shares * avg_cost_cny * 100.0).round() as i64;
        let pnl = mv - cost;
        let pnl_pct = if cost > 0 { backtest::round2((pnl as f64 / cost as f64) * 100.0) } else { 0.0 };
        market_value += mv;
        positions.push(PaperPosition {
            id, secid, code, name, currency, shares, avg_cost_cny: backtest::round4(avg_cost_cny),
            last_price_native: lpn, last_fx: lfx, price_cny: backtest::round4(price_cny),
            market_value_cny: mv, pnl_cny: pnl, pnl_pct, last_buy_day: lbd,
        });
    }
    let total_equity = account.cash + market_value;
    let total_pnl = total_equity - account.initial_cash;
    let total_return_pct = if account.initial_cash > 0 {
        backtest::round2((total_pnl as f64 / account.initial_cash as f64) * 100.0)
    } else {
        0.0
    };

    let orders: Vec<PaperOrder> = c.exec_map(
        "SELECT id, strategy_id, signal_id, secid, name, side, trade_date, shares, price_native, fx_rate, price_cny, amount_cny, fee_cny, reason, created_at
         FROM quant_paper_order WHERE account_id=? ORDER BY id DESC LIMIT 100",
        (account.id,),
        |r: mysql::Row| {
            let sh_scaled: i64 = r.get(7).unwrap_or(0);
            PaperOrder {
                id: r.get(0).unwrap(),
                strategy_id: r.get(1).unwrap_or(None),
                signal_id: r.get(2).unwrap_or(None),
                secid: r.get(3).unwrap(),
                name: r.get(4).unwrap(),
                side: r.get(5).unwrap(),
                trade_date: r.get(6).unwrap(),
                shares: sh_scaled as f64 / SHARE_SCALE as f64,
                price_native: r.get(8).unwrap(),
                fx_rate: r.get(9).unwrap(),
                price_cny: r.get(10).unwrap(),
                amount_cny: r.get(11).unwrap(),
                fee_cny: r.get(12).unwrap(),
                reason: r.get(13).unwrap_or_default(),
                created_at: r.get(14).unwrap(),
            }
        },
    )?;

    let snapshots: Vec<PaperSnapshot> = c.exec_map(
        "SELECT date, equity, cash, market_value FROM quant_paper_snapshot WHERE account_id=? ORDER BY date",
        (account.id,),
        |(date, equity, cash, market_value)| PaperSnapshot { date, equity, cash, market_value },
    )?;

    Ok(Some(PaperView { account, market_value, total_equity, total_pnl, total_return_pct, positions, orders, snapshots }))
}

/// 刷新当前所有模拟盘持仓的最新行情与汇率,并记录当日净值快照
pub fn refresh_paper_valuation_with(
    c: &mut Conn,
    today: &str,
    pricer: &impl Fn(&[String]) -> HashMap<String, std::result::Result<Price, String>>,
) -> Result<Option<PaperView>> {
    let Some(view) = get_view_cached(c)? else { return Ok(None) };
    if !view.positions.is_empty() {
        let secids: Vec<String> = view.positions.iter().map(|p| p.secid.clone()).collect();
        let prices = pricer(&secids);
        let now = now_iso();
        for p in &view.positions {
            if let Some(Ok(pr)) = prices.get(&p.secid) {
                let fx = if pr.price > 0.0 { pr.price_cny / pr.price } else { 1.0 };
                c.exec_drop(
                    "UPDATE quant_paper_position SET last_price_native=?, last_fx=?, updated_at=? WHERE id=?",
                    (pr.price, fx, &now, p.id),
                )?;
            }
        }
    }
    let refreshed = get_view_cached(c)?.unwrap();
    write_snapshot(c, refreshed.account.id, today, refreshed.total_equity, refreshed.account.cash, refreshed.market_value)?;
    get_view_cached(c)
}

pub fn refresh_paper_valuation(c: &mut Conn, today: &str) -> Result<Option<PaperView>> {
    let lp = crate::longport::get_config(c).ok();
    refresh_paper_valuation_with(c, today, &|s| market::fetch_exchange_with_longport(lp.as_ref(), s))
}

/// 核心撮合写入函数(纯本地 DB 事务,由手动下单、策略步进和信号一键同步共用)
#[allow(clippy::too_many_arguments)]
pub fn execute_order_at_price(
    c: &mut Conn,
    today: &str,
    strategy_id: Option<i64>,
    signal_id: Option<i64>,
    secid: &str,
    code: &str,
    name: &str,
    side: &str,
    shares: f64,
    price_native: f64,
    fx_rate: f64,
    reason: &str,
) -> Result<PaperOrder> {
    if secid.starts_with(market::FUND_PREFIX) {
        return Err(Error::Invalid("模拟盘仅支持 A 股 / 场内 ETF 与港美股场内证券".into()));
    }
    if side != "buy" && side != "sell" {
        return Err(Error::Invalid("下单方向仅支持 buy 或 sell".into()));
    }
    if !shares.is_finite() || shares <= 0.0 {
        return Err(Error::Invalid("委托股数必须大于 0".into()));
    }
    if !price_native.is_finite() || price_native <= 0.0 || !fx_rate.is_finite() || fx_rate <= 0.0 {
        return Err(Error::Invalid("价格或汇率无效".into()));
    }
    let lot = backtest::lot_size(secid);
    if backtest::is_a_share(secid) && ((shares.round() - shares).abs() > 1e-6 || (shares.round() as i64) % 100 != 0) {
        return Err(Error::Invalid("A 股模拟下单股数需为 100 股整数倍".into()));
    }
    if !backtest::is_a_share(secid) && (shares < lot - 1e-6) {
        return Err(Error::Invalid("港美股模拟下单至少 1 股".into()));
    }

    let acc = load_account(c)?.ok_or_else(|| Error::Invalid("请先初始化模拟盘账户".into()))?;
    let slip = acc.slippage_bps as f64 / 10_000.0;
    let exec_native = if side == "buy" { price_native * (1.0 + slip) } else { price_native * (1.0 - slip) };
    let exec_cny = exec_native * fx_rate;
    let gross_yuan = shares * exec_cny;
    let fee_yuan = backtest::calc_fee(secid, side, gross_yuan, acc.commission_bps as f64, 0.0, acc.stamp_duty_bps as f64);
    let amount_cny = (gross_yuan * 100.0).round() as i64;
    let fee_cny = (fee_yuan * 100.0).round() as i64;
    let shares_scaled = (shares * SHARE_SCALE as f64).round() as i64;
    let (currency, _) = market::currency_of(secid);
    let now = now_iso();

    let mut tx = c.start_transaction(TxOpts::default())?;
    let existing: Option<(i64, i64, f64, Option<String>)> = tx.exec_first(
        "SELECT id, shares, avg_cost_cny, last_buy_day FROM quant_paper_position WHERE account_id=? AND secid=?",
        (acc.id, secid),
    )?;

    let new_cash = if side == "buy" {
        let need = amount_cny + fee_cny;
        if acc.cash < need {
            return Err(Error::Invalid(format!(
                "模拟可用资金不足(需要 ¥{:.2}，可用 ¥{:.2})",
                need as f64 / 100.0,
                acc.cash as f64 / 100.0
            )));
        }
        if let Some((pid, old_sh, old_avg, _)) = existing {
            let old_f = old_sh as f64 / SHARE_SCALE as f64;
            let total_sh = old_sh + shares_scaled;
            let new_avg = (old_f * old_avg + (amount_cny + fee_cny) as f64 / 100.0) / (total_sh as f64 / SHARE_SCALE as f64);
            tx.exec_drop(
                "UPDATE quant_paper_position SET shares=?, avg_cost_cny=?, last_price_native=?, last_fx=?, last_buy_day=?, updated_at=? WHERE id=?",
                (total_sh, new_avg, price_native, fx_rate, today, &now, pid),
            )?;
        } else {
            let avg = (amount_cny + fee_cny) as f64 / 100.0 / shares;
            tx.exec_drop(
                "INSERT INTO quant_paper_position (account_id, secid, code, name, currency, shares, avg_cost_cny, last_price_native, last_fx, last_buy_day, updated_at)
                 VALUES (?,?,?,?,?,?,?,?,?,?,?)",
                (acc.id, secid, code, name, currency, shares_scaled, avg, price_native, fx_rate, today, &now),
            )?;
        }
        acc.cash - need
    } else {
        let Some((pid, old_sh, _, last_buy_day)) = existing else {
            return Err(Error::Invalid(format!("模拟盘未持有「{name}」")));
        };
        if backtest::is_a_share(secid) && last_buy_day.as_deref() == Some(today) {
            return Err(Error::Invalid("A 股模拟盘遵守 T+1 规则，当日买入份额次一交易日方可卖出".into()));
        }
        if old_sh < shares_scaled {
            return Err(Error::Invalid(format!(
                "模拟可卖份额不足(持有 {:.0} 股，拟卖 {:.0} 股)",
                old_sh as f64 / SHARE_SCALE as f64,
                shares
            )));
        }
        let rem = old_sh - shares_scaled;
        if rem == 0 {
            tx.exec_drop("DELETE FROM quant_paper_position WHERE id=?", (pid,))?;
        } else {
            tx.exec_drop(
                "UPDATE quant_paper_position SET shares=?, last_price_native=?, last_fx=?, updated_at=? WHERE id=?",
                (rem, price_native, fx_rate, &now, pid),
            )?;
        }
        acc.cash + (amount_cny - fee_cny).max(0)
    };

    tx.exec_drop("UPDATE quant_paper_account SET cash=?, updated_at=? WHERE id=?", (new_cash, &now, acc.id))?;
    tx.exec_drop(
        "INSERT INTO quant_paper_order (account_id, strategy_id, signal_id, secid, name, side, trade_date, shares, price_native, fx_rate, price_cny, amount_cny, fee_cny, reason, created_at)
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        mysql::Params::Positional(vec![
            acc.id.into(), strategy_id.into(), signal_id.into(), secid.into(), name.into(), side.into(),
            today.into(), shares_scaled.into(), exec_native.into(), fx_rate.into(), exec_cny.into(),
            amount_cny.into(), fee_cny.into(), reason.into(), now.clone().into(),
        ]),
    )?;
    let order_id = core::last_id(&mut tx)?;
    tx.commit()?;

    // 更新当日净值快照
    if let Some(v) = get_view_cached(c)? {
        write_snapshot(c, v.account.id, today, v.total_equity, v.account.cash, v.market_value)?;
    }

    Ok(PaperOrder {
        id: order_id, strategy_id, signal_id, secid: secid.into(), name: name.into(), side: side.into(),
        trade_date: today.into(), shares, price_native: backtest::round4(exec_native), fx_rate: backtest::round4(fx_rate),
        price_cny: backtest::round4(exec_cny), amount_cny, fee_cny, reason: reason.into(), created_at: now,
    })
}

/// 手动模拟下单(若未填参考价则联网查最新价与汇率)
pub fn place_manual_order(c: &mut Conn, input: &ManualOrderInput, today: &str) -> Result<PaperOrder> {
    let lp = crate::longport::get_config(c).ok();
    let prices = market::fetch_exchange_with_longport(lp.as_ref(), &[input.secid.clone()]);
    let (price_native, fx_rate) = match prices.get(&input.secid) {
        Some(Ok(pr)) if pr.price > 0.0 => {
            let fx = pr.price_cny / pr.price;
            (input.price_native.unwrap_or(pr.price), fx)
        }
        _ => {
            let (curr, _) = market::currency_of(&input.secid);
            if curr == "CNY" {
                let p = input.price_native.ok_or_else(|| Error::Net("暂时无法获取最新报价，请填写参考价或稍后重试".into()))?;
                (p, 1.0)
            } else {
                return Err(Error::Net("港美股模拟下单需要实时汇率，暂时无法获取行情，请稍后重试".into()));
            }
        }
    };
    let reason = input.reason.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("手动模拟下单");
    execute_order_at_price(c, today, None, None, &input.secid, &input.code, &input.name, &input.side, input.shares, price_native, fx_rate, reason)
}

/// 按最新行情步进执行所有开启了 `paper_enabled` 的策略(同一策略同一行情日幂等防重)
pub fn step_paper_trading_with(
    c: &mut Conn,
    today: &str,
    bar_fetcher: &impl Fn(&str, &str, &str) -> Result<Vec<Bar>>,
    pricer: &impl Fn(&[String]) -> HashMap<String, std::result::Result<Price, String>>,
) -> Result<StepSummary> {
    let Some(mut view) = refresh_paper_valuation_with(c, today, pricer)? else {
        return Err(Error::Invalid("请先初始化模拟盘账户".into()));
    };
    let enabled: Vec<_> = list_strategies(c)?.into_iter().filter(|s| s.paper_enabled).collect();
    if enabled.is_empty() {
        return Ok(StepSummary { executed_orders: 0, skipped_strategies: 0, messages: vec!["没有已启用到模拟盘的策略，已更新持仓最新市值".into()] });
    }

    let now_ts = chrono::Utc::now().timestamp();
    let mut executed_orders = 0usize;
    let mut skipped_strategies = 0usize;
    let mut messages = Vec::new();
    let strategy_budget_ratio = 1.0 / enabled.len() as f64;

    for strat in enabled {
        let validated = match strategies::validate(strat.kind, &strat.symbols, &strat.params, &strat.cost) {
            Ok(v) => v,
            Err(e) => {
                skipped_strategies += 1;
                messages.push(format!("「{}」参数无效，已跳过:{e}", strat.name));
                continue;
            }
        };
        let warm_start = bars::warmup_start_date(today, validated.warmup_bars() + 30)?;
        let mut closes_map: HashMap<String, Vec<f64>> = HashMap::new();
        let mut latest_day = String::new();
        let mut fetch_ok = true;
        for sym in &validated.symbols {
            match bars::ensure_bars_with(c, &sym.secid, &warm_start, today, today, now_ts, false, bar_fetcher) {
                Ok(bs) if !bs.is_empty() => {
                    if let Some(last) = bs.last() {
                        if last.date > latest_day {
                            latest_day = last.date.clone();
                        }
                    }
                    closes_map.insert(sym.secid.clone(), bs.into_iter().map(|b| b.close).collect());
                }
                Ok(_) => {
                    fetch_ok = false;
                    messages.push(format!("「{}」缺少「{}」历史日线，已跳过", strat.name, sym.name));
                }
                Err(e) => {
                    fetch_ok = false;
                    messages.push(format!("「{}」拉取「{}」失败:{e}", strat.name, sym.name));
                }
            }
        }
        if !fetch_ok || latest_day.is_empty() {
            skipped_strategies += 1;
            continue;
        }
        // 幂等校验:同一策略同一行情日已步进过则跳过
        if strat.last_paper_day.as_deref() == Some(latest_day.as_str()) {
            skipped_strategies += 1;
            messages.push(format!("「{}」在 {latest_day} 已步进过，跳过重复下单", strat.name));
            continue;
        }

        // 构造该策略当前持仓权重
        let eq = view.total_equity as f64 / 100.0;
        let strat_cap = eq * strategy_budget_ratio;
        let mut cur_w = HashMap::new();
        let mut entry = HashMap::new();
        for pos in &view.positions {
            if validated.symbols.iter().any(|s| s.secid == pos.secid) && strat_cap > 0.0 {
                cur_w.insert(pos.secid.clone(), (pos.market_value_cny as f64 / 100.0 / strat_cap).min(1.0));
                if let Some(fx) = pos.last_fx.filter(|x| *x > 0.0) {
                    entry.insert(pos.secid.clone(), pos.avg_cost_cny / fx);
                }
            }
        }

        let secids: Vec<String> = validated.symbols.iter().map(|s| s.secid.clone()).collect();
        let quote_map = pricer(&secids);

        if let Some(dec) = validated.evaluate(0, &closes_map, &cur_w, &entry) {
            // 先卖后买
            for sym in &validated.symbols {
                let target_cny = strat_cap * dec.target_weights.get(&sym.secid).copied().unwrap_or(0.0);
                let cur_pos = view.positions.iter().find(|p| p.secid == sym.secid);
                let cur_val = cur_pos.map(|p| p.market_value_cny as f64 / 100.0).unwrap_or(0.0);
                let Some(Ok(pr)) = quote_map.get(&sym.secid) else { continue };
                let fx = if pr.price > 0.0 { pr.price_cny / pr.price } else { 1.0 };

                if target_cny < cur_val - pr.price_cny * backtest::lot_size(&sym.secid) {
                    let cur_sh = cur_pos.map(|p| p.shares).unwrap_or(0.0);
                    let lot = backtest::lot_size(&sym.secid);
                    let sell_sh = if target_cny <= 1.0 {
                        cur_sh
                    } else {
                        (((cur_val - target_cny) / pr.price_cny) / lot).floor() * lot
                    };
                    if sell_sh >= lot {
                        match execute_order_at_price(c, today, Some(strat.id), None, &sym.secid, &sym.code, &sym.name, "sell", sell_sh, pr.price, fx, &format!("[{}] {}", strat.name, dec.reason)) {
                            Ok(_) => {
                                executed_orders += 1;
                                view = get_view_cached(c)?.unwrap();
                            }
                            Err(e) => messages.push(format!("「{}」卖出 {} 未成交:{e}", strat.name, sym.name)),
                        }
                    }
                }
            }
            for sym in &validated.symbols {
                let target_cny = strat_cap * dec.target_weights.get(&sym.secid).copied().unwrap_or(0.0);
                let cur_val = view.positions.iter().find(|p| p.secid == sym.secid).map(|p| p.market_value_cny as f64 / 100.0).unwrap_or(0.0);
                let Some(Ok(pr)) = quote_map.get(&sym.secid) else { continue };
                let fx = if pr.price > 0.0 { pr.price_cny / pr.price } else { 1.0 };
                let avail_cash = view.account.cash as f64 / 100.0;
                let need = (target_cny - cur_val).min(avail_cash * 0.995);
                let lot = backtest::lot_size(&sym.secid);
                let buy_sh = ((need / pr.price_cny) / lot).floor() * lot;
                if buy_sh >= lot {
                    match execute_order_at_price(c, today, Some(strat.id), None, &sym.secid, &sym.code, &sym.name, "buy", buy_sh, pr.price, fx, &format!("[{}] {}", strat.name, dec.reason)) {
                        Ok(_) => {
                            executed_orders += 1;
                            view = get_view_cached(c)?.unwrap();
                        }
                        Err(e) => messages.push(format!("「{}」买入 {} 未成交:{e}", strat.name, sym.name)),
                    }
                }
            }
        } else {
            messages.push(format!("「{}」在 {latest_day} 无新调仓信号", strat.name));
        }

        c.exec_drop("UPDATE quant_strategy SET last_paper_day=? WHERE id=?", (&latest_day, strat.id))?;
    }

    Ok(StepSummary { executed_orders, skipped_strategies, messages })
}

pub fn step_paper_trading(c: &mut Conn, today: &str) -> Result<StepSummary> {
    let lp = crate::longport::get_config(c).ok();
    step_paper_trading_with(
        c,
        today,
        &|s, a, b| market::fetch_ohlcv_with_longport(lp.as_ref(), s, a, b),
        &|s| market::fetch_exchange_with_longport(lp.as_ref(), s),
    )
}
