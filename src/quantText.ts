// 量化模块纯函数:策略元数据、默认参数、格式化与区间计算(不依赖 DOM,便于单测)
import type { QuantCostConfig, QuantStrategyKind, QuantSymbol } from "./api";

export const STRATEGY_META: {
  kind: QuantStrategyKind; label: string; short: string; multiSymbol: boolean; desc: string;
}[] = [
  { kind: "ma_cross", label: "双均线趋势", short: "双均线", multiSymbol: false, desc: "短/长均线金叉买入、死叉卖出，支持止损与止盈" },
  { kind: "grid", label: "网格交易", short: "网格", multiSymbol: false, desc: "设定价格上下限与格数，区间内低买高卖" },
  { kind: "mean_reversion", label: "RSI / 布林带回归", short: "均值回归", multiSymbol: false, desc: "超卖或跌破下轨买入，超买或回归中轨兑现" },
  { kind: "momentum_rotation", label: "多标的动量轮动", short: "动量轮动", multiSymbol: true, desc: "定期切换至近期动量最强的 Top K 标的，支持空仓避险" },
  { kind: "dca_rebalance", label: "定投 / 目标再平衡", short: "定投再平衡", multiSymbol: true, desc: "按周期定投或偏离阈值再平衡至目标权重" },
];

export const strategyLabel = (kind: QuantStrategyKind) =>
  STRATEGY_META.find((m) => m.kind === kind)?.label ?? kind;

export function defaultParams(kind: QuantStrategyKind): Record<string, unknown> {
  switch (kind) {
    case "ma_cross":
      return { ma_type: "sma", short_window: 10, long_window: 30, stop_loss_pct: null, take_profit_pct: null };
    case "grid":
      return { mode: "arithmetic", lower_price: 3.5, upper_price: 5.0, grid_count: 10, position_per_grid_pct: null };
    case "mean_reversion":
      return { indicator: "rsi", period: 14, rsi_oversold: 30, rsi_overbought: 70, bb_std: 2.0 };
    case "momentum_rotation":
      return { lookback_days: 20, rebalance_days: 20, top_k: 1, require_positive: true };
    case "dca_rebalance":
      return { rebalance_days: 20, drift_threshold_pct: 5.0, periodic_cash: 0 };
  }
}

export const DEFAULT_COST: QuantCostConfig = {
  commission_bps: 3,
  min_commission: 0,
  stamp_duty_bps: 5,
  slippage_bps: 5,
  exec_mode: "next_open",
};

export function fmtSignedPct(v: number | null | undefined): string {
  if (v == null || !Number.isFinite(v)) return "—";
  const sign = v > 0 ? "+" : v < 0 ? "−" : "";
  return `${sign}${Math.abs(v).toFixed(2)}%`;
}

export function fmtRatio(v: number | null | undefined): string {
  if (v == null || !Number.isFinite(v)) return "—";
  return v.toFixed(2);
}

export function fmtYuan(v: number | null | undefined): string {
  if (v == null || !Number.isFinite(v)) return "—";
  return `¥${v.toLocaleString("zh-CN", { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
}

export function chgTone(v: number | null | undefined): "up" | "down" | "flat" {
  if (v == null || !Number.isFinite(v) || Math.abs(v) < 1e-9) return "flat";
  return v > 0 ? "up" : "down";
}

export function sideLabel(side: string): string {
  if (side === "buy") return "买入";
  if (side === "sell") return "卖出";
  return "调仓";
}

export function signalStatusLabel(status: string): string {
  if (status === "pending") return "待处理";
  if (status === "executed") return "已同步模拟盘";
  return "已忽略";
}

export function summarizeParams(kind: QuantStrategyKind, params: Record<string, unknown>): string {
  switch (kind) {
    case "ma_cross": {
      const t = String(params.ma_type ?? "sma").toUpperCase();
      return `${t} ${params.short_window ?? 10}/${params.long_window ?? 30}`;
    }
    case "grid":
      return `${params.mode === "geometric" ? "等比" : "等差"} ${params.lower_price ?? "?"}–${params.upper_price ?? "?"} (${params.grid_count ?? "?"}格)`;
    case "mean_reversion":
      return params.indicator === "bollinger"
        ? `布林(${params.period ?? 20}, ${params.bb_std ?? 2}σ)`
        : `RSI(${params.period ?? 14}) ${params.rsi_oversold ?? 30}/${params.rsi_overbought ?? 70}`;
    case "momentum_rotation":
      return `${params.lookback_days ?? 20}日动量 · 每${params.rebalance_days ?? 20}日 Top${params.top_k ?? 1}${params.require_positive ? " · 负动量空仓" : ""}`;
    case "dca_rebalance":
      return `每${params.rebalance_days ?? 20}日${Number(params.periodic_cash ?? 0) > 0 ? ` 定投¥${params.periodic_cash}` : ""} · 偏离${params.drift_threshold_pct ?? 5}%`;
  }
}

export function yearsAgo(todayStr: string, years: number): string {
  const [y, m, d] = todayStr.split("-").map(Number);
  const dt = new Date(y - years, (m || 1) - 1, d || 1);
  return `${dt.getFullYear()}-${String(dt.getMonth() + 1).padStart(2, "0")}-${String(dt.getDate()).padStart(2, "0")}`;
}

/** 分配等权目标权重(保留两位小数,确保合计正好为 100%) */
export function equalizeWeights(symbols: QuantSymbol[]): QuantSymbol[] {
  if (!symbols.length) return [];
  const base = Math.floor((10000 / symbols.length)) / 100;
  let rem = Math.round((100 - base * symbols.length) * 100) / 100;
  return symbols.map((s, i) => ({
    ...s,
    weight: i === 0 ? Math.round((base + rem) * 100) / 100 : base,
  }));
}
