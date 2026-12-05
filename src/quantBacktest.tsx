import { useState } from "react";
import {
  QuantBacktestResult, QuantCostConfig, QuantEquityPoint, QuantSavedBacktest, QuantStrategy,
  QuantStrategyKind, QuantSymbol, useApi, today,
} from "./api";
import { compactYuan, lineScale, linear, nearestIndex, spreadX } from "./charts";
import {
  DEFAULT_COST, STRATEGY_META, chgTone, defaultParams, equalizeWeights, fmtRatio,
  fmtSignedPct, fmtYuan, sideLabel, strategyLabel, summarizeParams, yearsAgo,
} from "./quantText";
import { ChartHead, Legend, TIP_H, Tip, useWidth } from "./viz";
import { SlidingGroup } from "./sliding";

const errText = (e: unknown) => (typeof e === "string" ? e : String(e));

export function QuantBacktestView({
  mode, strategies, quickSymbols, backtests, onRefresh,
}: {
  mode: "chart" | "table";
  strategies: QuantStrategy[];
  quickSymbols: QuantSymbol[];
  backtests: QuantSavedBacktest[];
  onRefresh: () => Promise<void>;
}) {
  const api = useApi();
  const [editingId, setEditingId] = useState<number | null>(null);
  const [name, setName] = useState("沪深300 双均线");
  const [kind, setKind] = useState<QuantStrategyKind>("ma_cross");
  const [symbols, setSymbols] = useState<QuantSymbol[]>([]);
  const [params, setParams] = useState<Record<string, unknown>>(() => defaultParams("ma_cross"));
  const [cost, setCost] = useState<QuantCostConfig>({ ...DEFAULT_COST });
  const [startDate, setStartDate] = useState(() => yearsAgo(today(), 2));
  const [endDate, setEndDate] = useState(() => today());
  const [initialCash, setInitialCash] = useState("100000");
  const [forceRefresh, setForceRefresh] = useState(false);
  const [saveSnap, setSaveSnap] = useState(true);

  const [codeInput, setCodeInput] = useState("");
  const [resolving, setResolving] = useState(false);
  const [running, setRunning] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [result, setResult] = useState<QuantBacktestResult | null>(null);
  const [resultTitle, setResultTitle] = useState("");
  const [compareIds, setCompareIds] = useState<number[]>([]);
  const [deleting, setDeleting] = useState(false);

  const meta = STRATEGY_META.find((m) => m.kind === kind)!;

  const switchKind = (next: QuantStrategyKind) => {
    setKind(next);
    setParams(defaultParams(next));
    setEditingId(null);
    const nextMeta = STRATEGY_META.find((m) => m.kind === next)!;
    const trimmed = !nextMeta.multiSymbol && symbols.length > 1 ? symbols.slice(0, 1) : symbols;
    if (next === "dca_rebalance" && trimmed.length > 1) {
      setSymbols(equalizeWeights(trimmed));
    } else {
      setSymbols(trimmed.map((s) => ({ ...s, weight: null })));
    }
  };

  const addSymbol = (sym: QuantSymbol) => {
    setError("");
    if (!meta.multiSymbol) {
      setSymbols([{ ...sym, weight: null }]);
      return;
    }
    if (symbols.some((s) => s.secid === sym.secid)) return;
    const next = [...symbols, { ...sym, weight: null }];
    setSymbols(kind === "dca_rebalance" ? equalizeWeights(next) : next);
  };

  const resolveAndAdd = async () => {
    const code = codeInput.trim();
    if (!code) return;
    setResolving(true); setError("");
    try {
      const s = await api.quantResolveSymbol(code);
      addSymbol(s);
      setCodeInput("");
    } catch (e) { setError(errText(e)); }
    finally { setResolving(false); }
  };

  const removeSymbol = (secid: string) => {
    const next = symbols.filter((s) => s.secid !== secid);
    setSymbols(kind === "dca_rebalance" && next.length > 1 ? equalizeWeights(next) : next);
  };

  const loadStrategy = (s: QuantStrategy) => {
    setEditingId(s.id);
    setName(s.name);
    setKind(s.kind);
    setSymbols(s.symbols);
    setParams(s.params);
    setCost(s.cost);
    setNotice(`已载入策略「${s.name}」`);
    setError("");
  };

  const saveStrategy = async () => {
    setSaving(true); setError(""); setNotice("");
    try {
      const payload = { name: name.trim() || `${strategyLabel(kind)}策略`, kind, symbols, params, cost };
      const saved = editingId
        ? await api.quantUpdateStrategy(editingId, payload)
        : await api.quantSaveStrategy(payload);
      setEditingId(saved.id);
      setName(saved.name);
      setNotice(`策略「${saved.name}」已保存`);
      await onRefresh();
    } catch (e) { setError(errText(e)); }
    finally { setSaving(false); }
  };

  const runBacktest = async () => {
    const cash = parseFloat(initialCash);
    if (!Number.isFinite(cash) || cash < 1000) { setError("初始本金至少 1,000 元"); return; }
    setRunning(true); setError(""); setNotice("");
    try {
      const resp = await api.quantRunBacktest({
        strategy_id: editingId,
        strategy_name: name.trim() || `${strategyLabel(kind)}回测`,
        kind, symbols, params, cost, start_date: startDate, end_date: endDate,
        initial_cash: cash, force_refresh: forceRefresh, save: saveSnap,
      });
      setResult(resp.result);
      setResultTitle(`${name.trim() || strategyLabel(kind)} · ${symbols.map((s) => s.name).join(" / ")}`);
      if (resp.saved_id) {
        setNotice("回测完成并已保存到历史对比");
        await onRefresh();
      }
    } catch (e) { setError(errText(e)); }
    finally { setRunning(false); }
  };

  const openSavedBacktest = async (id: number) => {
    setError("");
    try {
      const d = await api.quantGetBacktest(id);
      setResult({
        start_date: d.summary.start_date, end_date: d.summary.end_date,
        initial_cash: d.summary.initial_cash, metrics: d.summary.metrics,
        equity_curve: d.equity_curve, trades: d.trades,
      });
      setResultTitle(`${d.summary.strategy_name} (${d.summary.start_date} – ${d.summary.end_date})`);
    } catch (e) { setError(errText(e)); }
  };

  const toggleCompare = (id: number) =>
    setCompareIds((prev) => prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]);

  const setP = (k: string, v: unknown) => setParams((p) => ({ ...p, [k]: v }));
  const numOrNull = (s: string) => (s.trim() === "" ? null : Number(s));

  const compared = backtests.filter((b) => compareIds.includes(b.id));
  const compareSlice = compared.slice(0, 6);
  const allSelected = backtests.length > 0 && compared.length === backtests.length;
  const someSelected = compared.length > 0 && !allSelected;

  const toggleSelectAll = () =>
    setCompareIds(allSelected ? [] : backtests.map((b) => b.id));

  const batchDeleteSelected = async () => {
    if (!compared.length) return;
    setDeleting(true); setError(""); setNotice("");
    try {
      for (const b of compared) {
        await api.quantDeleteBacktest(b.id);
      }
      const n = compared.length;
      setCompareIds([]);
      await onRefresh();
      setNotice(`已删除 ${n} 条历史回测记录`);
    } catch (e) { setError(errText(e)); }
    finally { setDeleting(false); }
  };

  return (
    <div className="grid">
      <div className="card span12">
        <div className="q-card-head">
          <div>
            <h2>策略配置与回测</h2>
            <p className="muted">复用 A 股 / 场内 ETF 与港美股前复权日线缓存 · 默认 T 日收盘出信号、T+1 日开盘成交，杜绝未来函数</p>
          </div>
          {strategies.length > 0 && (
            <div className="q-head-tools">
              <select className="q-ctrl" style={{ width: 220 }} aria-label="载入已保存策略" value={editingId ?? ""} onChange={(e) => {
                const s = strategies.find((x) => x.id === Number(e.target.value));
                if (s) loadStrategy(s); else setEditingId(null);
              }}>
                <option value="">新建策略配置…</option>
                {strategies.map((s) => <option key={s.id} value={s.id}>{s.name} ({strategyLabel(s.kind)})</option>)}
              </select>
              {editingId && (
                <button className="q-btn alt" onClick={async () => {
                  await api.quantDeleteStrategy(editingId);
                  setEditingId(null);
                  setNotice("已删除策略");
                  await onRefresh();
                }}>删除策略</button>
              )}
            </div>
          )}
        </div>

        {/* 1. 策略模板选择(5 等分满宽对齐) */}
        <SlidingGroup active={kind} className="q-templates" role="tablist" aria-label="策略模板">
          {STRATEGY_META.map((m) => (
            <button key={m.kind} role="tab" aria-selected={kind === m.kind} className={kind === m.kind ? "on" : ""} onClick={() => switchKind(m.kind)}>
              {m.label}
            </button>
          ))}
        </SlidingGroup>
        <p className="q-template-desc">{meta.desc}</p>

        {/* 2. 区块 A:策略名称与标的 */}
        <div className="q-section">
          <div className="q-section-title">
            <span>基本信息与标的</span>
            <span>{meta.multiSymbol ? "多标的池（至少 2 只）" : "单标的（1 只）"}</span>
          </div>
          <div className={`q-grid ${quickSymbols.length > 0 ? "q-cols-sym" : "q-cols-2"}`}>
            <div className="q-field">
              <label className="q-label">策略名称</label>
              <input className="q-ctrl" maxLength={80} value={name} onChange={(e) => setName(e.target.value)} placeholder="如：沪深300 双均线" />
            </div>
            <div className="q-field">
              <label className="q-label">输入证券代码添加标的</label>
              <div className="q-input-group">
                <input className="q-ctrl" value={codeInput} onChange={(e) => setCodeInput(e.target.value)}
                  onKeyDown={(e) => e.key === "Enter" && (e.preventDefault(), resolveAndAdd())}
                  placeholder="如 510300、600519、00700、QQQ" />
                <button type="button" className="q-btn alt" disabled={resolving} onClick={resolveAndAdd}>
                  {resolving ? "查询中…" : "添加"}
                </button>
              </div>
            </div>
            {quickSymbols.length > 0 && (
              <div className="q-field">
                <label className="q-label">从自选 / 持仓快速带入</label>
                <select className="q-ctrl" value="" onChange={(e) => {
                  const s = quickSymbols.find((x) => x.secid === e.target.value);
                  if (s) addSymbol(s);
                }}>
                  <option value="">选择已有场内标的…</option>
                  {quickSymbols.map((s) => <option key={s.secid} value={s.secid}>{s.name} ({s.code})</option>)}
                </select>
              </div>
            )}
          </div>

          <div className={`q-sym-tray${symbols.length > 0 ? " filled" : ""}`}>
            {symbols.length === 0 && (
              <span className="muted" style={{ fontSize: 13 }}>
                尚未添加标的 — 请在上方输入代码或从自选/持仓快速带入（{meta.multiSymbol ? "至少 2 只场内标的" : "1 只场内标的"}）
              </span>
            )}
            {symbols.map((s, idx) => (
              <span key={s.secid} className="quant-sym-pill">
                <b>{s.name}</b><small className="muted">{s.code}</small>
                {kind === "dca_rebalance" && symbols.length > 1 && (
                  <input className="rate-in num" style={{ width: 64 }} inputMode="decimal" aria-label={`${s.name} 目标权重`}
                    value={s.weight ?? ""} onChange={(e) => {
                      const v = numOrNull(e.target.value);
                      setSymbols((prev) => prev.map((x, i) => i === idx ? { ...x, weight: v } : x));
                    }} />
                )}
                {kind === "dca_rebalance" && symbols.length > 1 && <small>%</small>}
                <button type="button" className="lnk" aria-label={`移除 ${s.name}`} onClick={() => removeSymbol(s.secid)}>×</button>
              </span>
            ))}
            {kind === "dca_rebalance" && symbols.length > 1 && (
              <button type="button" className="lnk" onClick={() => setSymbols(equalizeWeights(symbols))}>等权分配</button>
            )}
          </div>
        </div>

        {/* 3. 区块 B:策略参数(按参数个数精确满行对齐) */}
        <div className="q-section">
          <div className="q-section-title"><span>策略参数 · {meta.label}</span></div>
          {kind === "ma_cross" && (
            <div className="q-grid q-cols-5">
              <div className="q-field"><label className="q-label">均线类型</label>
                <select className="q-ctrl" value={String(params.ma_type ?? "sma")} onChange={(e) => setP("ma_type", e.target.value)}>
                  <option value="sma">SMA（简单均线）</option><option value="ema">EMA（指数均线）</option>
                </select>
              </div>
              <div className="q-field"><label className="q-label">短周期（日）</label>
                <input className="q-ctrl num" type="number" min={2} max={200} value={Number(params.short_window ?? 10)} onChange={(e) => setP("short_window", Number(e.target.value))} />
              </div>
              <div className="q-field"><label className="q-label">长周期（日）</label>
                <input className="q-ctrl num" type="number" min={3} max={500} value={Number(params.long_window ?? 30)} onChange={(e) => setP("long_window", Number(e.target.value))} />
              </div>
              <div className="q-field"><label className="q-label">止损 %（选填）</label>
                <input className="q-ctrl num" inputMode="decimal" placeholder="如 8" value={params.stop_loss_pct == null ? "" : String(params.stop_loss_pct)} onChange={(e) => setP("stop_loss_pct", numOrNull(e.target.value))} />
              </div>
              <div className="q-field"><label className="q-label">止盈 %（选填）</label>
                <input className="q-ctrl num" inputMode="decimal" placeholder="如 25" value={params.take_profit_pct == null ? "" : String(params.take_profit_pct)} onChange={(e) => setP("take_profit_pct", numOrNull(e.target.value))} />
              </div>
            </div>
          )}
          {kind === "grid" && (
            <div className="q-grid q-cols-4">
              <div className="q-field"><label className="q-label">网格模式</label>
                <select className="q-ctrl" value={String(params.mode ?? "arithmetic")} onChange={(e) => setP("mode", e.target.value)}>
                  <option value="arithmetic">等差网格</option><option value="geometric">等比网格</option>
                </select>
              </div>
              <div className="q-field"><label className="q-label">价格下限（原币）</label>
                <input className="q-ctrl num" inputMode="decimal" value={String(params.lower_price ?? "")} onChange={(e) => setP("lower_price", Number(e.target.value))} />
              </div>
              <div className="q-field"><label className="q-label">价格上限（原币）</label>
                <input className="q-ctrl num" inputMode="decimal" value={String(params.upper_price ?? "")} onChange={(e) => setP("upper_price", Number(e.target.value))} />
              </div>
              <div className="q-field"><label className="q-label">网格格数</label>
                <input className="q-ctrl num" type="number" min={2} max={100} value={Number(params.grid_count ?? 10)} onChange={(e) => setP("grid_count", Number(e.target.value))} />
              </div>
            </div>
          )}
          {kind === "mean_reversion" && (
            <div className={`q-grid ${params.indicator === "bollinger" ? "q-cols-3" : "q-cols-4"}`}>
              <div className="q-field"><label className="q-label">指标类型</label>
                <select className="q-ctrl" value={String(params.indicator ?? "rsi")} onChange={(e) => setP("indicator", e.target.value)}>
                  <option value="rsi">RSI 相对强弱</option><option value="bollinger">布林带 (Bollinger)</option>
                </select>
              </div>
              <div className="q-field"><label className="q-label">周期（日）</label>
                <input className="q-ctrl num" type="number" min={2} max={200} value={Number(params.period ?? 14)} onChange={(e) => setP("period", Number(e.target.value))} />
              </div>
              {params.indicator === "bollinger" ? (
                <div className="q-field"><label className="q-label">标准差倍数（σ）</label>
                  <input className="q-ctrl num" inputMode="decimal" value={String(params.bb_std ?? 2.0)} onChange={(e) => setP("bb_std", Number(e.target.value))} />
                </div>
              ) : (
                <>
                  <div className="q-field"><label className="q-label">超卖买入线</label>
                    <input className="q-ctrl num" type="number" min={1} max={49} value={Number(params.rsi_oversold ?? 30)} onChange={(e) => setP("rsi_oversold", Number(e.target.value))} />
                  </div>
                  <div className="q-field"><label className="q-label">超买卖出线</label>
                    <input className="q-ctrl num" type="number" min={51} max={99} value={Number(params.rsi_overbought ?? 70)} onChange={(e) => setP("rsi_overbought", Number(e.target.value))} />
                  </div>
                </>
              )}
            </div>
          )}
          {kind === "momentum_rotation" && (
            <div className="q-grid q-cols-4">
              <div className="q-field"><label className="q-label">动量回看（交易日）</label>
                <input className="q-ctrl num" type="number" min={5} max={250} value={Number(params.lookback_days ?? 20)} onChange={(e) => setP("lookback_days", Number(e.target.value))} />
              </div>
              <div className="q-field"><label className="q-label">轮动周期（交易日）</label>
                <input className="q-ctrl num" type="number" min={1} max={120} value={Number(params.rebalance_days ?? 20)} onChange={(e) => setP("rebalance_days", Number(e.target.value))} />
              </div>
              <div className="q-field"><label className="q-label">持有前 K 只</label>
                <input className="q-ctrl num" type="number" min={1} max={Math.max(1, symbols.length - 1)} value={Number(params.top_k ?? 1)} onChange={(e) => setP("top_k", Number(e.target.value))} />
              </div>
              <div className="q-field"><label className="q-label">风控开关</label>
                <label className="q-check-box">
                  <input type="checkbox" checked={Boolean(params.require_positive ?? true)} onChange={(e) => setP("require_positive", e.target.checked)} />
                  <span>负动量全空仓</span>
                </label>
              </div>
            </div>
          )}
          {kind === "dca_rebalance" && (
            <div className="q-grid q-cols-3">
              <div className="q-field"><label className="q-label">周期（交易日）</label>
                <input className="q-ctrl num" type="number" min={1} max={250} value={Number(params.rebalance_days ?? 20)} onChange={(e) => setP("rebalance_days", Number(e.target.value))} />
              </div>
              <div className="q-field"><label className="q-label">偏离触发阈值 %</label>
                <input className="q-ctrl num" inputMode="decimal" value={String(params.drift_threshold_pct ?? 5)} onChange={(e) => setP("drift_threshold_pct", Number(e.target.value))} />
              </div>
              <div className="q-field"><label className="q-label">每期定投追加（元）</label>
                <input className="q-ctrl num" inputMode="decimal" value={String(params.periodic_cash ?? 0)} onChange={(e) => setP("periodic_cash", Number(e.target.value))} />
              </div>
            </div>
          )}
        </div>

        {/* 4. 区块 C:回测区间与交易成本(3 列 × 2 行完整铺满) */}
        <div className="q-section" style={{ marginBottom: 0 }}>
          <div className="q-section-title">
            <span>回测区间与交易成本</span>
            <span>A 股个股自动含卖出印花税万{cost.stamp_duty_bps}（场内 ETF 免印花税）· 100 股整手 / T+1</span>
          </div>
          <div className="q-grid q-cols-3">
            <div className="q-field"><label className="q-label">开始日期</label>
              <input className="q-ctrl" type="date" value={startDate} onChange={(e) => setStartDate(e.target.value)} />
            </div>
            <div className="q-field"><label className="q-label">结束日期</label>
              <input className="q-ctrl" type="date" value={endDate} onChange={(e) => setEndDate(e.target.value)} />
            </div>
            <div className="q-field"><label className="q-label">初始本金（元）</label>
              <input className="q-ctrl num" inputMode="decimal" value={initialCash} onChange={(e) => setInitialCash(e.target.value)} />
            </div>
            <div className="q-field"><label className="q-label">撮合价模式</label>
              <select className="q-ctrl" value={cost.exec_mode} onChange={(e) => setCost({ ...cost, exec_mode: e.target.value as "next_open" | "close" })}>
                <option value="next_open">T+1 开盘价（推荐·无未来函数）</option>
                <option value="close">T 日收盘价</option>
              </select>
            </div>
            <div className="q-field"><label className="q-label">佣金（万分之）</label>
              <input className="q-ctrl num" inputMode="decimal" value={cost.commission_bps} onChange={(e) => setCost({ ...cost, commission_bps: Number(e.target.value) })} />
            </div>
            <div className="q-field"><label className="q-label">滑点（万分之）</label>
              <input className="q-ctrl num" inputMode="decimal" value={cost.slippage_bps} onChange={(e) => setCost({ ...cost, slippage_bps: Number(e.target.value) })} />
            </div>
          </div>
        </div>

        <div className="quant-actions">
          <label className="q-inline-check">
            <input type="checkbox" checked={saveSnap} onChange={(e) => setSaveSnap(e.target.checked)} />
            <span>回测后保存结果用于历史对比</span>
          </label>
          <label className="q-inline-check">
            <input type="checkbox" checked={forceRefresh} onChange={(e) => setForceRefresh(e.target.checked)} />
            <span>强制重拉日线缓存</span>
          </label>
          <div style={{ flex: 1 }} />
          <button type="button" className="q-btn alt" disabled={saving || !symbols.length} onClick={saveStrategy}>
            {saving ? "保存中…" : editingId ? "更新策略" : "保存为策略"}
          </button>
          <button type="button" className="q-btn" disabled={running || !symbols.length} onClick={runBacktest}>
            {running ? "回测计算中…" : "运行回测"}
          </button>
        </div>

        {error && <div className="notice bad">{error}</div>}
        {notice && <div className="notice info">{notice}</div>}
      </div>

      {/* 回测结果区 */}
      {result && (
        <>
          <div className="card span12">
            <div className="sec-head" style={{ display: "flex", justifyContent: "space-between", alignItems: "baseline", flexWrap: "wrap", gap: 8 }}>
              <div>
                <h2>{resultTitle || "回测结果"}</h2>
                <p className="muted">
                  {result.start_date} 至 {result.end_date} · 成交模式：{result.metrics.exec_mode === "next_open" ? "T+1 开盘价" : "T 日收盘价"} · 总投入 {fmtYuan(result.metrics.total_invested)}
                </p>
              </div>
              <span className="disclaimer">历史回测不代表未来收益，不构成投资建议</span>
            </div>
            {result.metrics.cross_currency_note && <div className="notice info" style={{ marginBottom: 10 }}>{result.metrics.cross_currency_note}</div>}
            {result.metrics.alignment_note && <div className="notice info" style={{ marginBottom: 10 }}>{result.metrics.alignment_note}</div>}

            <div className="grid">
              <div className="card tile span3">
                <div className="muted">累计收益率</div>
                <div className={`tv num chg ${chgTone(result.metrics.total_return_pct)}`}>{fmtSignedPct(result.metrics.total_return_pct)}</div>
                <div className="muted">期末 {fmtYuan(result.metrics.final_equity)}</div>
              </div>
              <div className="card tile span3">
                <div className="muted">{result.metrics.xirr_pct != null ? "年化收益 (TWR)" : "年化收益 (CAGR)"}</div>
                <div className={`tv num chg ${chgTone(result.metrics.cagr_pct)}`}>{fmtSignedPct(result.metrics.cagr_pct)}</div>
                <div className="muted">
                  {result.metrics.xirr_pct != null
                    ? <>资金年化 XIRR {fmtSignedPct(result.metrics.xirr_pct)} · 基准 {fmtSignedPct(result.metrics.benchmark_return_pct)}</>
                    : <>基准 {fmtSignedPct(result.metrics.benchmark_return_pct)} · 超额 {fmtSignedPct(result.metrics.excess_return_pct)}</>}
                </div>
              </div>
              <div className="card tile span3">
                <div className="muted">最大回撤</div>
                <div className="tv num neg-text">{fmtSignedPct(result.metrics.max_drawdown_pct)}</div>
                <div className="muted">最长持续 {result.metrics.max_drawdown_days} 交易日 · 波动 {fmtRatio(result.metrics.annualized_vol_pct)}%</div>
              </div>
              <div className="card tile span3">
                <div className="muted">夏普比率 / 交易</div>
                <div className="tv num">{fmtRatio(result.metrics.sharpe_ratio)}</div>
                <div className="muted">胜率 {fmtSignedPct(result.metrics.win_rate_pct).replace("+", "")} · 盈亏比 {fmtRatio(result.metrics.profit_loss_ratio)} · {result.metrics.trade_count} 笔(费 {fmtYuan(result.metrics.total_fee)})</div>
              </div>
            </div>
          </div>

          {mode === "chart" ? (
            <>
              <div className="card viz span12"><EquityCurveChart points={result.equity_curve} /></div>
              <div className="card viz span12"><DrawdownChart points={result.equity_curve} /></div>
            </>
          ) : (
            <div className="card span12">
              <h3>净值采样表（最近 30 个交易日）</h3>
              <table className="tbl">
                <thead><tr><th>日期</th><th>策略净值</th><th>基准净值</th><th>回撤</th></tr></thead>
                <tbody>
                  {result.equity_curve.slice(-30).reverse().map((p) => (
                    <tr key={p.date}>
                      <td>{p.date}</td><td className="num">{fmtYuan(p.equity)}</td><td className="num">{fmtYuan(p.benchmark)}</td><td className="num neg-text">{fmtSignedPct(p.drawdown_pct)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}

          <div className="card span12">
            <h3>成交明细（共 {result.trades.length} 笔）</h3>
            {result.trades.length === 0 ? (
              <div className="empty">该回测区间内未触发任何买卖信号</div>
            ) : (
              <div style={{ maxHeight: 340, overflow: "auto" }}>
                <table className="tbl">
                  <thead>
                    <tr><th>成交日</th><th>信号日</th><th>标的</th><th>方向</th><th>股数</th><th>成交价</th><th>成交额</th><th>费用</th><th className="note-cell">触发原因</th></tr>
                  </thead>
                  <tbody>
                    {result.trades.map((t, i) => (
                      <tr key={`${t.date}-${t.secid}-${i}`}>
                        <td>{t.date}</td>
                        <td className="muted">{t.signal_date}</td>
                        <td>{t.name}</td>
                        <td><span className={`chip ${t.side === "buy" ? "bad" : "good"}`}>{sideLabel(t.side)}</span></td>
                        <td className="num">{t.shares}</td>
                        <td className="num">{t.price.toFixed(3)}</td>
                        <td className="num">{fmtYuan(t.amount)}</td>
                        <td className="num">{fmtYuan(t.fee)}</td>
                        <td className="note-cell muted">{t.reason}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </>
      )}

      {/* 历史回测对比 */}
      {backtests.length > 0 && (
        <div className="card span12">
          <div className="q-tbl-head">
            <h3>历史回测记录与对比</h3>
            {compared.length > 0 && (
              <div className="q-tbl-acts">
                <span className="muted">已选 {compared.length} 项</span>
                <button type="button" className="q-btn alt q-tbl-btn" onClick={() => setCompareIds([])}>取消全选</button>
                <button type="button" className="q-btn alt q-tbl-btn danger" disabled={deleting} onClick={batchDeleteSelected}>
                  {deleting ? "删除中…" : `批量删除 (${compared.length})`}
                </button>
              </div>
            )}
          </div>
          <div className="q-tbl-wrap">
            <table className="tbl">
              <thead>
                <tr>
                  <th className="t-chk">
                    <input
                      type="checkbox"
                      checked={allSelected}
                      ref={(el) => { if (el) el.indeterminate = someSelected; }}
                      aria-label="全选历史回测记录"
                      title={allSelected ? "取消全选" : "全选"}
                      onChange={toggleSelectAll}
                    />
                  </th>
                  <th className="t-left">策略</th>
                  <th className="t-left">类型 / 参数</th>
                  <th className="t-left">区间</th>
                  <th>累计收益</th>
                  <th>年化</th>
                  <th>最大回撤</th>
                  <th>夏普</th>
                  <th>交易</th>
                  <th>操作</th>
                </tr>
              </thead>
              <tbody>
                {backtests.map((b) => (
                  <tr key={b.id}>
                    <td className="t-chk">
                      <input type="checkbox" checked={compareIds.includes(b.id)} aria-label={`选择 ${b.strategy_name}`} onChange={() => toggleCompare(b.id)} />
                    </td>
                    <td className="t-left t-nowrap"><b>{b.strategy_name}</b></td>
                    <td className="t-left muted">{strategyLabel(b.kind)} · {summarizeParams(b.kind, b.params)}</td>
                    <td className="t-left t-nowrap muted">{b.start_date} – {b.end_date}</td>
                    <td className={`num t-nowrap chg ${chgTone(b.metrics.total_return_pct)}`}>{fmtSignedPct(b.metrics.total_return_pct)}</td>
                    <td className="num t-nowrap">{fmtSignedPct(b.metrics.cagr_pct)}</td>
                    <td className="num t-nowrap neg-text">{fmtSignedPct(b.metrics.max_drawdown_pct)}</td>
                    <td className="num t-nowrap">{fmtRatio(b.metrics.sharpe_ratio)}</td>
                    <td className="num t-nowrap">{b.metrics.trade_count}</td>
                    <td className="row-acts">
                      <button className="lnk" onClick={() => openSavedBacktest(b.id)}>查看</button>
                      <button className="lnk" onClick={async () => { await api.quantDeleteBacktest(b.id); setCompareIds((prev) => prev.filter((x) => x !== b.id)); await onRefresh(); }}>删除</button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>

          {compareSlice.length >= 2 && (
            <div style={{ marginTop: 14 }}>
              <h4 className="sub-h">
                并排对比（已选 {compared.length} 项{compared.length > compareSlice.length ? `，展示前 ${compareSlice.length} 项` : ""}）
              </h4>
              <div className="q-tbl-wrap">
                <table className="tbl">
                  <thead>
                    <tr><th>指标</th>{compareSlice.map((b) => <th key={b.id}>{b.strategy_name}</th>)}</tr>
                  </thead>
                  <tbody>
                    <tr><td>参数</td>{compareSlice.map((b) => <td key={b.id} className="muted">{summarizeParams(b.kind, b.params)}</td>)}</tr>
                    <tr><td>累计收益</td>{compareSlice.map((b) => <td key={b.id} className={`num chg ${chgTone(b.metrics.total_return_pct)}`}>{fmtSignedPct(b.metrics.total_return_pct)}</td>)}</tr>
                    <tr><td>年化收益</td>{compareSlice.map((b) => <td key={b.id} className="num">{fmtSignedPct(b.metrics.cagr_pct)}</td>)}</tr>
                    {compareSlice.some((b) => b.metrics.xirr_pct != null) && (
                      <tr><td>资金年化 (XIRR)</td>{compareSlice.map((b) => <td key={b.id} className="num">{b.metrics.xirr_pct != null ? fmtSignedPct(b.metrics.xirr_pct) : fmtSignedPct(b.metrics.cagr_pct)}</td>)}</tr>
                    )}
                    <tr><td>超额收益</td>{compareSlice.map((b) => <td key={b.id} className="num">{fmtSignedPct(b.metrics.excess_return_pct)}</td>)}</tr>
                    <tr><td>最大回撤</td>{compareSlice.map((b) => <td key={b.id} className="num neg-text">{fmtSignedPct(b.metrics.max_drawdown_pct)}</td>)}</tr>
                    <tr><td>夏普比率</td>{compareSlice.map((b) => <td key={b.id} className="num">{fmtRatio(b.metrics.sharpe_ratio)}</td>)}</tr>
                    <tr><td>交易次数 / 费用</td>{compareSlice.map((b) => <td key={b.id} className="num">{b.metrics.trade_count} 笔 / {fmtYuan(b.metrics.total_fee)}</td>)}</tr>
                  </tbody>
                </table>
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

// ---------- SVG 图表(复用 viz.tsx 与 charts.ts) ----------

function EquityCurveChart({ points }: { points: QuantEquityPoint[] }) {
  const [ref, w] = useWidth<HTMLDivElement>();
  const [hover, setHover] = useState<number | null>(null);
  const H = 220, pad = { top: 14, right: 16, bottom: 26, left: 60 };
  const plotW = Math.max(120, w - pad.left - pad.right);
  const plotH = H - pad.top - pad.bottom;

  const vals = points.flatMap((p) => [p.equity, p.benchmark]);
  const sc = lineScale(vals, 4);
  const xs = spreadX(points.length, pad.left, pad.left + plotW);
  const fy = linear([sc.min, sc.max], [pad.top + plotH, pad.top]);
  const stratPath = points.map((p, i) => `${i === 0 ? "M" : "L"}${xs[i].toFixed(1)},${fy(p.equity).toFixed(1)}`).join(" ");
  const benchPath = points.map((p, i) => `${i === 0 ? "M" : "L"}${xs[i].toFixed(1)},${fy(p.benchmark).toFixed(1)}`).join(" ");
  const cur = hover != null ? points[hover] : null;

  return (
    <>
      <ChartHead title="权益曲线（策略 vs 基准买入持有）" sub="移动鼠标查看每日净值">
        <Legend items={[{ cls: "sw-now", label: "策略净值" }, { cls: "sw-bench", label: "基准买入持有" }]} />
      </ChartHead>
      <div className="viz-wrap" ref={ref}>
        {w > 0 && points.length > 1 && (
          <svg width={w} height={H}
            onMouseMove={(e) => {
              const rect = e.currentTarget.getBoundingClientRect();
              setHover(nearestIndex(e.clientX - rect.left, xs));
            }}
            onMouseLeave={() => setHover(null)}>
            {sc.ticks.map((t) => {
              const y = fy(t);
              return (
                <g key={t}>
                  <line className="grid-line" x1={pad.left} x2={pad.left + plotW} y1={y} y2={y} />
                  <text className="ax" x={pad.left - 8} y={y + 4} textAnchor="end">{compactYuan(t * 100)}</text>
                </g>
              );
            })}
            <path className="line-bench" d={benchPath} />
            <path className="line-nw" d={stratPath} />
            {hover != null && cur && (
              <>
                <line className="cross" x1={xs[hover]} x2={xs[hover]} y1={pad.top} y2={pad.top + plotH} />
                <circle className="dot-nw" cx={xs[hover]} cy={fy(cur.equity)} r={4} />
              </>
            )}
            {[0, Math.floor((points.length - 1) / 2), points.length - 1].filter((v, i, a) => a.indexOf(v) === i).map((i) => (
              <text key={i} className="ax" x={xs[i]} y={H - 6} textAnchor={i === 0 ? "start" : i === points.length - 1 ? "end" : "middle"}>
                {points[i].date}
              </text>
            ))}
          </svg>
        )}
        {hover != null && cur && (
          <Tip x={xs[hover]} y={Math.min(pad.top + 8, H - TIP_H)} width={w} title={cur.date} rows={[
            { color: "var(--v-nw)", label: "策略净值", value: fmtYuan(cur.equity) },
            { color: "var(--muted)", label: "基准净值", value: fmtYuan(cur.benchmark) },
            { color: "var(--red)", label: "当日回撤", value: fmtSignedPct(cur.drawdown_pct) },
          ]} />
        )}
      </div>
    </>
  );
}

function DrawdownChart({ points }: { points: QuantEquityPoint[] }) {
  const [ref, w] = useWidth<HTMLDivElement>();
  const H = 128, pad = { top: 10, right: 16, bottom: 22, left: 60 };
  const plotW = Math.max(120, w - pad.left - pad.right);
  const plotH = H - pad.top - pad.bottom;

  const minDd = Math.min(-1, ...points.map((p) => p.drawdown_pct));
  const xs = spreadX(points.length, pad.left, pad.left + plotW);
  const fy = linear([minDd, 0], [pad.top + plotH, pad.top]);
  const line = points.map((p, i) => `${i === 0 ? "M" : "L"}${xs[i].toFixed(1)},${fy(p.drawdown_pct).toFixed(1)}`).join(" ");
  const area = points.length > 1
    ? `${line} L${xs[points.length - 1].toFixed(1)},${fy(0).toFixed(1)} L${xs[0].toFixed(1)},${fy(0).toFixed(1)} Z`
    : "";

  return (
    <>
      <ChartHead title="动态回撤曲线" sub="反映策略从历史最高点回落的幅度" />
      <div className="viz-wrap" ref={ref}>
        {w > 0 && points.length > 1 && (
          <svg width={w} height={H}>
            {[0, minDd / 2, minDd].map((t, i) => {
              const y = fy(t);
              return (
                <g key={i}>
                  <line className="grid-line" x1={pad.left} x2={pad.left + plotW} y1={y} y2={y} />
                  <text className="ax" x={pad.left - 8} y={y + 4} textAnchor="end">{t.toFixed(1)}%</text>
                </g>
              );
            })}
            <path className="area-dd" d={area} />
            <path className="line-dd" d={line} />
          </svg>
        )}
      </div>
    </>
  );
}
