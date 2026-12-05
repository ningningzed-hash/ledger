//! 防未来函数回测撮合引擎与绩效分析。
use crate::core::{Error, Result};
use crate::market::Bar;
use crate::quant::bars::{self, AlignedDay};
use crate::quant::strategies::{Decision, ExecMode, ValidatedStrategy};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct EquityPoint {
    pub date: String,
    pub equity: f64,
    pub benchmark: f64,
    /// 回撤(百分数,<= 0,如 -12.5 表示回撤 12.5%)
    pub drawdown_pct: f64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct TradeRecord {
    pub date: String,
    pub signal_date: String,
    pub secid: String,
    pub name: String,
    pub side: String,
    pub shares: f64,
    pub price: f64,
    pub amount: f64,
    pub fee: f64,
    pub reason: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct BacktestMetrics {
    pub total_return_pct: f64,
    pub cagr_pct: Option<f64>,
    /// 定投/有追加本金时的资金加权年化收益率(XIRR,内部收益率);无追加本金时为 None(与 cagr_pct 一致)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xirr_pct: Option<f64>,
    pub benchmark_return_pct: f64,
    pub excess_return_pct: f64,
    pub max_drawdown_pct: f64,
    pub max_drawdown_days: usize,
    pub annualized_vol_pct: Option<f64>,
    pub sharpe_ratio: Option<f64>,
    pub win_rate_pct: Option<f64>,
    pub profit_loss_ratio: Option<f64>,
    pub trade_count: usize,
    pub total_fee: f64,
    pub final_equity: f64,
    pub total_invested: f64,
    pub exec_mode: ExecMode,
    pub cross_currency_note: Option<String>,
    /// 多标的起点对齐提示(当各标的最早可用日线不一致、自动向共同起始日对齐时填充)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alignment_note: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct BacktestResult {
    pub start_date: String,
    pub end_date: String,
    pub initial_cash: f64,
    pub metrics: BacktestMetrics,
    pub equity_curve: Vec<EquityPoint>,
    pub trades: Vec<TradeRecord>,
}

/// 判断是否是 A 股(沪深北交所,需遵守 100 股整手、T+1 约束)
pub fn is_a_share(secid: &str) -> bool {
    matches!(secid.split_once('.').map(|(m, _)| m), Some("0" | "1"))
}

/// 判断是否是免征卖出印花税的沪深场内基金(ETF / LOF / 公募 REITs)
pub fn is_a_share_fund(secid: &str) -> bool {
    let Some((m, code)) = secid.split_once('.') else { return false };
    match m {
        "1" => code.starts_with("50") || code.starts_with("51") || code.starts_with("52") || code.starts_with("56") || code.starts_with("58"),
        "0" => code.starts_with("15") || code.starts_with("16") || code.starts_with("18"),
        _ => false,
    }
}

pub fn lot_size(secid: &str) -> f64 {
    if is_a_share(secid) { 100.0 } else { 1.0 }
}

pub fn calc_fee(secid: &str, side: &str, gross: f64, commission_bps: f64, min_commission: f64, stamp_duty_bps: f64) -> f64 {
    if gross <= 0.0 {
        return 0.0;
    }
    let comm = (gross * commission_bps / 10_000.0).max(min_commission);
    let stamp = if side == "sell" && is_a_share(secid) && !is_a_share_fund(secid) {
        gross * stamp_duty_bps / 10_000.0
    } else {
        0.0
    };
    comm + stamp
}

/// 在给定已拉取的前复权日线数据上运行回测(纯函数,不碰数据库与网络)
pub fn run(
    strategy: &ValidatedStrategy,
    series: &HashMap<String, Vec<Bar>>,
    start_date: &str,
    end_date: &str,
    initial_cash: f64,
) -> Result<BacktestResult> {
    if !initial_cash.is_finite() || initial_cash < 1000.0 || initial_cash > 1e10 {
        return Err(Error::Invalid("初始本金需在 1,000 到 100 亿元之间".into()));
    }
    // 多标的策略自动对齐到所有标的共同有效起始日,避免早上市标的拉长空仓期导致基准与年化失真
    let mut effective_start = start_date.to_string();
    let mut alignment_note: Option<String> = None;
    if strategy.symbols.len() > 1 {
        let mut latest_first: Option<(&str, &str)> = None; // (date, symbol_name)
        for s in &strategy.symbols {
            let first = series
                .get(&s.secid)
                .and_then(|v| v.iter().filter(|b| b.date.as_str() <= end_date).map(|b| b.date.as_str()).min());
            if let Some(d) = first {
                if latest_first.is_none_or(|(cur, _)| d > cur) {
                    latest_first = Some((d, s.name.as_str()));
                }
            }
        }
        if let Some((common_first, lim_name)) = latest_first {
            if common_first > end_date {
                return Err(Error::Invalid(format!(
                    "多标的在所选区间内没有共同有效交易日（「{lim_name}」最早数据始于 {common_first}），请调整日期区间"
                )));
            }
            if common_first > effective_start.as_str() {
                effective_start = common_first.to_string();
                alignment_note = Some(format!(
                    "多标的共同有效起始日为 {common_first}（受限于「{lim_name}」最早可用日线），已自动对齐回测起点，避免前段空仓失真。"
                ));
            }
        }
    }

    let (timeline, start_idx) = bars::align_series(series, &effective_start, end_date);
    if start_idx >= timeline.len() || timeline.len() - start_idx < 2 {
        return Err(Error::Invalid("所选区间内有效交易日不足(至少需要 2 个交易日)，请扩大日期范围或检查代码".into()));
    }
    // 检查每只标的在起点附近是否已有足够预热数据
    let need = strategy.warmup_bars();
    for s in &strategy.symbols {
        let count = series.get(&s.secid).map(|v| v.iter().filter(|b| b.date.as_str() <= end_date).count()).unwrap_or(0);
        if count < need {
            return Err(Error::Invalid(format!(
                "「{}」有效日线仅 {count} 条，不足策略预热所需的 {need} 条，请扩大历史区间或减小窗口参数",
                s.name
            )));
        }
    }

    let name_of: HashMap<&str, &str> = strategy.symbols.iter().map(|s| (s.secid.as_str(), s.name.as_str())).collect();
    let currencies: std::collections::HashSet<&str> = strategy
        .symbols
        .iter()
        .map(|s| crate::market::currency_of(&s.secid).0)
        .collect();
    let cross_currency_note = if currencies.len() > 1 {
        Some("多标的跨币种组合按各标的自身币种价格等权/目标权重回测，不含历史汇率波动。".into())
    } else {
        None
    };

    // 状态变量
    let mut cash = initial_cash;
    let mut total_invested = initial_cash;
    let mut shares: HashMap<String, f64> = HashMap::new();
    let mut avg_cost: HashMap<String, f64> = HashMap::new();
    // T+1 锁定:当日买入的 A 股份额在当日不能卖出
    let mut bought_today: HashMap<String, (String, f64)> = HashMap::new();
    let mut pending: Option<(String, Decision)> = None; // (signal_date, decision) for NextOpen

    // 跟踪完整平仓盈亏用于统计胜率/盈亏比
    let mut closed_pnls: Vec<f64> = Vec::new();
    let mut trades: Vec<TradeRecord> = Vec::new();
    let mut total_fee = 0.0;

    // 基准:从回测首个有效交易日等权/目标权重买入持有
    let bench_base_prices = baseline_prices(&timeline, start_idx, strategy);

    // 逐步累积截至当日 T 的收盘价历史(绝不提前暴露 T+1)
    let mut closes_so_far: HashMap<String, Vec<f64>> = HashMap::new();
    for day in &timeline[..start_idx] {
        for s in &strategy.symbols {
            if let Some(Some(b)) = day.bars.get(&s.secid) {
                closes_so_far.entry(s.secid.clone()).or_default().push(b.close);
            }
        }
    }

    let mut equity_curve: Vec<EquityPoint> = Vec::with_capacity(timeline.len() - start_idx);
    // 使用时间加权净值(TWR)追踪真实投资回撤与日收益率,避免定投外部转入本金扭曲夏普/波动/回撤/年化
    let mut prev_eq = initial_cash;
    let mut twr_nav = 1.0_f64;
    let mut peak_nav = 1.0_f64;
    let mut twr_daily_rets: Vec<f64> = Vec::with_capacity(timeline.len().saturating_sub(start_idx));
    // 记录外部现金流(date, amount: 投入为负、期末结余为正)用于计算定投真实资金年化 XIRR
    let mut cash_flows: Vec<(String, f64)> = Vec::new();
    if let Some(first_day) = timeline.get(start_idx) {
        cash_flows.push((first_day.date.clone(), -initial_cash));
    }
    let mut max_dd_pct = 0.0_f64;
    let mut cur_dd_days = 0usize;
    let mut max_dd_days = 0usize;

    for (step, day) in timeline[start_idx..].iter().enumerate() {
        let mut day_cf_open = 0.0_f64;
        let mut day_cf_close = 0.0_f64;

        // 1. 如果是 NextOpen 模式且上一交易日收盘后产生了待执行指令,先按今日开盘价撮合
        if strategy.cost.exec_mode == ExecMode::NextOpen {
            if let Some((sig_date, dec)) = pending.take() {
                day_cf_open += dec.inject_cash.max(0.0);
                execute_decision(
                    day,
                    &sig_date,
                    &dec,
                    true,
                    strategy,
                    &name_of,
                    &mut cash,
                    &mut total_invested,
                    &mut shares,
                    &mut avg_cost,
                    &mut bought_today,
                    &mut trades,
                    &mut closed_pnls,
                    &mut total_fee,
                );
            }
        }

        // 2. 更新截至今日收盘的可见历史
        for s in &strategy.symbols {
            if let Some(Some(b)) = day.bars.get(&s.secid) {
                closes_so_far.entry(s.secid.clone()).or_default().push(b.close);
            }
        }

        // 3. 计算收盘前权益与当前权重并评估策略
        let eq_before = portfolio_equity(cash, &shares, &day.mark_close);
        let cur_weights = current_weights(&shares, &day.mark_close, eq_before);
        if let Some(dec) = strategy.evaluate(step, &closes_so_far, &cur_weights, &avg_cost) {
            if strategy.cost.exec_mode == ExecMode::Close {
                day_cf_close += dec.inject_cash.max(0.0);
                execute_decision(
                    day,
                    &day.date,
                    &dec,
                    false,
                    strategy,
                    &name_of,
                    &mut cash,
                    &mut total_invested,
                    &mut shares,
                    &mut avg_cost,
                    &mut bought_today,
                    &mut trades,
                    &mut closed_pnls,
                    &mut total_fee,
                );
            } else {
                pending = Some((day.date.clone(), dec));
            }
        }

        // 4. 记录当日收盘权益、基准与时间加权(TWR)回撤
        let day_cf_total = day_cf_open + day_cf_close;
        if day_cf_total > 0.0 {
            cash_flows.push((day.date.clone(), -day_cf_total));
        }
        let eq = portfolio_equity(cash, &shares, &day.mark_close);
        let denom = prev_eq + day_cf_open;
        let day_ret = if denom > 1e-9 { ((eq - day_cf_close) / denom) - 1.0 } else { 0.0 };
        if step >= 1 {
            twr_daily_rets.push(day_ret);
        }
        twr_nav = (twr_nav * (1.0 + day_ret)).max(0.0);
        prev_eq = eq;

        if twr_nav > peak_nav {
            peak_nav = twr_nav;
            cur_dd_days = 0;
        } else {
            cur_dd_days += 1;
            max_dd_days = max_dd_days.max(cur_dd_days);
        }
        let dd_pct = if peak_nav > 0.0 { ((twr_nav / peak_nav) - 1.0) * 100.0 } else { 0.0 };
        max_dd_pct = max_dd_pct.min(dd_pct);

        let bench = benchmark_equity(initial_cash, &bench_base_prices, &day.mark_close, strategy);
        equity_curve.push(EquityPoint {
            date: day.date.clone(),
            equity: round2(eq),
            benchmark: round2(bench),
            drawdown_pct: round2(dd_pct),
        });
    }

    let first_date = equity_curve.first().map(|p| p.date.clone()).unwrap_or_else(|| effective_start.clone());
    let last_date = equity_curve.last().map(|p| p.date.clone()).unwrap_or_else(|| end_date.to_string());
    let final_equity = equity_curve.last().map(|p| p.equity).unwrap_or(initial_cash);
    let final_bench = equity_curve.last().map(|p| p.benchmark).unwrap_or(initial_cash);

    let total_return_pct = (final_equity / total_invested - 1.0) * 100.0;
    let benchmark_return_pct = (final_bench / initial_cash - 1.0) * 100.0;
    let excess_return_pct = total_return_pct - benchmark_return_pct;

    let n_days = equity_curve.len();
    let cal_years = chrono::NaiveDate::parse_from_str(&last_date, "%Y-%m-%d")
        .ok()
        .zip(chrono::NaiveDate::parse_from_str(&first_date, "%Y-%m-%d").ok())
        .map(|(e, s)| (e - s).num_days() as f64 / 365.0)
        .filter(|&y| y > 0.0);
    let years = cal_years.unwrap_or_else(|| (n_days.saturating_sub(1) as f64) / 252.0);
    // 年化收益采用时间加权净值(TWR)复利年化:一次性投入时与传统 CAGR 完全等价,定投时不受中途转入本金扭曲
    let cagr_pct = if years >= 0.08 && twr_nav > 0.0 {
        Some((twr_nav.powf(1.0 / years) - 1.0) * 100.0)
    } else {
        None
    };
    let has_extra_cash = total_invested > initial_cash + 1e-6;
    let xirr_pct = if has_extra_cash && years >= 0.08 && final_equity > 0.0 {
        cash_flows.push((last_date.clone(), final_equity));
        calc_xirr(&cash_flows)
    } else {
        None
    };

    let (annualized_vol_pct, sharpe_ratio) = daily_risk_stats(&twr_daily_rets);
    let (win_rate_pct, profit_loss_ratio) = trade_win_stats(&closed_pnls);

    Ok(BacktestResult {
        start_date: first_date,
        end_date: last_date,
        initial_cash: round2(initial_cash),
        metrics: BacktestMetrics {
            total_return_pct: round2(total_return_pct),
            cagr_pct: cagr_pct.map(round2),
            xirr_pct: xirr_pct.map(round2),
            benchmark_return_pct: round2(benchmark_return_pct),
            excess_return_pct: round2(excess_return_pct),
            max_drawdown_pct: round2(max_dd_pct),
            max_drawdown_days: max_dd_days,
            annualized_vol_pct: annualized_vol_pct.map(round2),
            sharpe_ratio: sharpe_ratio.map(round2),
            win_rate_pct: win_rate_pct.map(round2),
            profit_loss_ratio: profit_loss_ratio.map(round2),
            trade_count: trades.len(),
            total_fee: round2(total_fee),
            final_equity: round2(final_equity),
            total_invested: round2(total_invested),
            exec_mode: strategy.cost.exec_mode,
            cross_currency_note,
            alignment_note,
        },
        equity_curve,
        trades,
    })
}

#[allow(clippy::too_many_arguments)]
fn execute_decision(
    day: &AlignedDay,
    signal_date: &str,
    dec: &Decision,
    use_open: bool,
    strategy: &ValidatedStrategy,
    name_of: &HashMap<&str, &str>,
    cash: &mut f64,
    total_invested: &mut f64,
    shares: &mut HashMap<String, f64>,
    avg_cost: &mut HashMap<String, f64>,
    bought_today: &mut HashMap<String, (String, f64)>,
    trades: &mut Vec<TradeRecord>,
    closed_pnls: &mut Vec<f64>,
    total_fee: &mut f64,
) {
    if dec.inject_cash > 0.0 {
        *cash += dec.inject_cash;
        *total_invested += dec.inject_cash;
    }

    // 用当日可执行价格估算总权益
    let mut exec_prices: HashMap<String, f64> = HashMap::new();
    for s in &strategy.symbols {
        if let Some(Some(b)) = day.bars.get(&s.secid) {
            exec_prices.insert(s.secid.clone(), if use_open { b.open } else { b.close });
        }
    }
    let mark_for_exec: HashMap<String, f64> = strategy
        .symbols
        .iter()
        .filter_map(|s| {
            let p = exec_prices.get(&s.secid).or_else(|| day.mark_close.get(&s.secid))?;
            Some((s.secid.clone(), *p))
        })
        .collect();
    let equity = portfolio_equity(*cash, shares, &mark_for_exec);
    let slip = strategy.cost.slippage_bps / 10_000.0;

    // 先卖后买,释放可用现金
    let mut syms: Vec<&str> = strategy.symbols.iter().map(|s| s.secid.as_str()).collect();
    syms.sort_unstable();

    for &secid in &syms {
        let Some(&raw_price) = exec_prices.get(secid) else { continue }; // 休市日禁成交
        let target_val = equity * dec.target_weights.get(secid).copied().unwrap_or(0.0);
        let cur_sh = shares.get(secid).copied().unwrap_or(0.0);
        let cur_val = cur_sh * raw_price;
        if target_val >= cur_val - 1e-6 {
            continue;
        }
        let sell_price = raw_price * (1.0 - slip);
        if sell_price <= 0.0 {
            continue;
        }
        // A 股 T+1 锁定当日买入份额
        let locked = if is_a_share(secid) {
            bought_today.get(secid).filter(|(d, _)| d == &day.date).map(|(_, q)| *q).unwrap_or(0.0)
        } else {
            0.0
        };
        let sellable = (cur_sh - locked).max(0.0);
        if sellable <= 0.0 {
            continue;
        }
        let lot = lot_size(secid);
        let want_sell = if target_val <= 1e-6 {
            sellable
        } else {
            (((cur_val - target_val) / sell_price) / lot).floor() * lot
        };
        let qty = want_sell.min(sellable);
        if qty <= 0.0 {
            continue;
        }
        let gross = qty * sell_price;
        let fee = calc_fee(secid, "sell", gross, strategy.cost.commission_bps, strategy.cost.min_commission, strategy.cost.stamp_duty_bps);
        *cash += gross - fee;
        *total_fee += fee;

        let cost_basis = avg_cost.get(secid).copied().unwrap_or(sell_price);
        closed_pnls.push((sell_price - cost_basis) * qty - fee);

        let rem = cur_sh - qty;
        if rem <= 1e-6 {
            shares.remove(secid);
            avg_cost.remove(secid);
        } else {
            shares.insert(secid.to_string(), rem);
        }
        trades.push(TradeRecord {
            date: day.date.clone(),
            signal_date: signal_date.to_string(),
            secid: secid.to_string(),
            name: (*name_of.get(secid).unwrap_or(&secid)).to_string(),
            side: "sell".into(),
            shares: round4(qty),
            price: round4(sell_price),
            amount: round2(gross),
            fee: round2(fee),
            reason: dec.reason.clone(),
        });
    }

    // 执行买入
    let equity_after_sell = portfolio_equity(*cash, shares, &mark_for_exec);
    for &secid in &syms {
        let Some(&raw_price) = exec_prices.get(secid) else { continue };
        let target_val = equity_after_sell * dec.target_weights.get(secid).copied().unwrap_or(0.0);
        let cur_sh = shares.get(secid).copied().unwrap_or(0.0);
        let cur_val = cur_sh * raw_price;
        if target_val <= cur_val + 1e-6 {
            continue;
        }
        let buy_price = raw_price * (1.0 + slip);
        if buy_price <= 0.0 {
            continue;
        }
        let budget = (target_val - cur_val).min(*cash);
        let lot = lot_size(secid);
        // 留出佣金空间
        let fee_rate = strategy.cost.commission_bps / 10_000.0;
        let max_gross = ((budget - strategy.cost.min_commission).max(0.0)) / (1.0 + fee_rate);
        let mut qty = ((max_gross / buy_price) / lot).floor() * lot;
        while qty > 0.0 {
            let gross = qty * buy_price;
            let fee = calc_fee(secid, "buy", gross, strategy.cost.commission_bps, strategy.cost.min_commission, strategy.cost.stamp_duty_bps);
            if gross + fee <= *cash + 1e-6 {
                *cash -= gross + fee;
                *total_fee += fee;
                let prev_cost = avg_cost.get(secid).copied().unwrap_or(0.0);
                let new_sh = cur_sh + qty;
                let new_avg = (cur_sh * prev_cost + gross + fee) / new_sh;
                shares.insert(secid.to_string(), new_sh);
                avg_cost.insert(secid.to_string(), new_avg);
                if is_a_share(secid) {
                    let e = bought_today.entry(secid.to_string()).or_insert_with(|| (day.date.clone(), 0.0));
                    if e.0 == day.date {
                        e.1 += qty;
                    } else {
                        *e = (day.date.clone(), qty);
                    }
                }
                trades.push(TradeRecord {
                    date: day.date.clone(),
                    signal_date: signal_date.to_string(),
                    secid: secid.to_string(),
                    name: (*name_of.get(secid).unwrap_or(&secid)).to_string(),
                    side: "buy".into(),
                    shares: round4(qty),
                    price: round4(buy_price),
                    amount: round2(gross),
                    fee: round2(fee),
                    reason: dec.reason.clone(),
                });
                break;
            }
            qty -= lot;
        }
    }
}

fn portfolio_equity(cash: f64, shares: &HashMap<String, f64>, prices: &HashMap<String, f64>) -> f64 {
    let mv: f64 = shares
        .iter()
        .map(|(s, &q)| q * prices.get(s).copied().unwrap_or(0.0))
        .sum();
    cash + mv
}

fn current_weights(shares: &HashMap<String, f64>, prices: &HashMap<String, f64>, equity: f64) -> HashMap<String, f64> {
    if equity <= 0.0 {
        return HashMap::new();
    }
    shares
        .iter()
        .filter_map(|(s, &q)| {
            let p = prices.get(s).copied()?;
            Some((s.clone(), (q * p) / equity))
        })
        .collect()
}

fn baseline_prices(timeline: &[AlignedDay], start_idx: usize, strategy: &ValidatedStrategy) -> HashMap<String, f64> {
    let mut base = HashMap::new();
    for s in &strategy.symbols {
        for day in &timeline[start_idx..] {
            if let Some(&p) = day.mark_close.get(&s.secid) {
                if p > 0.0 {
                    base.insert(s.secid.clone(), p);
                    break;
                }
            }
        }
    }
    base
}

fn benchmark_equity(
    initial_cash: f64,
    base_prices: &HashMap<String, f64>,
    mark_close: &HashMap<String, f64>,
    strategy: &ValidatedStrategy,
) -> f64 {
    let n = strategy.symbols.len() as f64;
    if n <= 0.0 {
        return initial_cash;
    }
    let has_weights = strategy.symbols.len() > 1 && strategy.symbols.iter().all(|s| s.weight.is_some());
    let mut sum = 0.0;
    for s in &strategy.symbols {
        let w = if has_weights { s.weight.unwrap_or(0.0) / 100.0 } else { 1.0 / n };
        let growth = match (base_prices.get(&s.secid), mark_close.get(&s.secid)) {
            (Some(&b), Some(&c)) if b > 0.0 => c / b,
            _ => 1.0,
        };
        sum += initial_cash * w * growth;
    }
    sum
}

/// 计算资金加权年化内部收益率(XIRR,百分数)。
/// 约定投入为负现金流、期末结余为正现金流,求解 sum(cf_i * (1+r)^((t_end - t_i)/365)) = 0。
pub fn calc_xirr(flows: &[(String, f64)]) -> Option<f64> {
    if flows.len() < 2 {
        return None;
    }
    let parsed: Vec<(chrono::NaiveDate, f64)> = flows
        .iter()
        .filter_map(|(d, cf)| {
            let nd = chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()?;
            cf.is_finite().then_some((nd, *cf))
        })
        .collect();
    if parsed.len() < 2 {
        return None;
    }
    let t_start = parsed.iter().map(|(d, _)| *d).min()?;
    let t_end = parsed.iter().map(|(d, _)| *d).max()?;
    if (t_end - t_start).num_days() < 29 {
        return None;
    }
    let has_neg = parsed.iter().any(|(_, cf)| *cf < 0.0);
    let has_pos = parsed.iter().any(|(_, cf)| *cf > 0.0);
    if !has_neg || !has_pos {
        return None;
    }
    let fv = |r: f64| -> f64 {
        parsed
            .iter()
            .map(|(d, cf)| {
                let yrs = (t_end - *d).num_days() as f64 / 365.0;
                cf * (1.0 + r).powf(yrs)
            })
            .sum()
    };
    let mut lo = -0.9999_f64;
    let mut hi = 100.0_f64;
    if fv(lo) < 0.0 || fv(hi) > 0.0 {
        return None;
    }
    for _ in 0..90 {
        let mid = 0.5 * (lo + hi);
        if fv(mid) > 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let r = 0.5 * (lo + hi);
    r.is_finite().then_some(r * 100.0)
}

fn daily_risk_stats(rets: &[f64]) -> (Option<f64>, Option<f64>) {
    if rets.len() < 2 {
        return (None, None);
    }
    let mean = rets.iter().sum::<f64>() / rets.len() as f64;
    let var = rets.iter().map(|r| (r - mean).powi(2)).sum::<f64>() / (rets.len() - 1) as f64;
    let std = var.max(0.0).sqrt();
    let ann_vol = std * 252.0_f64.sqrt() * 100.0;
    let sharpe = if std > 1e-12 {
        // 以无风险利率 2% 年化折算日利率
        let rf_daily = 0.02 / 252.0;
        Some(((mean - rf_daily) / std) * 252.0_f64.sqrt())
    } else {
        None
    };
    (Some(ann_vol), sharpe)
}

fn trade_win_stats(pnls: &[f64]) -> (Option<f64>, Option<f64>) {
    if pnls.is_empty() {
        return (None, None);
    }
    let wins: Vec<f64> = pnls.iter().copied().filter(|&x| x > 0.0).collect();
    let losses: Vec<f64> = pnls.iter().copied().filter(|&x| x < 0.0).collect();
    let win_rate = Some((wins.len() as f64 / pnls.len() as f64) * 100.0);
    let pl_ratio = if !wins.is_empty() && !losses.is_empty() {
        let avg_w = wins.iter().sum::<f64>() / wins.len() as f64;
        let avg_l = losses.iter().map(|x| x.abs()).sum::<f64>() / losses.len() as f64;
        (avg_l > 1e-9).then_some(avg_w / avg_l)
    } else {
        None
    };
    (win_rate, pl_ratio)
}

pub fn round2(v: f64) -> f64 {
    if v.is_finite() { (v * 100.0).round() / 100.0 } else { 0.0 }
}

pub fn round4(v: f64) -> f64 {
    if v.is_finite() { (v * 10_000.0).round() / 10_000.0 } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quant::strategies::{validate, CostConfig, StrategyKind, SymbolSpec};
    use serde_json::json;

    fn make_bars(prices: &[(f64, f64)]) -> Vec<Bar> {
        let start = chrono::NaiveDate::from_ymd_opt(2025, 1, 2).unwrap();
        prices
            .iter()
            .enumerate()
            .map(|(i, &(open, close))| {
                let d = start + chrono::Duration::days(i as i64);
                Bar { date: d.format("%Y-%m-%d").to_string(), open, high: open.max(close), low: open.min(close), close, volume: 10_000.0 }
            })
            .collect()
    }

    #[test]
    fn next_open_executes_on_t_plus_1_open_and_deducts_costs() {
        // 先下跌后反弹,在索引 5 收盘形成短均线(2)上穿长均线(4)
        let prices = vec![
            (10.0, 10.0), (10.0, 9.5), (9.5, 9.0), (9.0, 8.5),
            (8.5, 8.6), (8.6, 10.0), (10.5, 11.0), (11.0, 11.5),
        ];
        let bars = make_bars(&prices);
        let start = bars[4].date.clone();
        let end = bars.last().unwrap().date.clone();
        let s = vec![SymbolSpec { secid: "1.510300".into(), code: "510300".into(), name: "300ETF".into(), weight: None }];
        let cost = CostConfig { commission_bps: 3.0, min_commission: 0.0, stamp_duty_bps: 5.0, slippage_bps: 10.0, exec_mode: ExecMode::NextOpen };
        let strat = validate(StrategyKind::MaCross, &s, &json!({"ma_type":"sma","short_window":2,"long_window":4}), &cost).unwrap();
        let res = run(&strat, &HashMap::from([("1.510300".into(), bars.clone())]), &start, &end, 100_000.0).unwrap();
        assert!(!res.trades.is_empty());
        let first = &res.trades[0];
        assert_eq!(first.side, "buy");
        assert_eq!(first.signal_date, bars[5].date, "T 日收盘出信号");
        assert_eq!(first.date, bars[6].date, "T+1 日开盘成交");
        // 开盘价 10.5 + 10 bps 滑点 = 10.5105
        assert!((first.price - 10.5105).abs() < 1e-3);
        // A 股 100 股整数倍
        assert_eq!((first.shares as i64) % 100, 0);
        assert!(res.metrics.total_fee > 0.0);
    }

    #[test]
    fn zero_trades_produces_no_nan() {
        let bars = make_bars(&[(10.0, 10.0); 15]);
        let start = bars[5].date.clone();
        let end = bars.last().unwrap().date.clone();
        let s = vec![SymbolSpec { secid: "105.QQQ".into(), code: "QQQ".into(), name: "QQQ".into(), weight: None }];
        let strat = validate(StrategyKind::MaCross, &s, &json!({"short_window":2,"long_window":4}), &CostConfig::default()).unwrap();
        let res = run(&strat, &HashMap::from([("105.QQQ".into(), bars)]), &start, &end, 50_000.0).unwrap();
        assert_eq!(res.metrics.trade_count, 0);
        assert_eq!(res.metrics.total_return_pct, 0.0);
        assert_eq!(res.metrics.max_drawdown_pct, 0.0);
        assert_eq!(res.metrics.win_rate_pct, None);
        assert_eq!(res.metrics.profit_loss_ratio, None);
    }

    #[test]
    fn a_share_t_plus_1_prevents_same_day_sell() {
        // Close 模式下如果同日既买入又尝试卖出(构造极速反转),通过 execute_decision 单元测试 T+1 锁
        let day = AlignedDay {
            date: "2025-02-01".into(),
            bars: HashMap::from([("1.510300".into(), Some(Bar { date: "2025-02-01".into(), open: 4.0, high: 4.0, low: 4.0, close: 4.0, volume: 1000.0 }))]),
            mark_close: HashMap::from([("1.510300".into(), 4.0)]),
        };
        let s = vec![SymbolSpec { secid: "1.510300".into(), code: "510300".into(), name: "300".into(), weight: None }];
        let strat = validate(StrategyKind::Grid, &s, &json!({"lower_price":3.0,"upper_price":5.0,"grid_count":4}), &CostConfig::default()).unwrap();
        let name_of = HashMap::from([("1.510300", "300")]);
        let (mut cash, mut inv, mut fee) = (10_000.0, 10_000.0, 0.0);
        let (mut shares, mut avg, mut bt, mut trades, mut pnls) = (HashMap::new(), HashMap::new(), HashMap::new(), vec![], vec![]);
        let buy = Decision { target_weights: HashMap::from([("1.510300".into(), 1.0)]), inject_cash: 0.0, side: "buy", primary_secid: "1.510300".into(), reason: "buy".into() };
        execute_decision(&day, "2025-02-01", &buy, false, &strat, &name_of, &mut cash, &mut inv, &mut shares, &mut avg, &mut bt, &mut trades, &mut pnls, &mut fee);
        assert_eq!(trades.len(), 1);
        let sell = Decision { target_weights: HashMap::new(), inject_cash: 0.0, side: "sell", primary_secid: "1.510300".into(), reason: "sell".into() };
        execute_decision(&day, "2025-02-01", &sell, false, &strat, &name_of, &mut cash, &mut inv, &mut shares, &mut avg, &mut bt, &mut trades, &mut pnls, &mut fee);
        assert_eq!(trades.len(), 1, "A 股当日买入不能当日卖出");
    }

    #[test]
    fn etf_sell_is_exempt_from_stamp_duty_while_stock_pays_it() {
        let etf_fee = calc_fee("1.510300", "sell", 100_000.0, 2.0, 0.0, 5.0);
        let sz_etf_fee = calc_fee("0.159915", "sell", 100_000.0, 2.0, 0.0, 5.0);
        let stock_fee = calc_fee("1.600519", "sell", 100_000.0, 2.0, 0.0, 5.0);
        assert!((etf_fee - 20.0).abs() < 1e-6, "沪市 ETF 仅收佣金不收印花税");
        assert!((sz_etf_fee - 20.0).abs() < 1e-6, "深市 ETF 仅收佣金不收印花税");
        assert!((stock_fee - 70.0).abs() < 1e-6, "A 股个股卖出收佣金 + 印花税");
    }

    #[test]
    fn dca_cash_injection_does_not_inflate_sharpe_or_vol() {
        // 恒定微跌/震荡序列下每 5 天追加 5000 元定投,不应把转入本金误算为高夏普正收益
        let mut prices = Vec::new();
        for i in 0..40 {
            let p = 10.0 + if i % 2 == 0 { 0.05 } else { -0.05 };
            prices.push((p, p));
        }
        let bars = make_bars(&prices);
        let start = bars[0].date.clone();
        let end = bars.last().unwrap().date.clone();
        let s = vec![SymbolSpec { secid: "105.QQQ".into(), code: "QQQ".into(), name: "QQQ".into(), weight: Some(100.0) }];
        let cost = CostConfig { commission_bps: 0.0, min_commission: 0.0, stamp_duty_bps: 0.0, slippage_bps: 0.0, exec_mode: ExecMode::NextOpen };
        let strat_lump = validate(StrategyKind::DcaRebalance, &s, &json!({"rebalance_days":5,"drift_threshold_pct":5,"periodic_cash":0}), &cost).unwrap();
        let strat_dca = validate(StrategyKind::DcaRebalance, &s, &json!({"rebalance_days":5,"drift_threshold_pct":5,"periodic_cash":5000}), &cost).unwrap();
        let map = HashMap::from([("105.QQQ".into(), bars)]);
        let r_lump = run(&strat_lump, &map, &start, &end, 100_000.0).unwrap();
        let r_dca = run(&strat_dca, &map, &start, &end, 100_000.0).unwrap();
        assert!(r_dca.metrics.total_invested > r_lump.metrics.total_invested);
        let vol_diff = (r_dca.metrics.annualized_vol_pct.unwrap() - r_lump.metrics.annualized_vol_pct.unwrap()).abs();
        let sharpe_diff = (r_dca.metrics.sharpe_ratio.unwrap() - r_lump.metrics.sharpe_ratio.unwrap()).abs();
        assert!(vol_diff < 1.5, "定投波动率应与一次性买入接近, got diff={vol_diff}");
        assert!(sharpe_diff < 0.3, "定投夏普不应因追加本金而虚高, got dca={:?} vs lump={:?}", r_dca.metrics.sharpe_ratio, r_lump.metrics.sharpe_ratio);
    }

    #[test]
    fn multi_symbol_aligns_to_common_start_date() {
        let early = make_bars(&[(10.0, 10.0); 50]);
        let late: Vec<Bar> = early[30..].to_vec();
        let start = early[0].date.clone();
        let end = early.last().unwrap().date.clone();
        let expected_start = late[0].date.clone();
        let syms = vec![
            SymbolSpec { secid: "107.VOO".into(), code: "VOO".into(), name: "VOO".into(), weight: None },
            SymbolSpec { secid: "105.QQQM".into(), code: "QQQM".into(), name: "QQQM".into(), weight: None },
        ];
        let strat = validate(StrategyKind::MomentumRotation, &syms, &json!({"lookback_days":5,"rebalance_days":5,"top_k":1,"require_positive":true}), &CostConfig::default()).unwrap();
        let map = HashMap::from([("107.VOO".into(), early), ("105.QQQM".into(), late)]);
        let res = run(&strat, &map, &start, &end, 100_000.0).unwrap();
        assert_eq!(res.start_date, expected_start, "多标的回测起点应自动对齐至共同有效日");
        assert!(res.metrics.alignment_note.as_deref().is_some_and(|n| n.contains("QQQM")));
    }

    #[test]
    fn xirr_and_twr_cagr_match_exact_annualized_math() {
        // 1) 一次性投入 10,000,1 年后变成 11,000 => XIRR 精确为 +10.00%
        let r1 = calc_xirr(&[("2024-01-01".into(), -10_000.0), ("2025-01-01".into(), 11_000.0)]).unwrap();
        assert!((r1 - 10.0).abs() < 0.05, "got {r1}");

        // 2) 分两次定投:第 0 年投 10,000,第 1 年投 10,000,第 2 年末总值 23,100(= 10000*1.1^2 + 10000*1.1^1)
        //    简单总收益 = +15.5%,错用 (1.155)^(1/2)-1 会算成 7.47%,而真实 XIRR 应精确为 +10.00%
        let r2 = calc_xirr(&[
            ("2023-01-01".into(), -10_000.0),
            ("2024-01-01".into(), -10_000.0),
            ("2025-01-01".into(), 23_100.0),
        ])
        .unwrap();
        assert!((r2 - 10.0).abs() < 0.05, "got {r2}");

        // 3) 稳步上涨序列下的定投回测:TWR 年化应与一次性买入接近,且输出合理的 xirr_pct
        let start = chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap();
        let mut bars = Vec::new();
        for i in 0..180 {
            let d = start + chrono::Duration::days(i * 2);
            let p = 10.0 * (1.10_f64).powf((i * 2) as f64 / 365.0);
            bars.push(Bar { date: d.format("%Y-%m-%d").to_string(), open: p, high: p, low: p, close: p, volume: 10_000.0 });
        }
        let sd = bars[0].date.clone();
        let ed = bars.last().unwrap().date.clone();
        let s = vec![SymbolSpec { secid: "105.QQQ".into(), code: "QQQ".into(), name: "QQQ".into(), weight: Some(100.0) }];
        let cost = CostConfig { commission_bps: 0.0, min_commission: 0.0, stamp_duty_bps: 0.0, slippage_bps: 0.0, exec_mode: ExecMode::NextOpen };
        let strat = validate(StrategyKind::DcaRebalance, &s, &json!({"rebalance_days":20,"drift_threshold_pct":5,"periodic_cash":10000}), &cost).unwrap();
        let res = run(&strat, &HashMap::from([("105.QQQ".into(), bars)]), &sd, &ed, 10_000.0).unwrap();
        let cagr = res.metrics.cagr_pct.unwrap();
        let xirr = res.metrics.xirr_pct.unwrap();
        assert!((cagr - 10.0).abs() < 0.8, "定投 TWR 年化应接近标的真实年化 ~10%, got {cagr}");
        assert!((xirr - 10.0).abs() < 0.8, "匀速上涨下定投 XIRR 也应接近 ~10%, got {xirr}");
    }
}
