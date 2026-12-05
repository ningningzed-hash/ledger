//! 策略信号扫描、行情日去重、系统通知文案与一键同步到模拟盘。
use crate::alerts;
use crate::core::{self, Error, Result};
use crate::db::Conn;
use crate::market::{self, Bar, Price, Quote};
use crate::quant::{backtest, bars, list_strategies, paper, strategies};
use chrono::{Duration, NaiveDate};
use mysql::prelude::Queryable;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

const KEEP_SENT_DAYS: i64 = 7;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SignalRecord {
    pub id: i64,
    pub strategy_id: i64,
    pub strategy_name: String,
    pub secid: String,
    pub name: String,
    pub quote_day: String,
    pub side: String,
    pub ref_price: f64,
    pub suggested_weight: Option<f64>,
    pub reason: String,
    /// pending | executed | ignored
    pub status: String,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SignalScanResult {
    pub checked_strategies: usize,
    pub new_signals: Vec<SignalRecord>,
}

fn now_iso() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

pub fn notice_text(s: &SignalRecord) -> (String, String) {
    let act = match s.side.as_str() {
        "buy" => "买入信号",
        "sell" => "卖出信号",
        _ => "调仓信号",
    };
    let title = format!("量化{act}：{}（{}）", s.name, s.strategy_name);
    let body = format!("参考价 {:.3} · {}（模拟信号，非投资建议）", s.ref_price, s.reason);
    (title, body)
}

/// 纯函数:从 (策略, 候选信号列表, 已发送集合) 中筛出需要写入与通知的新信号
pub fn filter_fresh<'a>(
    candidates: &'a [(i64, String, String, String)],
    sent: &HashSet<(i64, String, String, String)>,
) -> Vec<usize> {
    let mut seen = HashSet::new();
    let mut idx = Vec::new();
    for (i, key) in candidates.iter().enumerate() {
        if !sent.contains(key) && seen.insert(key.clone()) {
            idx.push(i);
        }
    }
    idx
}

pub fn list_signals(c: &mut Conn, status: Option<&str>, limit: usize) -> Result<Vec<SignalRecord>> {
    let lim = limit.clamp(1, 200);
    let rows: Vec<(i64, i64, String, String, String, String, String, f64, Option<f64>, String, String, String)> = match status {
        Some(st) if !st.is_empty() && st != "all" => c.exec(
            "SELECT id, strategy_id, strategy_name, secid, name, quote_day, side, ref_price, suggested_weight, reason, status, created_at
             FROM quant_signal WHERE status=? ORDER BY id DESC LIMIT ?",
            (st, lim),
        )?,
        _ => c.exec(
            "SELECT id, strategy_id, strategy_name, secid, name, quote_day, side, ref_price, suggested_weight, reason, status, created_at
             FROM quant_signal ORDER BY id DESC LIMIT ?",
            (lim,),
        )?,
    };
    Ok(rows
        .into_iter()
        .map(|(id, strategy_id, strategy_name, secid, name, quote_day, side, ref_price, suggested_weight, reason, status, created_at)| {
            SignalRecord { id, strategy_id, strategy_name, secid, name, quote_day, side, ref_price, suggested_weight, reason, status, created_at }
        })
        .collect())
}

pub fn ignore_signal(c: &mut Conn, id: i64) -> Result<()> {
    let affected: u64 = {
        c.exec_drop("UPDATE quant_signal SET status='ignored' WHERE id=? AND status='pending'", (id,))?;
        c.affected_rows()
    };
    if affected == 0 {
        return Err(Error::Invalid("信号不存在或已处理".into()));
    }
    Ok(())
}

/// 将一条待处理信号一键同步执行到模拟盘
pub fn execute_signal_to_paper_with(
    c: &mut Conn,
    signal_id: i64,
    today: &str,
    pricer: &impl Fn(&[String]) -> HashMap<String, std::result::Result<Price, String>>,
) -> Result<paper::PaperOrder> {
    let row: Option<(i64, i64, String, String, String, String, f64, Option<f64>, String, String)> = c.exec_first(
        "SELECT id, strategy_id, strategy_name, secid, name, side, ref_price, suggested_weight, reason, status
         FROM quant_signal WHERE id=?",
        (signal_id,),
    )?;
    let (id, strat_id, strat_name, secid, name, side, ref_price, weight, reason, status) =
        row.ok_or_else(|| Error::Invalid("信号不存在".into()))?;
    if status != "pending" {
        return Err(Error::Invalid("该信号已处理，无法重复执行".into()));
    }
    let view = paper::get_view_cached(c)?.ok_or_else(|| Error::Invalid("请先在「模拟盘」初始化虚拟账户".into()))?;
    let prices = pricer(&[secid.clone()]);
    let (price_native, fx_rate) = match prices.get(&secid) {
        Some(Ok(pr)) if pr.price > 0.0 => (pr.price, pr.price_cny / pr.price),
        _ => {
            let (curr, _) = market::currency_of(&secid);
            if curr == "CNY" {
                (ref_price, 1.0)
            } else {
                return Err(Error::Net("港美股同步模拟盘需要实时汇率，暂时无法获取，请稍后重试".into()));
            }
        }
    };
    let price_cny = price_native * fx_rate;
    let lot = backtest::lot_size(&secid);
    let code = secid.split_once('.').map_or(secid.as_str(), |(_, c)| c).to_string();

    let order_side = if side == "sell" { "sell" } else { "buy" };
    let shares = if order_side == "sell" {
        let pos = view.positions.iter().find(|p| p.secid == secid).ok_or_else(|| Error::Invalid(format!("模拟盘当前未持有「{name}」，无法卖出")))?;
        pos.shares
    } else {
        let target_w = weight.unwrap_or(0.5).clamp(0.1, 1.0);
        let budget = ((view.total_equity as f64 / 100.0) * target_w).min((view.account.cash as f64 / 100.0) * 0.99);
        let q = ((budget / price_cny) / lot).floor() * lot;
        if q < lot {
            return Err(Error::Invalid("模拟盘可用资金不足买入最小交易单位".into()));
        }
        q
    };

    let order = paper::execute_order_at_price(
        c,
        today,
        Some(strat_id),
        Some(id),
        &secid,
        &code,
        &name,
        order_side,
        shares,
        price_native,
        fx_rate,
        &format!("[信号·{strat_name}] {reason}"),
    )?;
    c.exec_drop("UPDATE quant_signal SET status='executed' WHERE id=?", (id,))?;
    Ok(order)
}

pub fn execute_signal_to_paper(c: &mut Conn, signal_id: i64, today: &str) -> Result<paper::PaperOrder> {
    let lp = crate::longport::get_config(c).ok();
    execute_signal_to_paper_with(c, signal_id, today, &|s| market::fetch_exchange_with_longport(lp.as_ref(), s))
}

/// 扫描所有开启了 `signal_enabled` 的策略,写入未去重过的新信号并返回(用于发通知)
pub fn scan_once_with(
    c: &mut Conn,
    today: &str,
    bar_fetcher: &impl Fn(&str, &str, &str) -> Result<Vec<Bar>>,
    quote_fetcher: &impl Fn(&[String]) -> Result<Vec<Quote>>,
) -> Result<SignalScanResult> {
    let enabled: Vec<_> = list_strategies(c)?.into_iter().filter(|s| s.signal_enabled).collect();
    if enabled.is_empty() {
        return Ok(SignalScanResult { checked_strategies: 0, new_signals: vec![] });
    }

    // 清理 7 天前的去重记录
    if let Ok(d) = NaiveDate::parse_from_str(today, "%Y-%m-%d") {
        let cutoff = (d - Duration::days(KEEP_SENT_DAYS)).format("%Y-%m-%d").to_string();
        let _ = c.exec_drop("DELETE FROM quant_signal_sent WHERE quote_day < ?", (cutoff,));
    }
    let sent: HashSet<(i64, String, String, String)> = c
        .query("SELECT strategy_id, secid, quote_day, side FROM quant_signal_sent")?
        .into_iter()
        .collect();

    // 批量查一次最新报价用于确定实时行情日(复用 alerts::quote_day 处理美股跨午夜)
    let mut all_secids: Vec<String> = enabled.iter().flat_map(|s| s.symbols.iter().map(|x| x.secid.clone())).collect();
    all_secids.sort();
    all_secids.dedup();
    let quotes: HashMap<String, Quote> = quote_fetcher(&all_secids)
        .unwrap_or_default()
        .into_iter()
        .map(|q| (q.secid.clone(), q))
        .collect();

    let paper_view = paper::get_view_cached(c)?;
    let now_ts = chrono::Utc::now().timestamp();
    let mut new_signals = Vec::new();

    for strat in &enabled {
        let Ok(validated) = strategies::validate(strat.kind, &strat.symbols, &strat.params, &strat.cost) else { continue };
        let Ok(warm_start) = bars::warmup_start_date(today, validated.warmup_bars() + 20) else { continue };
        let mut closes_map: HashMap<String, Vec<f64>> = HashMap::new();
        let mut last_bar_day = String::new();
        let mut ok = true;
        for sym in &validated.symbols {
            match bars::ensure_bars_with(c, &sym.secid, &warm_start, today, today, now_ts, false, bar_fetcher) {
                Ok(mut bs) if !bs.is_empty() => {
                    // 若最新实时报价已进入新行情日,附到末尾让策略感知最新价
                    if let Some(q) = quotes.get(&sym.secid) {
                        if let (Some(p), Some(t)) = (q.price, q.time.as_deref()) {
                            if let Some(qday) = alerts::quote_day(&sym.secid, t) {
                                if bs.last().is_some_and(|b| b.date < qday) {
                                    bs.push(Bar { date: qday, open: p, high: p, low: p, close: p, volume: 0.0 });
                                } else if let Some(last) = bs.last_mut() {
                                    if last.date == qday {
                                        last.close = p;
                                    }
                                }
                            }
                        }
                    }
                    if let Some(last) = bs.last() {
                        if last.date > last_bar_day {
                            last_bar_day = last.date.clone();
                        }
                    }
                    closes_map.insert(sym.secid.clone(), bs.into_iter().map(|b| b.close).collect());
                }
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok || last_bar_day.is_empty() {
            continue;
        }

        // 用模拟盘当前持仓(若有)作为当前权重参考,否则视为空仓
        let mut cur_w = HashMap::new();
        let mut entry = HashMap::new();
        if let Some(ref pv) = paper_view {
            let eq = (pv.total_equity as f64 / 100.0).max(1.0);
            for pos in &pv.positions {
                if validated.symbols.iter().any(|s| s.secid == pos.secid) {
                    cur_w.insert(pos.secid.clone(), (pos.market_value_cny as f64 / 100.0 / eq).min(1.0));
                    if let Some(fx) = pos.last_fx.filter(|x| *x > 0.0) {
                        entry.insert(pos.secid.clone(), pos.avg_cost_cny / fx);
                    }
                }
            }
        }

        if let Some(dec) = validated.evaluate(0, &closes_map, &cur_w, &entry) {
            let key = (strat.id, dec.primary_secid.clone(), last_bar_day.clone(), dec.side.to_string());
            if !filter_fresh(&[key.clone()], &sent).is_empty() {
                let sym = validated.symbols.iter().find(|s| s.secid == dec.primary_secid).unwrap_or(&validated.symbols[0]);
                let ref_price = closes_map.get(&sym.secid).and_then(|v| v.last().copied()).unwrap_or(0.0);
                let suggested_w = dec.target_weights.get(&sym.secid).copied();
                let created = now_iso();
                c.exec_drop(
                    "INSERT IGNORE INTO quant_signal_sent (strategy_id, secid, quote_day, side) VALUES (?,?,?,?)",
                    (strat.id, &sym.secid, &last_bar_day, dec.side),
                )?;
                c.exec_drop(
                    "INSERT INTO quant_signal (strategy_id, strategy_name, secid, name, quote_day, side, ref_price, suggested_weight, reason, status, created_at)
                     VALUES (?,?,?,?,?,?,?,?,?,'pending',?)",
                    (strat.id, &strat.name, &sym.secid, &sym.name, &last_bar_day, dec.side, ref_price, suggested_w, &dec.reason, &created),
                )?;
                let id = core::last_id(c)?;
                new_signals.push(SignalRecord {
                    id, strategy_id: strat.id, strategy_name: strat.name.clone(), secid: sym.secid.clone(), name: sym.name.clone(),
                    quote_day: last_bar_day, side: dec.side.into(), ref_price, suggested_weight: suggested_w,
                    reason: dec.reason, status: "pending".into(), created_at: created,
                });
            }
        }
    }

    Ok(SignalScanResult { checked_strategies: enabled.len(), new_signals })
}

pub fn scan_once(c: &mut Conn, today: &str) -> Result<SignalScanResult> {
    let lp = crate::longport::get_config(c).ok();
    scan_once_with(
        c,
        today,
        &|s, a, b| market::fetch_ohlcv_with_longport(lp.as_ref(), s, a, b),
        &|s| market::fetch_quotes_with_longport(lp.as_ref(), s),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedup_and_notice_format() {
        let mut sent = HashSet::new();
        sent.insert((1, "1.510300".into(), "2026-12-04".into(), "buy".into()));
        let cands = vec![
            (1, "1.510300".into(), "2026-12-04".into(), "buy".into()),
            (1, "1.510300".into(), "2026-12-05".into(), "buy".into()),
            (1, "1.510300".into(), "2026-12-05".into(), "buy".into()),
        ];
        assert_eq!(filter_fresh(&cands, &sent), vec![1]);

        let sig = SignalRecord {
            id: 1, strategy_id: 1, strategy_name: "沪深300双均线".into(), secid: "1.510300".into(),
            name: "沪深300ETF".into(), quote_day: "2026-12-05".into(), side: "buy".into(),
            ref_price: 4.123, suggested_weight: Some(1.0), reason: "SMA5上穿SMA20".into(),
            status: "pending".into(), created_at: "2026-12-05 15:00:00".into(),
        };
        let (title, body) = notice_text(&sig);
        assert!(title.contains("买入信号"));
        assert!(body.contains("非投资建议"));
    }
}
