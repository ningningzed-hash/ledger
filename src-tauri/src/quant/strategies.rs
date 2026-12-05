//! 5 类内置参数化经典策略与强类型校验。
//!
//! 防未来函数约束:策略评估函数物理上只接收截至当日 T(含)的历史收盘价切片,
//! 无法读取任何 T+1 及之后的 K 线数据。
use crate::core::{Error, Result};
use crate::market;
use crate::quant::indicators;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SymbolSpec {
    pub secid: String,
    pub code: String,
    pub name: String,
    /// 目标权重(百分数,0..=100),仅 dca_rebalance 多标的时必填
    #[serde(default)]
    pub weight: Option<f64>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExecMode {
    NextOpen,
    Close,
}

impl Default for ExecMode {
    fn default() -> Self {
        Self::NextOpen
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct CostConfig {
    /// 双向佣金(万分之几,如 3.0 表示万分之三 = 0.03%)
    #[serde(default = "default_commission_bps")]
    pub commission_bps: f64,
    /// 单笔最低佣金(元,默认 0,A 股券商常设 5 元或免五)
    #[serde(default)]
    pub min_commission: f64,
    /// A 股卖出印花税(万分之几,默认 5.0 = 0.05%;港美股不收此项)
    #[serde(default = "default_stamp_duty_bps")]
    pub stamp_duty_bps: f64,
    /// 买卖滑点(万分之几,默认 5.0 = 0.05%)
    #[serde(default = "default_slippage_bps")]
    pub slippage_bps: f64,
    /// 成交价模式:默认次日开盘(next_open),可选当日收盘(close)
    #[serde(default)]
    pub exec_mode: ExecMode,
}

fn default_commission_bps() -> f64 { 3.0 }
fn default_stamp_duty_bps() -> f64 { 5.0 }
fn default_slippage_bps() -> f64 { 5.0 }

impl Default for CostConfig {
    fn default() -> Self {
        Self {
            commission_bps: default_commission_bps(),
            min_commission: 0.0,
            stamp_duty_bps: default_stamp_duty_bps(),
            slippage_bps: default_slippage_bps(),
            exec_mode: ExecMode::NextOpen,
        }
    }
}

impl CostConfig {
    pub fn validate(&self) -> Result<()> {
        if !self.commission_bps.is_finite() || self.commission_bps < 0.0 || self.commission_bps > 500.0 {
            return Err(Error::Invalid("佣金费率需在 0 到 500 bps(5%) 之间".into()));
        }
        if !self.min_commission.is_finite() || self.min_commission < 0.0 || self.min_commission > 1000.0 {
            return Err(Error::Invalid("最低佣金需在 0 到 1000 元之间".into()));
        }
        if !self.stamp_duty_bps.is_finite() || self.stamp_duty_bps < 0.0 || self.stamp_duty_bps > 500.0 {
            return Err(Error::Invalid("印花税率需在 0 到 500 bps(5%) 之间".into()));
        }
        if !self.slippage_bps.is_finite() || self.slippage_bps < 0.0 || self.slippage_bps > 500.0 {
            return Err(Error::Invalid("滑点需在 0 到 500 bps(5%) 之间".into()));
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StrategyKind {
    MaCross,
    Grid,
    MeanReversion,
    MomentumRotation,
    DcaRebalance,
}

impl StrategyKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::MaCross => "ma_cross",
            Self::Grid => "grid",
            Self::MeanReversion => "mean_reversion",
            Self::MomentumRotation => "momentum_rotation",
            Self::DcaRebalance => "dca_rebalance",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "ma_cross" => Ok(Self::MaCross),
            "grid" => Ok(Self::Grid),
            "mean_reversion" => Ok(Self::MeanReversion),
            "momentum_rotation" => Ok(Self::MomentumRotation),
            "dca_rebalance" => Ok(Self::DcaRebalance),
            other => Err(Error::Invalid(format!("不支持的策略类型:{other}"))),
        }
    }
}

// ---------- 5 类策略参数 ----------

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct MaCrossParams {
    /// "sma" | "ema"
    #[serde(default = "default_sma")]
    pub ma_type: String,
    pub short_window: usize,
    pub long_window: usize,
    #[serde(default)]
    pub stop_loss_pct: Option<f64>,
    #[serde(default)]
    pub take_profit_pct: Option<f64>,
}
fn default_sma() -> String { "sma".into() }

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct GridParams {
    /// "arithmetic" | "geometric"
    #[serde(default = "default_arith")]
    pub mode: String,
    pub lower_price: f64,
    pub upper_price: f64,
    pub grid_count: usize,
    /// 单格目标仓位占比(百分数,可选;省略时按 100 / grid_count 等分)
    #[serde(default)]
    pub position_per_grid_pct: Option<f64>,
}
fn default_arith() -> String { "arithmetic".into() }

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct MeanReversionParams {
    /// "rsi" | "bollinger"
    #[serde(default = "default_rsi")]
    pub indicator: String,
    pub period: usize,
    #[serde(default = "default_oversold")]
    pub rsi_oversold: f64,
    #[serde(default = "default_overbought")]
    pub rsi_overbought: f64,
    #[serde(default = "default_bb_std")]
    pub bb_std: f64,
}
fn default_rsi() -> String { "rsi".into() }
fn default_oversold() -> f64 { 30.0 }
fn default_overbought() -> f64 { 70.0 }
fn default_bb_std() -> f64 { 2.0 }

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct MomentumParams {
    pub lookback_days: usize,
    pub rebalance_days: usize,
    pub top_k: usize,
    #[serde(default = "default_true")]
    pub require_positive: bool,
}
fn default_true() -> bool { true }

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct DcaRebalanceParams {
    /// 定期定投/再平衡周期(交易日,如 20 ≈ 每月,5 ≈ 每周)
    pub rebalance_days: usize,
    /// 偏离阈值(百分数,如 5.0 表示偏离目标权重超过 5 个百分点触发再平衡;0 表示仅按周期)
    #[serde(default = "default_drift")]
    pub drift_threshold_pct: f64,
    /// 每期额外投入现金(元,默认 0 = 纯再平衡)
    #[serde(default)]
    pub periodic_cash: f64,
}
fn default_drift() -> f64 { 5.0 }

#[derive(Debug, Clone)]
pub enum StrategyParams {
    MaCross(MaCrossParams),
    Grid(GridParams),
    MeanReversion(MeanReversionParams),
    MomentumRotation(MomentumParams),
    DcaRebalance(DcaRebalanceParams),
}

#[derive(Debug, Clone)]
pub struct ValidatedStrategy {
    pub kind: StrategyKind,
    pub symbols: Vec<SymbolSpec>,
    pub params: StrategyParams,
    pub cost: CostConfig,
}

/// 策略在 T 日收盘后产出的调仓意图
#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    /// 各标的目标仓位权重(0.0..=1.0,合计 <= 1.0,其余为现金)
    pub target_weights: HashMap<String, f64>,
    /// 本期额外定投投入现金(元,仅定投策略使用)
    pub inject_cash: f64,
    /// 信号方向:"buy" | "sell" | "rebalance"
    pub side: &'static str,
    /// 主标的 secid(多标的时取目标权重最高或首个变动标的)
    pub primary_secid: String,
    /// 人类可读触发理由
    pub reason: String,
}

/// 校验策略标的、参数与成本配置
pub fn validate(kind: StrategyKind, symbols: &[SymbolSpec], params: &Value, cost: &CostConfig) -> Result<ValidatedStrategy> {
    cost.validate()?;
    if symbols.is_empty() {
        return Err(Error::Invalid("请至少选择一只证券标的".into()));
    }
    let mut seen = std::collections::HashSet::new();
    for s in symbols {
        if s.secid.trim().is_empty() {
            return Err(Error::Invalid("标的 secid 不能为空".into()));
        }
        if s.secid.starts_with(market::FUND_PREFIX) {
            return Err(Error::Invalid("当前仅支持 A 股 / 场内 ETF 与港美股场内证券，不支持场外基金".into()));
        }
        if !seen.insert(s.secid.to_ascii_uppercase()) {
            return Err(Error::Invalid(format!("标的重复:{}", s.name)));
        }
    }

    let parsed = match kind {
        StrategyKind::MaCross => {
            if symbols.len() != 1 {
                return Err(Error::Invalid("双均线策略只能选择 1 只标的".into()));
            }
            let p: MaCrossParams = serde_json::from_value(params.clone())
                .map_err(|e| Error::Invalid(format!("双均线参数格式错误:{e}")))?;
            if p.ma_type != "sma" && p.ma_type != "ema" {
                return Err(Error::Invalid("均线类型仅支持 sma 或 ema".into()));
            }
            if p.short_window < 2 || p.long_window > 500 {
                return Err(Error::Invalid("均线周期需在 2 到 500 日之间".into()));
            }
            if p.short_window >= p.long_window {
                return Err(Error::Invalid("短周期必须小于长周期".into()));
            }
            if let Some(sl) = p.stop_loss_pct {
                if !sl.is_finite() || sl <= 0.0 || sl >= 100.0 {
                    return Err(Error::Invalid("止损比例需在 (0, 100)% 之间".into()));
                }
            }
            if let Some(tp) = p.take_profit_pct {
                if !tp.is_finite() || tp <= 0.0 || tp > 1000.0 {
                    return Err(Error::Invalid("止盈比例需在 (0, 1000]% 之间".into()));
                }
            }
            StrategyParams::MaCross(p)
        }
        StrategyKind::Grid => {
            if symbols.len() != 1 {
                return Err(Error::Invalid("网格交易策略只能选择 1 只标的".into()));
            }
            let p: GridParams = serde_json::from_value(params.clone())
                .map_err(|e| Error::Invalid(format!("网格参数格式错误:{e}")))?;
            if p.mode != "arithmetic" && p.mode != "geometric" {
                return Err(Error::Invalid("网格模式仅支持 arithmetic(等差) 或 geometric(等比)".into()));
            }
            if !p.lower_price.is_finite() || !p.upper_price.is_finite() || p.lower_price <= 0.0 || p.lower_price >= p.upper_price {
                return Err(Error::Invalid("网格下限必须大于 0 且小于上限".into()));
            }
            if !(2..=100).contains(&p.grid_count) {
                return Err(Error::Invalid("网格格数需在 2 到 100 之间".into()));
            }
            if let Some(pct) = p.position_per_grid_pct {
                if !pct.is_finite() || pct <= 0.0 || pct > 100.0 {
                    return Err(Error::Invalid("单格仓位比例需在 (0, 100]% 之间".into()));
                }
            }
            StrategyParams::Grid(p)
        }
        StrategyKind::MeanReversion => {
            if symbols.len() != 1 {
                return Err(Error::Invalid("均值回归策略只能选择 1 只标的".into()));
            }
            let p: MeanReversionParams = serde_json::from_value(params.clone())
                .map_err(|e| Error::Invalid(format!("均值回归参数格式错误:{e}")))?;
            if p.indicator != "rsi" && p.indicator != "bollinger" {
                return Err(Error::Invalid("均值回归指标仅支持 rsi 或 bollinger".into()));
            }
            if !(2..=200).contains(&p.period) {
                return Err(Error::Invalid("指标周期需在 2 到 200 之间".into()));
            }
            if p.indicator == "rsi" {
                if !p.rsi_oversold.is_finite() || !p.rsi_overbought.is_finite()
                    || p.rsi_oversold <= 0.0 || p.rsi_overbought >= 100.0 || p.rsi_oversold >= p.rsi_overbought
                {
                    return Err(Error::Invalid("RSI 阈值需满足 0 < 超卖线 < 超买线 < 100".into()));
                }
            } else if !p.bb_std.is_finite() || p.bb_std < 0.5 || p.bb_std > 5.0 {
                return Err(Error::Invalid("布林带标准差倍数需在 0.5 到 5.0 之间".into()));
            }
            StrategyParams::MeanReversion(p)
        }
        StrategyKind::MomentumRotation => {
            if symbols.len() < 2 {
                return Err(Error::Invalid("多标的动量轮动至少需要选择 2 只标的".into()));
            }
            let p: MomentumParams = serde_json::from_value(params.clone())
                .map_err(|e| Error::Invalid(format!("动量轮动参数格式错误:{e}")))?;
            if !(5..=250).contains(&p.lookback_days) {
                return Err(Error::Invalid("动量回看窗口需在 5 到 250 交易日之间".into()));
            }
            if !(1..=120).contains(&p.rebalance_days) {
                return Err(Error::Invalid("调仓周期需在 1 到 120 交易日之间".into()));
            }
            if p.top_k < 1 || p.top_k >= symbols.len() {
                return Err(Error::Invalid(format!("持仓数 Top K 需在 1 到 {} 之间", symbols.len() - 1)));
            }
            StrategyParams::MomentumRotation(p)
        }
        StrategyKind::DcaRebalance => {
            let p: DcaRebalanceParams = serde_json::from_value(params.clone())
                .map_err(|e| Error::Invalid(format!("定投再平衡参数格式错误:{e}")))?;
            if !(1..=250).contains(&p.rebalance_days) {
                return Err(Error::Invalid("调仓/定投周期需在 1 到 250 交易日之间".into()));
            }
            if !p.drift_threshold_pct.is_finite() || p.drift_threshold_pct < 0.0 || p.drift_threshold_pct > 50.0 {
                return Err(Error::Invalid("偏离阈值需在 0 到 50% 之间".into()));
            }
            if !p.periodic_cash.is_finite() || p.periodic_cash < 0.0 || p.periodic_cash > 1e8 {
                return Err(Error::Invalid("每期定投金额不能为负数".into()));
            }
            if symbols.len() > 1 {
                let mut sum = 0.0;
                for s in symbols {
                    let w = s.weight.ok_or_else(|| Error::Invalid(format!("请为「{}」填写目标权重(%)", s.name)))?;
                    if !w.is_finite() || w <= 0.0 || w > 100.0 {
                        return Err(Error::Invalid(format!("「{}」目标权重需在 (0, 100]% 之间", s.name)));
                    }
                    sum += w;
                }
                if (sum - 100.0).abs() > 0.05 {
                    return Err(Error::Invalid(format!("目标权重合计必须为 100%(当前为 {sum:.2}%)")));
                }
            }
            StrategyParams::DcaRebalance(p)
        }
    };

    Ok(ValidatedStrategy { kind, symbols: symbols.to_vec(), params: parsed, cost: cost.clone() })
}

impl ValidatedStrategy {
    /// 策略产生第一个有效信号所需的历史交易日预热条数
    pub fn warmup_bars(&self) -> usize {
        match &self.params {
            StrategyParams::MaCross(p) => p.long_window + 1,
            StrategyParams::Grid(_) => 1,
            StrategyParams::MeanReversion(p) => p.period + 2,
            StrategyParams::MomentumRotation(p) => p.lookback_days + 1,
            StrategyParams::DcaRebalance(_) => 1,
        }
    }

    /// 给定截至 T 日(含)的各标的收盘价序列、当前持仓权重、持仓买入均价及距回测起点的交易日序号 `step`，
    /// 返回是否需要调仓的决策。不触及任何 T+1 及之后的数据。
    pub fn evaluate(
        &self,
        step: usize,
        closes_up_to_t: &HashMap<String, Vec<f64>>,
        current_weights: &HashMap<String, f64>,
        entry_prices: &HashMap<String, f64>,
    ) -> Option<Decision> {
        match &self.params {
            StrategyParams::MaCross(p) => self.eval_ma_cross(p, closes_up_to_t, current_weights, entry_prices),
            StrategyParams::Grid(p) => self.eval_grid(p, closes_up_to_t, current_weights),
            StrategyParams::MeanReversion(p) => self.eval_mean_reversion(p, closes_up_to_t, current_weights),
            StrategyParams::MomentumRotation(p) => self.eval_momentum(p, step, closes_up_to_t, current_weights),
            StrategyParams::DcaRebalance(p) => self.eval_dca_rebalance(p, step, current_weights),
        }
    }

    fn eval_ma_cross(
        &self,
        p: &MaCrossParams,
        closes_map: &HashMap<String, Vec<f64>>,
        cur_w: &HashMap<String, f64>,
        entry: &HashMap<String, f64>,
    ) -> Option<Decision> {
        let sym = &self.symbols[0];
        let closes = closes_map.get(&sym.secid)?;
        if closes.len() < p.long_window + 1 {
            return None;
        }
        let (short_s, long_s) = if p.ma_type == "ema" {
            (indicators::ema(closes, p.short_window), indicators::ema(closes, p.long_window))
        } else {
            (indicators::sma(closes, p.short_window), indicators::sma(closes, p.long_window))
        };
        let n = closes.len() - 1;
        let (s_now, l_now) = (short_s[n]?, long_s[n]?);
        let (s_prev, l_prev) = (short_s[n - 1]?, long_s[n - 1]?);
        let holding = cur_w.get(&sym.secid).copied().unwrap_or(0.0) > 0.05;
        let price = closes[n];

        // 止损/止盈优先检查
        if holding {
            if let Some(&cost) = entry.get(&sym.secid) {
                if cost > 0.0 {
                    let ret_pct = (price / cost - 1.0) * 100.0;
                    if let Some(sl) = p.stop_loss_pct {
                        if ret_pct <= -sl {
                            return Some(Decision {
                                target_weights: HashMap::new(),
                                inject_cash: 0.0,
                                side: "sell",
                                primary_secid: sym.secid.clone(),
                                reason: format!("触发止损({ret_pct:.2}% ≤ -{sl:.1}%)"),
                            });
                        }
                    }
                    if let Some(tp) = p.take_profit_pct {
                        if ret_pct >= tp {
                            return Some(Decision {
                                target_weights: HashMap::new(),
                                inject_cash: 0.0,
                                side: "sell",
                                primary_secid: sym.secid.clone(),
                                reason: format!("触发止盈(+{ret_pct:.2}% ≥ +{tp:.1}%)"),
                            });
                        }
                    }
                }
            }
        }

        let label = p.ma_type.to_uppercase();
        if !holding && s_prev <= l_prev && s_now > l_now {
            return Some(Decision {
                target_weights: HashMap::from([(sym.secid.clone(), 1.0)]),
                inject_cash: 0.0,
                side: "buy",
                primary_secid: sym.secid.clone(),
                reason: format!("{label}{}({s_now:.3})上穿{label}{}({l_now:.3})金叉买入", p.short_window, p.long_window),
            });
        }
        if holding && s_prev >= l_prev && s_now < l_now {
            return Some(Decision {
                target_weights: HashMap::new(),
                inject_cash: 0.0,
                side: "sell",
                primary_secid: sym.secid.clone(),
                reason: format!("{label}{}({s_now:.3})下穿{label}{}({l_now:.3})死叉卖出", p.short_window, p.long_window),
            });
        }
        None
    }

    fn eval_grid(
        &self,
        p: &GridParams,
        closes_map: &HashMap<String, Vec<f64>>,
        cur_w: &HashMap<String, f64>,
    ) -> Option<Decision> {
        let sym = &self.symbols[0];
        let closes = closes_map.get(&sym.secid)?;
        let price = *closes.last()?;
        let n = p.grid_count;

        // 计算当前价格所在档位:0 表示 >= 上限(空仓),n 表示 <= 下限(满格)
        let level = if price >= p.upper_price {
            0usize
        } else if price <= p.lower_price {
            n
        } else if p.mode == "geometric" {
            let ratio = (p.upper_price / p.lower_price).ln();
            let pos = ((p.upper_price / price).ln() / ratio * n as f64).floor() as usize;
            pos.clamp(0, n)
        } else {
            let step = (p.upper_price - p.lower_price) / n as f64;
            let pos = ((p.upper_price - price) / step).floor() as usize;
            pos.clamp(0, n)
        };

        let per_grid = p.position_per_grid_pct.map(|x| x / 100.0).unwrap_or(1.0 / n as f64);
        let target = (level as f64 * per_grid).clamp(0.0, 1.0);
        let cur = cur_w.get(&sym.secid).copied().unwrap_or(0.0);
        // 只有偏离超过半格才触发调仓,避免价格贴着格线频繁抖动
        if (target - cur).abs() < per_grid * 0.6 {
            return None;
        }
        let side = if target > cur { "buy" } else { "sell" };
        let mut tw = HashMap::new();
        if target > 0.0 {
            tw.insert(sym.secid.clone(), target);
        }
        Some(Decision {
            target_weights: tw,
            inject_cash: 0.0,
            side,
            primary_secid: sym.secid.clone(),
            reason: format!("价格 {price:.3} 落入网格第 {level}/{n} 档，目标仓位 {:.0}%", target * 100.0),
        })
    }

    fn eval_mean_reversion(
        &self,
        p: &MeanReversionParams,
        closes_map: &HashMap<String, Vec<f64>>,
        cur_w: &HashMap<String, f64>,
    ) -> Option<Decision> {
        let sym = &self.symbols[0];
        let closes = closes_map.get(&sym.secid)?;
        let n = closes.len().checked_sub(1)?;
        let holding = cur_w.get(&sym.secid).copied().unwrap_or(0.0) > 0.05;
        let price = closes[n];

        if p.indicator == "rsi" {
            let r = indicators::rsi(closes, p.period)[n]?;
            if !holding && r <= p.rsi_oversold {
                return Some(Decision {
                    target_weights: HashMap::from([(sym.secid.clone(), 1.0)]),
                    inject_cash: 0.0,
                    side: "buy",
                    primary_secid: sym.secid.clone(),
                    reason: format!("RSI({})={r:.1} 低于超卖线 {:.0}，均值回归买入", p.period, p.rsi_oversold),
                });
            }
            if holding && r >= p.rsi_overbought {
                return Some(Decision {
                    target_weights: HashMap::new(),
                    inject_cash: 0.0,
                    side: "sell",
                    primary_secid: sym.secid.clone(),
                    reason: format!("RSI({})={r:.1} 高于超买线 {:.0}，止盈离场", p.period, p.rsi_overbought),
                });
            }
        } else {
            let (lower, mid, upper) = indicators::bollinger_bands(closes, p.period, p.bb_std)[n]?;
            if !holding && price <= lower {
                return Some(Decision {
                    target_weights: HashMap::from([(sym.secid.clone(), 1.0)]),
                    inject_cash: 0.0,
                    side: "buy",
                    primary_secid: sym.secid.clone(),
                    reason: format!("收盘价 {price:.3} 触及布林下轨 {lower:.3}，逢低买入"),
                });
            }
            if holding && price >= mid {
                let tag = if price >= upper { "上轨" } else { "中轨" };
                return Some(Decision {
                    target_weights: HashMap::new(),
                    inject_cash: 0.0,
                    side: "sell",
                    primary_secid: sym.secid.clone(),
                    reason: format!("收盘价 {price:.3} 回归布林{tag}({mid:.3})，平仓兑现"),
                });
            }
        }
        None
    }

    fn eval_momentum(
        &self,
        p: &MomentumParams,
        step: usize,
        closes_map: &HashMap<String, Vec<f64>>,
        cur_w: &HashMap<String, f64>,
    ) -> Option<Decision> {
        if step % p.rebalance_days != 0 {
            return None;
        }
        let mut ranked: Vec<(&SymbolSpec, f64)> = Vec::new();
        for s in &self.symbols {
            let closes = closes_map.get(&s.secid)?;
            if closes.len() <= p.lookback_days {
                return None;
            }
            if let Some(m) = *indicators::momentum_return(closes, p.lookback_days).last()? {
                ranked.push((s, m));
            }
        }
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        let chosen: Vec<(&SymbolSpec, f64)> = ranked
            .into_iter()
            .filter(|(_, m)| !p.require_positive || *m > 0.0)
            .take(p.top_k)
            .collect();

        let mut tw = HashMap::new();
        if !chosen.is_empty() {
            let w = 1.0 / chosen.len() as f64;
            for (s, _) in &chosen {
                tw.insert(s.secid.clone(), w);
            }
        }
        // 目标仓位和当前持仓基本一致时无需调仓
        let changed = self.symbols.iter().any(|s| {
            let a = tw.get(&s.secid).copied().unwrap_or(0.0);
            let b = cur_w.get(&s.secid).copied().unwrap_or(0.0);
            (a - b).abs() > 0.03
        });
        if !changed {
            return None;
        }
        if chosen.is_empty() {
            let primary = self.symbols.iter()
                .find(|s| cur_w.get(&s.secid).copied().unwrap_or(0.0) > 0.03)
                .unwrap_or(&self.symbols[0]);
            return Some(Decision {
                target_weights: HashMap::new(),
                inject_cash: 0.0,
                side: "sell",
                primary_secid: primary.secid.clone(),
                reason: format!("全部标的 {} 日动量为负，切换空仓避险", p.lookback_days),
            });
        }
        let names: Vec<String> = chosen.iter().map(|(s, m)| format!("{}({:+.1}%)", s.name, m * 100.0)).collect();
        Some(Decision {
            target_weights: tw,
            inject_cash: 0.0,
            side: "rebalance",
            primary_secid: chosen[0].0.secid.clone(),
            reason: format!("{} 日动量轮动买入 {}", p.lookback_days, names.join("、")),
        })
    }

    fn eval_dca_rebalance(
        &self,
        p: &DcaRebalanceParams,
        step: usize,
        cur_w: &HashMap<String, f64>,
    ) -> Option<Decision> {
        let mut target = HashMap::new();
        for s in &self.symbols {
            let w = if self.symbols.len() == 1 { 1.0 } else { s.weight.unwrap_or(0.0) / 100.0 };
            target.insert(s.secid.clone(), w);
        }
        let scheduled = step % p.rebalance_days == 0;
        let max_drift = self.symbols.iter().map(|s| {
            let tw = target.get(&s.secid).copied().unwrap_or(0.0);
            let cw = cur_w.get(&s.secid).copied().unwrap_or(0.0);
            (tw - cw).abs() * 100.0
        }).fold(0.0_f64, f64::max);

        let drifted = p.drift_threshold_pct > 0.0 && max_drift >= p.drift_threshold_pct;
        if !scheduled && !drifted {
            return None;
        }
        // 已按目标配置且无额外定投时不产生空转单
        if max_drift < 1.5 && !(scheduled && p.periodic_cash > 0.0) {
            return None;
        }
        let inject = if scheduled && step > 0 { p.periodic_cash } else { 0.0 };
        let side = if step == 0 || inject > 0.0 { "buy" } else { "rebalance" };
        let reason = if step == 0 {
            "初始建仓至目标配置".into()
        } else if inject > 0.0 {
            format!("定期定投 ¥{inject:.0} 并再平衡")
        } else if drifted {
            format!("仓位偏离达 {max_drift:.1}%（≥ {:.1}%），触发再平衡", p.drift_threshold_pct)
        } else {
            format!("按 {} 交易日周期执行再平衡", p.rebalance_days)
        };
        Some(Decision {
            target_weights: target,
            inject_cash: inject,
            side,
            primary_secid: self.symbols[0].secid.clone(),
            reason,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sym(secid: &str, name: &str, weight: Option<f64>) -> SymbolSpec {
        SymbolSpec { secid: secid.into(), code: secid.into(), name: name.into(), weight }
    }

    #[test]
    fn rejects_invalid_params_across_all_strategies() {
        let c = CostConfig::default();
        let s1 = vec![sym("1.510300", "沪深300ETF", None)];
        // 双均线短 >= 长
        assert!(validate(StrategyKind::MaCross, &s1, &json!({"ma_type":"sma","short_window":20,"long_window":10}), &c).is_err());
        // 场外基金被拒
        assert!(validate(StrategyKind::MaCross, &[sym("OF.110020", "基金", None)], &json!({"short_window":5,"long_window":20}), &c).is_err());
        // 网格下限 >= 上限
        assert!(validate(StrategyKind::Grid, &s1, &json!({"lower_price":5.0,"upper_price":4.0,"grid_count":10}), &c).is_err());
        // RSI 超卖 >= 超买
        assert!(validate(StrategyKind::MeanReversion, &s1, &json!({"indicator":"rsi","period":14,"rsi_oversold":75,"rsi_overbought":30}), &c).is_err());
        // 动量标的不足 2 只
        assert!(validate(StrategyKind::MomentumRotation, &s1, &json!({"lookback_days":20,"rebalance_days":20,"top_k":1}), &c).is_err());
        // 再平衡权重之和 != 100%
        let s2 = vec![sym("1.510300", "300", Some(50.0)), sym("105.QQQ", "QQQ", Some(35.0))];
        assert!(validate(StrategyKind::DcaRebalance, &s2, &json!({"rebalance_days":20,"drift_threshold_pct":5.0}), &c).is_err());
    }

    #[test]
    fn momentum_goes_cash_when_all_negative() {
        let s = vec![sym("1.510300", "300", None), sym("105.QQQ", "QQQ", None)];
        let v = validate(
            StrategyKind::MomentumRotation,
            &s,
            &json!({"lookback_days":5,"rebalance_days":5,"top_k":1,"require_positive":true}),
            &CostConfig::default(),
        ).unwrap();
        let mut closes = HashMap::new();
        closes.insert("1.510300".into(), vec![10.0, 9.8, 9.5, 9.2, 9.0, 8.8]);
        closes.insert("105.QQQ".into(), vec![100.0, 99.0, 98.0, 97.0, 96.0, 95.0]);
        let cur = HashMap::from([("1.510300".into(), 1.0)]);
        let d = v.evaluate(5, &closes, &cur, &HashMap::new()).unwrap();
        assert_eq!(d.side, "sell");
        assert!(d.target_weights.is_empty());
    }

    #[test]
    fn grid_levels_trigger_buy_and_sell() {
        let s = vec![sym("1.510300", "300", None)];
        let v = validate(
            StrategyKind::Grid,
            &s,
            &json!({"mode":"arithmetic","lower_price":3.0,"upper_price":5.0,"grid_count":4}),
            &CostConfig::default(),
        ).unwrap();
        // 价格 4.0 -> level = floor((5-4)/0.5) = 2 -> target 50%
        let closes = HashMap::from([("1.510300".into(), vec![4.0])]);
        let d = v.evaluate(0, &closes, &HashMap::new(), &HashMap::new()).unwrap();
        assert_eq!(d.side, "buy");
        assert!((d.target_weights["1.510300"] - 0.5).abs() < 1e-6);
    }
}
