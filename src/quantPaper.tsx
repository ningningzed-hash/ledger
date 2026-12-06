import { useState } from "react";
import { ask } from "@tauri-apps/plugin-dialog";
import { PaperSnapshot, PaperView, QuantStrategy, QuantSymbol, useApi, fmt } from "./api";
import { compactYuan, lineScale, linear, spreadX } from "./charts";
import { chgTone, fmtSignedPct, sideLabel, strategyLabel } from "./quantText";
import { ChartHead, useWidth } from "./viz";
import { SlidingGroup } from "./sliding";

const errText = (e: unknown) => (typeof e === "string" ? e : String(e));

export function QuantPaperView({
  mode, paper, strategies, quickSymbols, onRefresh,
}: {
  mode: "chart" | "table";
  paper: PaperView | null;
  strategies: QuantStrategy[];
  quickSymbols: QuantSymbol[];
  onRefresh: (refreshQuotes?: boolean) => Promise<void>;
}) {
  const api = useApi();
  const [initCash, setInitCash] = useState("100000");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [msg, setMsg] = useState("");
  const [orderOpen, setOrderOpen] = useState(false);

  const init = async () => {
    const yuan = parseFloat(initCash);
    if (!Number.isFinite(yuan) || yuan < 1000) { setError("初始虚拟资金至少 1,000 元"); return; }
    setBusy(true); setError("");
    try {
      await api.quantInitPaper({ initial_cash: Math.round(yuan * 100), commission_bps: 3, stamp_duty_bps: 5, slippage_bps: 5 });
      await onRefresh(false);
    } catch (e) { setError(errText(e)); }
    finally { setBusy(false); }
  };

  const step = async () => {
    setBusy(true); setError(""); setMsg("");
    try {
      const r = await api.quantStepPaper();
      setMsg(r.messages.length ? `本次步进成交 ${r.executed_orders} 笔：${r.messages.join("；")}` : `步进完成，成交 ${r.executed_orders} 笔`);
      await onRefresh(false);
    } catch (e) { setError(errText(e)); }
    finally { setBusy(false); }
  };

  const reset = async () => {
    if (!(await ask("将清空所有模拟持仓、模拟成交流水与净值记录，并恢复初始虚拟本金。不影响真实账本，确定重置吗？", { title: "重置模拟盘", kind: "warning" }))) return;
    setBusy(true); setError(""); setMsg("");
    try {
      await api.quantResetPaper(null);
      setMsg("模拟盘已重置");
      await onRefresh(false);
    } catch (e) { setError(errText(e)); }
    finally { setBusy(false); }
  };

  if (!paper) {
    return (
      <div className="grid">
        <div className="card span12">
          <h2>开启量化模拟盘（Paper Trading）</h2>
          <p className="muted" style={{ margin: "6px 0 14px" }}>
            使用虚拟资金跟踪策略实盘步进或练习手动买卖。模拟盘使用完全独立的数据表，绝不会影响你的真实净资产、账目与真实持仓。
          </p>
          <div className="q-input-group" style={{ maxWidth: 380 }}>
            <input className="q-ctrl num" inputMode="decimal" value={initCash} onChange={(e) => setInitCash(e.target.value)} placeholder="初始虚拟资金（元）" />
            <button className="q-btn" disabled={busy} onClick={init}>{busy ? "创建中…" : "创建模拟盘"}</button>
          </div>
          {error && <div className="notice bad">{error}</div>}
        </div>
      </div>
    );
  }

  return (
    <div className="grid">
      <div className="card span12">
        <div className="sec-head" style={{ display: "flex", justifyContent: "space-between", alignItems: "center", flexWrap: "wrap", gap: 10 }}>
          <div>
            <h2>{paper.account.name} <span className="badge">虚拟资金 · 与真实账本隔离</span></h2>
            <p className="muted">初始本金 ¥{fmt(paper.account.initial_cash)} · 佣金万{paper.account.commission_bps} · A 股印花税万{paper.account.stamp_duty_bps} · 滑点万{paper.account.slippage_bps}</p>
          </div>
          <div className="q-head-tools">
            <button className="q-btn" disabled={busy} onClick={step}>{busy ? "执行中…" : "按最新行情步进"}</button>
            <button className="q-btn alt" disabled={busy} onClick={() => setOrderOpen(true)}>手动模拟下单</button>
            <button className="q-btn alt" disabled={busy} onClick={() => onRefresh(true)}>刷新市值</button>
            <button className="q-btn alt" disabled={busy} onClick={reset}>重置模拟盘</button>
          </div>
        </div>

        <div className="grid">
          <div className="card tile span3">
            <div className="muted">模拟总资产</div>
            <div className="tv num">¥{fmt(paper.total_equity)}</div>
            <div className="muted">虚拟账户总权益</div>
          </div>
          <div className="card tile span3">
            <div className="muted">可用现金</div>
            <div className="tv num">¥{fmt(paper.account.cash)}</div>
            <div className="muted">持仓市值 ¥{fmt(paper.market_value)}</div>
          </div>
          <div className="card tile span3">
            <div className="muted">累计模拟盈亏</div>
            <div className={`tv num chg ${chgTone(paper.total_pnl)}`}>{paper.total_pnl >= 0 ? "+" : "−"}¥{fmt(Math.abs(paper.total_pnl))}</div>
            <div className="muted">累计收益率 {fmtSignedPct(paper.total_return_pct)}</div>
          </div>
          <div className="card tile span3">
            <div className="muted">模拟持仓 / 成交</div>
            <div className="tv num">{paper.positions.length} 只</div>
            <div className="muted">累计成交 {paper.orders.length} 笔</div>
          </div>
        </div>
        {error && <div className="notice bad">{error}</div>}
        {msg && <div className="notice info">{msg}</div>}
      </div>

      {/* 绑定到模拟盘的策略 */}
      <div className="card span12">
        <h3>策略托管到模拟盘</h3>
        {strategies.length === 0 ? (
          <div className="empty">还没有保存的策略，先在「策略回测」里配置并保存一条策略吧</div>
        ) : (
          strategies.map((s) => (
            <div className="row" key={s.id}>
              <div className="t">
                <b>{s.name} <span className="badge">{strategyLabel(s.kind)}</span></b>
                <span>{s.symbols.map((x) => x.name).join(" / ")}{s.last_paper_day ? ` · 最近步进 ${s.last_paper_day}` : " · 尚未步进"}</span>
              </div>
              <label className="check" style={{ margin: 0 }}>
                <input type="checkbox" checked={s.paper_enabled} onChange={async (e) => {
                  await api.quantSetStrategyFlags(s.id, e.target.checked, null);
                  await onRefresh(false);
                }} />
                <span>{s.paper_enabled ? "已启用" : "未启用"}</span>
              </label>
            </div>
          ))
        )}
      </div>

      {/* 净值曲线 */}
      {mode === "chart" && paper.snapshots.length > 1 && (
        <div className="card viz span12"><PaperEquityChart snapshots={paper.snapshots} /></div>
      )}

      {/* 模拟持仓 */}
      <div className="card span12">
        <h3>当前模拟持仓</h3>
        {paper.positions.length === 0 ? (
          <div className="empty">模拟盘当前空仓</div>
        ) : (
          <table className="tbl">
            <thead>
              <tr><th>标的</th><th>币种</th><th>持股</th><th>成本均价(CNY)</th><th>最新价(CNY)</th><th>市值(CNY)</th><th>浮动盈亏</th></tr>
            </thead>
            <tbody>
              {paper.positions.map((p) => (
                <tr key={p.id}>
                  <td><b>{p.name}</b> <small className="muted">{p.code}</small></td>
                  <td className="muted">{p.currency}</td>
                  <td className="num">{p.shares}</td>
                  <td className="num">¥{p.avg_cost_cny.toFixed(3)}</td>
                  <td className="num">¥{p.price_cny.toFixed(3)}</td>
                  <td className="num">¥{fmt(p.market_value_cny)}</td>
                  <td className={`num chg ${chgTone(p.pnl_cny)}`}>
                    {p.pnl_cny >= 0 ? "+" : "−"}¥{fmt(Math.abs(p.pnl_cny))} ({fmtSignedPct(p.pnl_pct)})
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>

      {/* 模拟成交流水 */}
      <div className="card span12">
        <h3>模拟成交流水</h3>
        {paper.orders.length === 0 ? (
          <div className="empty">暂无模拟成交记录</div>
        ) : (
          <div style={{ maxHeight: 320, overflow: "auto" }}>
            <table className="tbl">
              <thead>
                <tr><th>日期</th><th>标的</th><th>方向</th><th>股数</th><th>原币价</th><th>汇率</th><th>金额(CNY)</th><th>费用</th><th className="note-cell">原因</th></tr>
              </thead>
              <tbody>
                {paper.orders.map((o) => (
                  <tr key={o.id}>
                    <td>{o.trade_date}</td>
                    <td>{o.name}</td>
                    <td><span className={`chip ${o.side === "buy" ? "bad" : "good"}`}>{sideLabel(o.side)}</span></td>
                    <td className="num">{o.shares}</td>
                    <td className="num">{o.price_native.toFixed(3)}</td>
                    <td className="num">{o.fx_rate.toFixed(4)}</td>
                    <td className="num">¥{fmt(o.amount_cny)}</td>
                    <td className="num">¥{fmt(o.fee_cny)}</td>
                    <td className="note-cell muted">{o.reason}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>

      {orderOpen && (
        <ManualOrderModal quickSymbols={quickSymbols} onClose={() => setOrderOpen(false)} onDone={async () => {
          setOrderOpen(false);
          setMsg("模拟下单已成交");
          await onRefresh(false);
        }} />
      )}
    </div>
  );
}

function ManualOrderModal({ quickSymbols, onClose, onDone }: {
  quickSymbols: QuantSymbol[]; onClose: () => void; onDone: () => Promise<void>;
}) {
  const api = useApi();
  const [side, setSide] = useState<"buy" | "sell">("buy");
  const [code, setCode] = useState("");
  const [sym, setSym] = useState<QuantSymbol | null>(quickSymbols[0] ?? null);
  const [shares, setShares] = useState("100");
  const [price, setPrice] = useState("");
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");

  const resolve = async () => {
    if (!code.trim()) return;
    setBusy(true); setErr("");
    try { setSym(await api.quantResolveSymbol(code.trim())); setCode(""); }
    catch (e) { setErr(errText(e)); }
    finally { setBusy(false); }
  };

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!sym) { setErr("请先选择或查询一只证券"); return; }
    setBusy(true); setErr("");
    try {
      await api.quantPlacePaperOrder({
        secid: sym.secid, code: sym.code, name: sym.name, side,
        shares: Number(shares), price_native: price.trim() ? Number(price) : null, reason: reason.trim() || null,
      });
      await onDone();
    } catch (e2) { setErr(errText(e2)); setBusy(false); }
  };

  return (
    <div className="modal on" onClick={(e) => e.target === e.currentTarget && !busy && onClose()}>
      <form className="sheet" onSubmit={submit}>
        <h2>手动模拟下单</h2>
        <SlidingGroup active={side} className="tog kind-tog" role="radiogroup">
          <button type="button" className={side === "buy" ? "on" : ""} onClick={() => setSide("buy")}>模拟买入</button>
          <button type="button" className={side === "sell" ? "on" : ""} onClick={() => setSide("sell")}>模拟卖出</button>
        </SlidingGroup>
        {quickSymbols.length > 0 && (
          <div className="q-field" style={{ marginBottom: 10 }}>
            <label className="q-label">从自选 / 持仓选择</label>
            <select className="q-ctrl" value={sym?.secid ?? ""} onChange={(e) => setSym(quickSymbols.find((x) => x.secid === e.target.value) ?? null)}>
              <option value="">选择已有场内标的…</option>
              {quickSymbols.map((s) => <option key={s.secid} value={s.secid}>{s.name} ({s.code})</option>)}
            </select>
          </div>
        )}
        <div className="q-field" style={{ marginBottom: 10 }}>
          <label className="q-label">或输入代码查询</label>
          <div className="q-input-group">
            <input className="q-ctrl" placeholder="如 510300 / QQQ" value={code} onChange={(e) => setCode(e.target.value)} />
            <button type="button" className="q-btn alt" disabled={busy} onClick={resolve}>查代码</button>
          </div>
        </div>
        {sym && <p className="muted" style={{ marginBottom: 10, fontSize: 12.5 }}>已选：<b>{sym.name}</b> ({sym.secid})</p>}
        <div className="q-grid q-cols-2" style={{ marginBottom: 10 }}>
          <div className="q-field">
            <label className="q-label">委托股数（A 股 100 整数倍）</label>
            <input className="q-ctrl num" type="number" min={1} step={1} value={shares} onChange={(e) => setShares(e.target.value)} required />
          </div>
          <div className="q-field">
            <label className="q-label">参考原币价（留空取实时）</label>
            <input className="q-ctrl num" inputMode="decimal" placeholder="自动取最新价" value={price} onChange={(e) => setPrice(e.target.value)} />
          </div>
        </div>
        <div className="q-field" style={{ marginBottom: 12 }}>
          <label className="q-label">备注 / 理由（选填）</label>
          <input className="q-ctrl" placeholder="如：网格第一档建仓" value={reason} onChange={(e) => setReason(e.target.value)} />
        </div>
        {err && <div className="notice bad" style={{ marginBottom: 10 }}>{err}</div>}
        <button className="go" disabled={busy}>{busy ? "提交中…" : side === "buy" ? "确认模拟买入" : "确认模拟卖出"}</button>
        <button type="button" className="cancel" disabled={busy} onClick={onClose}>取消</button>
      </form>
    </div>
  );
}

function PaperEquityChart({ snapshots }: { snapshots: PaperSnapshot[] }) {
  const [ref, w] = useWidth<HTMLDivElement>();
  const H = 180, pad = { top: 12, right: 16, bottom: 24, left: 60 };
  const plotW = Math.max(120, w - pad.left - pad.right);
  const plotH = H - pad.top - pad.bottom;
  const vals = snapshots.map((s) => s.equity / 100);
  const sc = lineScale(vals, 3);
  const xs = spreadX(snapshots.length, pad.left, pad.left + plotW);
  const fy = linear([sc.min, sc.max], [pad.top + plotH, pad.top]);
  const line = snapshots.map((s, i) => `${i === 0 ? "M" : "L"}${xs[i].toFixed(1)},${fy(s.equity / 100).toFixed(1)}`).join(" ");

  return (
    <>
      <ChartHead title="模拟盘每日权益走势" sub="仅统计虚拟账户，与真实净资产隔离" />
      <div className="viz-wrap" ref={ref}>
        {w > 0 && (
          <svg width={w} height={H}>
            {sc.ticks.map((t) => {
              const y = fy(t);
              return (
                <g key={t}>
                  <line className="grid-line" x1={pad.left} x2={pad.left + plotW} y1={y} y2={y} />
                  <text className="ax" x={pad.left - 8} y={y + 4} textAnchor="end">{compactYuan(t * 100)}</text>
                </g>
              );
            })}
            <path className="line-nw" d={line} />
          </svg>
        )}
      </div>
    </>
  );
}
