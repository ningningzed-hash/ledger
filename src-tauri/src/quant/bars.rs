//! 历史前复权日线缓存(`quant_bar`)与多标的交易日对齐。
use crate::core::{Error, Result};
use crate::db::Conn;
use crate::market::{self, Bar};
use chrono::{Duration, NaiveDate};
use mysql::prelude::Queryable;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Mutex, OnceLock};

/// 记录本进程内已向远端拉取过的区间(secid -> (start, end, ts)),避免刚上市标的因头部无数据而反复重拉
fn attempted_ranges() -> &'static Mutex<HashMap<String, (String, String, i64)>> {
    static MAP: OnceLock<Mutex<HashMap<String, (String, String, i64)>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 前复权重叠日收盘价偏差超过 0.5% 时认为发生了除权除息,自动全量重刷该区间缓存
const ADJ_DRIFT_THRESHOLD: f64 = 0.005;
/// 尾部靠近“今天”的缓存超过 12 小时后增量补拉最新交易日
const TAIL_STALE_SECS: i64 = 12 * 3600;
/// 节假日/周末缓冲(天):缓存最早/最晚交易日距请求起止日在此范围内视为已覆盖
const HOLIDAY_SLACK_DAYS: i64 = 10;

pub fn load_cached(c: &mut Conn, secid: &str, start: &str, end: &str) -> Result<Vec<Bar>> {
    Ok(c.exec_map(
        "SELECT trade_date, open, high, low, close, volume
         FROM quant_bar
         WHERE secid=? AND trade_date BETWEEN ? AND ?
         ORDER BY trade_date",
        (secid, start, end),
        |(date, open, high, low, close, volume)| Bar { date, open, high, low, close, volume },
    )?)
}

fn latest_fetched_at(c: &mut Conn, secid: &str, start: &str, end: &str) -> Result<Option<i64>> {
    let row: Option<Option<i64>> = c.exec_first(
        "SELECT MAX(fetched_at) FROM quant_bar WHERE secid=? AND trade_date BETWEEN ? AND ?",
        (secid, start, end),
    )?;
    Ok(row.flatten())
}

pub fn upsert_bars(c: &mut Conn, secid: &str, bars: &[Bar], now_ts: i64) -> Result<()> {
    if bars.is_empty() {
        return Ok(());
    }
    let clean: Vec<Bar> = bars.iter().cloned().map(market::sanitize_bar).collect();
    let rows: Vec<_> = clean
        .iter()
        .map(|b| (secid, b.date.as_str(), b.open, b.high, b.low, b.close, b.volume, now_ts))
        .collect();
    c.exec_batch(
        "INSERT INTO quant_bar (secid, trade_date, open, high, low, close, volume, fetched_at)
         VALUES (?,?,?,?,?,?,?,?) AS new
         ON DUPLICATE KEY UPDATE
           open=new.open, high=new.high, low=new.low, close=new.close, volume=new.volume, fetched_at=new.fetched_at",
        rows,
    )?;
    Ok(())
}

/// 检查新拉取的 K 线与已有缓存的重叠日期是否发生前复权漂移(> 0.5%)
pub fn has_adj_drift(cached: &[Bar], fetched: &[Bar]) -> bool {
    let map: HashMap<&str, f64> = cached.iter().map(|b| (b.date.as_str(), b.close)).collect();
    for b in fetched {
        if let Some(&old) = map.get(b.date.as_str()) {
            if old > 0.0 && (b.close - old).abs() / old > ADJ_DRIFT_THRESHOLD {
                return true;
            }
        }
    }
    false
}

/// 判断缓存覆盖缺口:(需要补拉的起点, 终点);返回 None 表示缓存已完整命中
pub fn missing_fetch_range(
    cached: &[Bar],
    start: &str,
    end: &str,
    today: &str,
    last_fetched_at: Option<i64>,
    now_ts: i64,
    force_refresh: bool,
) -> Option<(String, String)> {
    if force_refresh || cached.is_empty() {
        return Some((start.to_string(), end.to_string()));
    }
    let req_start = NaiveDate::parse_from_str(start, "%Y-%m-%d").ok()?;
    let req_end = NaiveDate::parse_from_str(end, "%Y-%m-%d").ok()?;
    let today_d = NaiveDate::parse_from_str(today, "%Y-%m-%d").ok()?;
    let first = NaiveDate::parse_from_str(&cached.first()?.date, "%Y-%m-%d").ok()?;
    let last = NaiveDate::parse_from_str(&cached.last()?.date, "%Y-%m-%d").ok()?;

    // 头部缺失较多(考虑节假日宽限)
    let head_missing = first > req_start + Duration::days(HOLIDAY_SLACK_DAYS);
    // 尾部未覆盖到请求结束日:
    // - 缺口超过节假日宽限(> 10 天):说明之前缓存的区间结束得更早,必须立即补拉(不受 12 小时节流限制)
    // - 缺口在 1~10 天且靠近今天:可能是周末/盘中未收盘,按 12 小时节流增量补拉
    let eff_end = req_end.min(today_d);
    let tail_gap = (eff_end - last).num_days();
    let tail_missing = if tail_gap > HOLIDAY_SLACK_DAYS {
        true
    } else if eff_end >= today_d - Duration::days(HOLIDAY_SLACK_DAYS) {
        tail_gap > 0 && last_fetched_at.is_none_or(|ts| now_ts - ts >= TAIL_STALE_SECS)
    } else {
        false
    };

    if head_missing {
        Some((start.to_string(), end.to_string()))
    } else if tail_missing {
        // 向前重叠 5 天用于检测前复权因子变化
        let overlap_start = (last - Duration::days(5)).max(req_start);
        Some((overlap_start.format("%Y-%m-%d").to_string(), end.to_string()))
    } else {
        None
    }
}

/// 载入指定证券在 [start, end] 的前复权日线,自动复用本地缓存并增量补拉
pub fn ensure_bars_with(
    c: &mut Conn,
    secid: &str,
    start: &str,
    end: &str,
    today: &str,
    now_ts: i64,
    force_refresh: bool,
    fetcher: &impl Fn(&str, &str, &str) -> Result<Vec<Bar>>,
) -> Result<Vec<Bar>> {
    if secid.starts_with(market::FUND_PREFIX) {
        return Err(Error::Invalid("当前仅支持 A 股 / 场内 ETF 与港美股场内证券，不支持场外基金".into()));
    }
    let cached = load_cached(c, secid, start, end)?;
    if !force_refresh && !cached.is_empty() {
        let covered = attempted_ranges()
            .lock()
            .unwrap()
            .get(secid)
            .is_some_and(|(s, e, ts)| s.as_str() <= start && e.as_str() >= end && now_ts - *ts < TAIL_STALE_SECS);
        if covered {
            return Ok(cached);
        }
    }
    let last_ts = latest_fetched_at(c, secid, start, end)?;
    if let Some((f_start, f_end)) = missing_fetch_range(&cached, start, end, today, last_ts, now_ts, force_refresh) {
        let fetched = fetcher(secid, &f_start, &f_end)?;
        if !force_refresh && f_start.as_str() > start && has_adj_drift(&cached, &fetched) {
            // 重叠日收盘价发生前复权漂移,全量重刷区间保持复权一致
            let full = fetcher(secid, start, end)?;
            upsert_bars(c, secid, &full, now_ts)?;
        } else {
            upsert_bars(c, secid, &fetched, now_ts)?;
        }
        let mut map = attempted_ranges().lock().unwrap();
        let merged = match map.get(secid) {
            Some((old_s, old_e, old_ts))
                if now_ts - *old_ts < TAIL_STALE_SECS && old_s.as_str() <= end && start <= old_e.as_str() =>
            {
                (old_s.as_str().min(start).to_string(), old_e.as_str().max(end).to_string(), now_ts)
            }
            _ => (start.to_string(), end.to_string(), now_ts),
        };
        map.insert(secid.to_string(), merged);
        return load_cached(c, secid, start, end);
    }
    Ok(cached)
}

pub fn ensure_bars(c: &mut Conn, secid: &str, start: &str, end: &str, today: &str, force_refresh: bool) -> Result<Vec<Bar>> {
    let now_ts = chrono::Utc::now().timestamp();
    ensure_bars_with(c, secid, start, end, today, now_ts, force_refresh, &market::fetch_ohlcv)
}

/// 为满足策略预热期,把实际拉取起点向前扩展足够的自然日
pub fn warmup_start_date(start: &str, warmup_bars: usize) -> Result<String> {
    let d = NaiveDate::parse_from_str(start, "%Y-%m-%d")
        .map_err(|_| Error::Invalid(format!("开始日期格式不正确:{start}")))?;
    // 每个交易日约对应 1.6 个自然日,额外加 30 天应对长假
    let days = ((warmup_bars as f64) * 1.6).ceil() as i64 + 30;
    Ok((d - Duration::days(days)).format("%Y-%m-%d").to_string())
}

/// 对齐后的多标的日历:某日某标的若休市,`bar` 为 None,但 `mark_close` 保留最近有效收盘价用于估算净值
#[derive(Debug, Clone)]
pub struct AlignedDay {
    pub date: String,
    pub bars: HashMap<String, Option<Bar>>,
    pub mark_close: HashMap<String, f64>,
}

/// 按交易日并集对齐多只证券(含回测起点前的预热日)。返回完整对齐时间轴与回测起点下标。
pub fn align_series(series: &HashMap<String, Vec<Bar>>, backtest_start: &str, backtest_end: &str) -> (Vec<AlignedDay>, usize) {
    let mut dates = BTreeSet::new();
    let mut by_sym: HashMap<&str, HashMap<&str, &Bar>> = HashMap::new();
    for (secid, bars) in series {
        let mut m = HashMap::new();
        for b in bars {
            if b.date.as_str() <= backtest_end {
                dates.insert(b.date.clone());
                m.insert(b.date.as_str(), b);
            }
        }
        by_sym.insert(secid.as_str(), m);
    }
    let mut last_close: HashMap<String, f64> = HashMap::new();
    let mut timeline = Vec::with_capacity(dates.len());
    for d in dates {
        let mut bars = HashMap::new();
        for (secid, m) in &by_sym {
            let b = m.get(d.as_str()).copied().cloned();
            if let Some(ref bar) = b {
                last_close.insert((*secid).to_string(), bar.close);
            }
            bars.insert((*secid).to_string(), b);
        }
        timeline.push(AlignedDay { date: d, bars, mark_close: last_close.clone() });
    }
    let start_idx = timeline.iter().position(|d| d.date.as_str() >= backtest_start).unwrap_or(timeline.len());
    (timeline, start_idx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(date: &str, close: f64) -> Bar {
        Bar { date: date.into(), open: close, high: close, low: close, close, volume: 1000.0 }
    }

    #[test]
    fn drift_detection_and_missing_range() {
        let cached = vec![bar("2025-01-02", 10.0), bar("2025-01-10", 10.5), bar("2025-06-28", 11.0)];
        // 区间内命中缓存
        assert_eq!(
            missing_fetch_range(&cached, "2025-01-01", "2025-06-30", "2025-12-01", Some(1000), 2000, false),
            None
        );
        // 强制刷新
        assert_eq!(
            missing_fetch_range(&cached, "2025-01-01", "2025-06-30", "2025-12-01", Some(1000), 2000, true),
            Some(("2025-01-01".into(), "2025-06-30".into()))
        );
        // 尾部缺失时向前重叠 5 天增量补拉
        let r = missing_fetch_range(&cached, "2025-01-01", "2025-08-01", "2025-12-01", Some(1000), 2000, false);
        assert_eq!(r, Some(("2025-06-23".into(), "2025-08-01".into())));

        // 刚拉过历史区间(fetched_at 仅距今 2 分钟),再把结束日期往后扩到今天(缺口 2 年),必须触发尾部补拉
        let old_cached = vec![bar("2024-11-01", 10.0), bar("2024-12-05", 10.5)];
        let r_ext = missing_fetch_range(&old_cached, "2024-11-01", "2026-12-05", "2026-12-05", Some(1880), 2000, false);
        assert_eq!(r_ext, Some(("2024-11-30".into(), "2026-12-05".into())));

        // 复权漂移检测
        assert!(!has_adj_drift(&cached, &[bar("2025-06-28", 11.01)]));
        assert!(has_adj_drift(&cached, &[bar("2025-06-28", 10.50)]));
    }

    #[test]
    fn align_handles_cross_market_holidays() {
        let mut s = HashMap::new();
        s.insert("1.510300".into(), vec![bar("2025-01-02", 4.0), bar("2025-01-03", 4.1)]);
        s.insert("105.QQQ".into(), vec![bar("2025-01-02", 500.0), bar("2025-01-04", 510.0)]);
        let (days, idx) = align_series(&s, "2025-01-03", "2025-01-04");
        assert_eq!(days.len(), 3);
        assert_eq!(idx, 1);
        // 2025-01-03 美股休市:bar 为 None,但 mark_close 沿用 500.0
        assert!(days[1].bars["105.QQQ"].is_none());
        assert_eq!(days[1].mark_close["105.QQQ"], 500.0);
        // 2025-01-04 A 股休市:bar 为 None,mark_close 沿用 4.1
        assert!(days[2].bars["1.510300"].is_none());
        assert_eq!(days[2].mark_close["1.510300"], 4.1);
    }
}
