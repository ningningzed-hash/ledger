//! 长桥(LongPort / Longbridge)官方 Rust SDK 行情数据源。
//!
//! - 仅需用户在设置里填写 App Key、App Secret、Access Token(按用户独立保存在 `setting` 表,不进备份)。
//! - 使用 `QuoteTransport::Http` 走 REST 拉取,不占用长桥单账号 WebSocket 长连接额度。
//! - 4 年内且接近今天的日线优先走 `candlesticks(1000)` 避免消耗月度历史标的额度;更深区间自动走 `history_candlesticks_by_date`。
//! - 不支持或查不到的标的(如外汇 `133.*`、场外基金 `OF.*`、北交所或非陆股通冷门 A 股)由调用方无缝回退到免费多源池。
use crate::core::{Error, Result};
use crate::db::Conn;
use crate::market::{Bar, Quote};
use chrono::{Local, NaiveDate, TimeZone};
use longbridge::quote::{AdjustType, Period, QuoteContext, TradeSessions};
use longbridge::{Config, Language, QuoteTransport};
use mysql::prelude::Queryable;
use mysql::TxOpts;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const KEY_ENABLED: &str = "market_longport_enabled";
const KEY_APP_KEY: &str = "market_longport_app_key";
const KEY_APP_SECRET: &str = "market_longport_app_secret";
const KEY_ACCESS_TOKEN: &str = "market_longport_access_token";

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct LongPortConfig {
    pub enabled: bool,
    pub app_key: String,
    pub app_secret: String,
    pub access_token: String,
}

impl LongPortConfig {
    pub fn has_credentials(&self) -> bool {
        !self.app_key.trim().is_empty()
            && !self.app_secret.trim().is_empty()
            && !self.access_token.trim().is_empty()
    }

    pub fn is_active(&self) -> bool {
        self.enabled && self.has_credentials()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ProbeResult {
    pub ok: bool,
    pub message: String,
    pub samples: Vec<String>,
}

fn read_setting(c: &mut impl Queryable, key: &str) -> Result<String> {
    Ok(c.exec_first::<String, _, _>("SELECT value FROM setting WHERE name=?", (key,))?
        .unwrap_or_default())
}

pub fn get_config(c: &mut impl Queryable) -> Result<LongPortConfig> {
    Ok(LongPortConfig {
        enabled: read_setting(c, KEY_ENABLED)?.trim() == "1",
        app_key: read_setting(c, KEY_APP_KEY)?,
        app_secret: read_setting(c, KEY_APP_SECRET)?,
        access_token: read_setting(c, KEY_ACCESS_TOKEN)?,
    })
}

pub fn save_config(c: &mut Conn, cfg: &LongPortConfig) -> Result<LongPortConfig> {
    let app_key = cfg.app_key.trim();
    let app_secret = cfg.app_secret.trim();
    let access_token = cfg.access_token.trim();
    if cfg.enabled && (app_key.is_empty() || app_secret.is_empty() || access_token.is_empty()) {
        return Err(Error::Invalid("启用长桥数据源前，请填写完整的 App Key、App Secret 和 Access Token".into()));
    }
    let mut tx = c.start_transaction(TxOpts::default())?;
    for (k, v) in [
        (KEY_ENABLED, if cfg.enabled { "1" } else { "0" }),
        (KEY_APP_KEY, app_key),
        (KEY_APP_SECRET, app_secret),
        (KEY_ACCESS_TOKEN, access_token),
    ] {
        tx.exec_drop(
            "INSERT INTO setting (name, value) VALUES (?,?) AS new ON DUPLICATE KEY UPDATE value=new.value",
            (k, v),
        )?;
    }
    tx.commit()?;
    get_config(c)
}

/// 将 Ledger 内部 secid 映射为长桥代码:
/// - `1.600519` → `600519.SH`
/// - `0.000001` → `000001.SZ`(跳过北交所 4/8/92 开头)
/// - `116.00700` → `700.HK`(去掉前导 0)
/// - `105.AAPL` / `106.BRK_B` → `AAPL.US` / `BRK.B.US`
pub fn secid_to_symbol(secid: &str) -> Option<String> {
    let (m, code) = secid.split_once('.')?;
    match m {
        "1" => Some(format!("{code}.SH")),
        "0" if !(code.starts_with('4') || code.starts_with('8') || code.starts_with("92")) => Some(format!("{code}.SZ")),
        "116" => {
            let trimmed = code.trim_start_matches('0');
            let hk = if trimmed.is_empty() { "0" } else { trimmed };
            Some(format!("{hk}.HK"))
        }
        "105" | "106" | "107" => Some(format!("{}.US", code.replace('_', "."))),
        _ => None,
    }
}

fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("create longport tokio runtime")
    })
}

fn build_context(cfg: &LongPortConfig) -> Result<QuoteContext> {
    if !cfg.has_credentials() {
        return Err(Error::Invalid("缺少长桥 App Key / App Secret / Access Token".into()));
    }
    let sdk_cfg = Config::from_apikey(
        cfg.app_key.trim(),
        cfg.app_secret.trim(),
        cfg.access_token.trim(),
    )
    .language(Language::ZH_CN)
    .dont_print_quote_packages()
    .quote_transport(QuoteTransport::Http);
    let (ctx, _rx) = QuoteContext::new(Arc::new(sdk_cfg));
    Ok(ctx)
}

fn dec_to_f64(d: longbridge::Decimal) -> Option<f64> {
    let v: f64 = d.to_string().parse().ok()?;
    (v.is_finite() && v > 0.0).then_some(v)
}

fn to_time_date_naive(d: NaiveDate) -> Result<time::Date> {
    let month = time::Month::try_from(d.month() as u8).map_err(|_| Error::Invalid("月份无效".into()))?;
    time::Date::from_calendar_date(d.year(), month, d.day() as u8)
        .map_err(|_| Error::Invalid(format!("日期无效:{d}")))
}

/// 将长区间按每段最多 `max_days` 自然日拆分,绕过长桥 `history_candlesticks_by_date` 单次最多 1,000 根 K 线的上限
pub fn date_chunks(beg: NaiveDate, end: NaiveDate, max_days: i64) -> Vec<(NaiveDate, NaiveDate)> {
    let step = max_days.max(1);
    let mut out = Vec::new();
    let mut cur = beg;
    while cur <= end {
        let next_end = (cur + chrono::Duration::days(step)).min(end);
        out.push((cur, next_end));
        if next_end >= end {
            break;
        }
        cur = next_end + chrono::Duration::days(1);
    }
    out
}

use chrono::Datelike;

fn candle_to_bar(c: &longbridge::quote::Candlestick) -> Option<Bar> {
    let open = dec_to_f64(c.open)?;
    let high = dec_to_f64(c.high)?;
    let low = dec_to_f64(c.low)?;
    let close = dec_to_f64(c.close)?;
    let ts = c.timestamp.unix_timestamp();
    let dt = Local.timestamp_opt(ts, 0).single()?;
    Some(crate::market::sanitize_bar(Bar {
        date: dt.format("%Y-%m-%d").to_string(),
        open,
        high,
        low,
        close,
        volume: (c.volume.max(0)) as f64,
    }))
}

/// 从长桥拉取前复权日线 OHLCV。
/// 优先使用 `candlesticks(1000)`(覆盖近 ~4 年,不消耗月度历史标的额度);区间更早时自动切 `history_candlesticks_by_date` 并按段分页绕过 1,000 根上限。
pub fn fetch_ohlcv(cfg: &LongPortConfig, secid: &str, start_date: &str, end_date: &str) -> Result<Vec<Bar>> {
    let sym = secid_to_symbol(secid).ok_or_else(|| Error::Invalid(format!("长桥不支持该代码:{secid}")))?;
    let ctx = build_context(cfg)?;
    let beg = NaiveDate::parse_from_str(start_date, "%Y-%m-%d")
        .map_err(|_| Error::Invalid(format!("开始日期格式错误:{start_date}")))?;
    let end = NaiveDate::parse_from_str(end_date, "%Y-%m-%d")
        .map_err(|_| Error::Invalid(format!("结束日期格式错误:{end_date}")))?;
    let today = Local::now().date_naive();
    let prefer_recent = (today - beg).num_days() <= 1350 && (today - end).num_days() <= 14;
    // 每段 1,000 个自然日约 ~680 个交易日,稳妥低于长桥单次 1,000 根 K 线硬上限
    let chunks = date_chunks(beg, end, 1000);
    let mut time_chunks = Vec::with_capacity(chunks.len());
    for (a, b) in chunks {
        time_chunks.push((to_time_date_naive(a)?, to_time_date_naive(b)?));
    }

    let raw = runtime().block_on(async {
        let mut list = if prefer_recent {
            tokio::time::timeout(
                Duration::from_secs(15),
                ctx.candlesticks(&sym, Period::Day, 1000, AdjustType::ForwardAdjust, TradeSessions::Intraday),
            )
            .await
            .map_err(|_| Error::Net("长桥请求超时".into()))?
            .map_err(|e| Error::Net(format!("长桥拉取 K 线失败:{e}")))?
        } else {
            vec![]
        };

        let need_history = if list.is_empty() {
            true
        } else {
            let first_bar = list.first().and_then(candle_to_bar);
            first_bar
                .and_then(|b| NaiveDate::parse_from_str(&b.date, "%Y-%m-%d").ok())
                .is_none_or(|first| first > beg + chrono::Duration::days(15))
        };

        if need_history {
            let mut paged = Vec::new();
            for (idx, (s_t, e_t)) in time_chunks.iter().enumerate() {
                if idx > 0 {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
                let part = tokio::time::timeout(
                    Duration::from_secs(15),
                    ctx.history_candlesticks_by_date(
                        &sym,
                        Period::Day,
                        AdjustType::ForwardAdjust,
                        Some(*s_t),
                        Some(*e_t),
                        TradeSessions::Intraday,
                    ),
                )
                .await
                .map_err(|_| Error::Net("长桥历史 K 线请求超时".into()))?
                .map_err(|e| Error::Net(format!("长桥历史 K 线失败:{e}")))?;
                paged.extend(part);
            }
            if !paged.is_empty() {
                list.extend(paged);
            }
        }
        Ok::<_, Error>(list)
    })?;

    let mut bars: Vec<Bar> = raw
        .iter()
        .filter_map(candle_to_bar)
        .filter(|b| b.date.as_str() >= start_date && b.date.as_str() <= end_date)
        .collect();
    bars.sort_by(|a, b| a.date.cmp(&b.date));
    bars.dedup_by(|a, b| a.date == b.date);
    Ok(bars)
}

/// 批量从长桥拉取实时报价,返回 secid -> Quote(仅包含长桥成功返回的标的)
pub fn fetch_quotes(cfg: &LongPortConfig, secids: &[String]) -> Result<HashMap<String, Quote>> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for s in secids {
        if let Some(lp) = secid_to_symbol(s) {
            pairs.push((s.clone(), lp));
        }
    }
    if pairs.is_empty() {
        return Ok(HashMap::new());
    }
    let ctx = build_context(cfg)?;
    let lp_syms: Vec<String> = pairs.iter().map(|(_, lp)| lp.clone()).collect();
    let (quotes, infos) = runtime().block_on(async {
        let q = tokio::time::timeout(Duration::from_secs(12), ctx.quote(&lp_syms))
            .await
            .map_err(|_| Error::Net("长桥报价请求超时".into()))?
            .map_err(|e| Error::Net(format!("长桥报价失败:{e}")))?;
        let info = tokio::time::timeout(Duration::from_secs(8), ctx.static_info(&lp_syms))
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or_default();
        Ok::<_, Error>((q, info))
    })?;

    let name_map: HashMap<String, String> = infos
        .into_iter()
        .map(|i| {
            let n = if !i.name_cn.trim().is_empty() {
                i.name_cn
            } else if !i.name_hk.trim().is_empty() {
                i.name_hk
            } else {
                i.name_en
            };
            (i.symbol.to_ascii_uppercase(), n)
        })
        .collect();
    let back_map: HashMap<String, String> = pairs
        .into_iter()
        .map(|(secid, lp)| (lp.to_ascii_uppercase(), secid))
        .collect();

    let mut out = HashMap::new();
    for q in quotes {
        let key = q.symbol.to_ascii_uppercase();
        let Some(secid) = back_map.get(&key) else { continue };
        let price = dec_to_f64(q.last_done);
        let prev = dec_to_f64(q.prev_close);
        let (change, change_pct) = match (price, prev) {
            (Some(p), Some(pc)) if pc > 0.0 => (Some(p - pc), Some((p - pc) / pc * 100.0)),
            _ => (None, None),
        };
        let time = Local
            .timestamp_opt(q.timestamp.unix_timestamp(), 0)
            .single()
            .filter(|_| q.timestamp.unix_timestamp() > 0)
            .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string());
        let code = secid.split_once('.').map_or(secid.as_str(), |(_, c)| c).to_string();
        let name = name_map.get(&key).cloned().filter(|s| !s.is_empty()).unwrap_or_else(|| code.clone());
        out.insert(
            secid.clone(),
            Quote {
                secid: secid.clone(),
                code,
                name,
                price,
                change,
                change_pct,
                open: dec_to_f64(q.open),
                high: dec_to_f64(q.high),
                low: dec_to_f64(q.low),
                prev_close: prev,
                time,
            },
        );
    }
    Ok(out)
}

/// 测试长桥连接(不要求已保存,用表单填写的三项凭据实测拉取 700.HK / AAPL.US 报价)
pub fn test_connection(cfg: &LongPortConfig) -> ProbeResult {
    if !cfg.has_credentials() {
        return ProbeResult { ok: false, message: "请先填写 App Key、App Secret 和 Access Token".into(), samples: vec![] };
    }
    let test_secids = vec!["116.00700".to_string(), "105.AAPL".to_string()];
    match fetch_quotes(cfg, &test_secids) {
        Ok(map) if !map.is_empty() => {
            let samples: Vec<String> = test_secids
                .iter()
                .filter_map(|s| map.get(s))
                .map(|q| format!("{}({}) {}", q.name, q.code, q.price.map(|p| format!("{p:.2}")).unwrap_or_else(|| "—".into())))
                .collect();
            ProbeResult { ok: true, message: "长桥 OpenAPI 连接成功，日线与报价通道可用。".into(), samples }
        }
        Ok(_) => ProbeResult { ok: false, message: "连接已建立但未返回行情，请检查账户行情权限或 Token 状态。".into(), samples: vec![] },
        Err(e) => ProbeResult { ok: false, message: e.to_string(), samples: vec![] },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_secids_to_longport_symbols() {
        assert_eq!(secid_to_symbol("1.600519").as_deref(), Some("600519.SH"));
        assert_eq!(secid_to_symbol("1.510300").as_deref(), Some("510300.SH"));
        assert_eq!(secid_to_symbol("0.000001").as_deref(), Some("000001.SZ"));
        assert_eq!(secid_to_symbol("0.430047"), None, "北交所走免费兜底");
        assert_eq!(secid_to_symbol("116.00700").as_deref(), Some("700.HK"));
        assert_eq!(secid_to_symbol("116.09988").as_deref(), Some("9988.HK"));
        assert_eq!(secid_to_symbol("105.AAPL").as_deref(), Some("AAPL.US"));
        assert_eq!(secid_to_symbol("106.BRK_B").as_deref(), Some("BRK.B.US"));
        assert_eq!(secid_to_symbol("133.USDCNH"), None, "汇率走现有通道");
        assert_eq!(secid_to_symbol("OF.110020"), None, "场外基金不支持");
    }

    #[test]
    fn splits_long_ranges_into_bounded_chunks() {
        let beg = NaiveDate::from_ymd_opt(2016, 1, 1).unwrap();
        let end = NaiveDate::from_ymd_opt(2024, 12, 31).unwrap();
        let chunks = date_chunks(beg, end, 1000);
        assert_eq!(chunks.len(), 4);
        assert_eq!(chunks.first().unwrap().0, beg);
        assert_eq!(chunks.last().unwrap().1, end);
        for w in chunks.windows(2) {
            assert_eq!(w[0].1 + chrono::Duration::days(1), w[1].0, "分段无缝衔接且不重叠");
        }
        for (a, b) in &chunks {
            assert!((*b - *a).num_days() <= 1000);
        }
    }

    #[test]
    fn db_config_persists_and_secrets_stay_out_of_backup() {
        let db = crate::testdb::TestDb::new();
        let mut c = db.conn();
        let def = get_config(&mut c).unwrap();
        assert!(!def.enabled && !def.has_credentials());
        assert!(save_config(&mut c, &LongPortConfig { enabled: true, ..Default::default() }).is_err());

        let saved = save_config(&mut c, &LongPortConfig {
            enabled: true,
            app_key: "LP-KEY-123".into(),
            app_secret: "LP-SECRET-456".into(),
            access_token: "LP-TOKEN-789".into(),
        }).unwrap();
        assert!(saved.is_active());
        let dump = crate::backup::dump(&mut c).unwrap().to_string();
        assert!(!dump.contains("LP-KEY-123"));
        assert!(!dump.contains("LP-SECRET-456"));
        assert!(!dump.contains("LP-TOKEN-789"));
    }
}
