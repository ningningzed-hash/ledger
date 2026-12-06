import { useCallback, useEffect, useMemo, useState } from "react";
import { Holding, PaperView, QuantSavedBacktest, QuantSignal, QuantStrategy, QuantSymbol, WatchItem, useApi } from "./api";
import { QuantBacktestView } from "./quantBacktest";
import { QuantPaperView } from "./quantPaper";
import { QuantSignalsView } from "./quantSignals";
import { SlidingGroup } from "./sliding";

type SubTab = "backtest" | "paper" | "signals";

/** 理财 → 量化:策略回测、隔离模拟盘、信号提醒 */
export function QuantView({ mode }: { mode: "chart" | "table" }) {
  const api = useApi();
  const [sub, setSub] = useState<SubTab>("backtest");
  const [strategies, setStrategies] = useState<QuantStrategy[]>([]);
  const [backtests, setBacktests] = useState<QuantSavedBacktest[]>([]);
  const [paper, setPaper] = useState<PaperView | null>(null);
  const [signals, setSignals] = useState<QuantSignal[]>([]);
  const [watch, setWatch] = useState<WatchItem[]>([]);
  const [holdings, setHoldings] = useState<Holding[]>([]);
  const [error, setError] = useState("");

  const loadAll = useCallback(async (refreshPaperQuotes = false) => {
    try {
      const [s, b, p, sig, w, h] = await Promise.all([
        api.quantListStrategies(),
        api.quantListBacktests(),
        api.quantGetPaper(refreshPaperQuotes),
        api.quantListSignals(null),
        api.listWatchlist(),
        api.listHoldings(),
      ]);
      setStrategies(s);
      setBacktests(b);
      setPaper(p);
      setSignals(sig);
      setWatch(w);
      setHoldings(h);
      setError("");
    } catch (e) { setError(String(e)); }
  }, [api]);

  useEffect(() => { void loadAll(false); }, [loadAll]);

  // 合并自选 ∪ 场内持仓(排除场外基金 OF.)作为快捷标的池
  const quickSymbols = useMemo<QuantSymbol[]>(() => {
    const map = new Map<string, QuantSymbol>();
    for (const w of watch) {
      if (!w.secid.startsWith("OF.")) map.set(w.secid, { secid: w.secid, code: w.code, name: w.name });
    }
    for (const h of holdings) {
      if (h.secid && !h.secid.startsWith("OF.") && !map.has(h.secid)) {
        map.set(h.secid, { secid: h.secid, code: h.code ?? h.secid, name: h.name });
      }
    }
    return [...map.values()];
  }, [watch, holdings]);

  const pendingCount = signals.filter((s) => s.status === "pending").length;

  return (
    <div className="quant-wrap">
      <SlidingGroup active={sub} variant="underline" className="q-subtabs" role="tablist" aria-label="量化功能">
        <button role="tab" aria-selected={sub === "backtest"} className={sub === "backtest" ? "on" : ""} onClick={() => setSub("backtest")}>
          策略回测
        </button>
        <button role="tab" aria-selected={sub === "paper"} className={sub === "paper" ? "on" : ""} onClick={() => setSub("paper")}>
          模拟盘
        </button>
        <button role="tab" aria-selected={sub === "signals"} className={sub === "signals" ? "on" : ""} onClick={() => setSub("signals")}>
          信号提醒{pendingCount > 0 && <span className="q-tab-badge">{pendingCount}</span>}
        </button>
      </SlidingGroup>

      {error && <div className="notice bad" style={{ marginBottom: 12 }}>{error}</div>}

      {sub === "backtest" && (
        <QuantBacktestView mode={mode} strategies={strategies} quickSymbols={quickSymbols} backtests={backtests} onRefresh={() => loadAll(false)} />
      )}
      {sub === "paper" && (
        <QuantPaperView mode={mode} paper={paper} strategies={strategies} quickSymbols={quickSymbols} onRefresh={(r) => loadAll(Boolean(r))} />
      )}
      {sub === "signals" && (
        <QuantSignalsView strategies={strategies} signals={signals} onRefresh={() => loadAll(false)} />
      )}
    </div>
  );
}
