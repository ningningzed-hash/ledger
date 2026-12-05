import { useState } from "react";
import { isPermissionGranted, requestPermission } from "@tauri-apps/plugin-notification";
import { QuantSignal, QuantStrategy, useApi } from "./api";
import { sideLabel, signalStatusLabel, strategyLabel } from "./quantText";
import { SlidingGroup } from "./sliding";

const errText = (e: unknown) => (typeof e === "string" ? e : String(e));

export function QuantSignalsView({
  strategies, signals, onRefresh,
}: {
  strategies: QuantStrategy[];
  signals: QuantSignal[];
  onRefresh: () => Promise<void>;
}) {
  const api = useApi();
  const [filter, setFilter] = useState<"all" | "pending" | "executed" | "ignored">("all");
  const [scanning, setScanning] = useState(false);
  const [busyId, setBusyId] = useState<number | null>(null);
  const [error, setError] = useState("");
  const [msg, setMsg] = useState("");

  const toggleMonitor = async (s: QuantStrategy, enabled: boolean) => {
    setError(""); setMsg("");
    try {
      if (enabled) {
        const granted = await isPermissionGranted().catch(() => false);
        if (!granted) await requestPermission().catch(() => {});
      }
      await api.quantSetStrategyFlags(s.id, null, enabled);
      setMsg(enabled ? `已为「${s.name}」开启每小时行情日信号监控` : `已关闭「${s.name}」信号监控`);
      await onRefresh();
    } catch (e) { setError(errText(e)); }
  };

  const scanNow = async () => {
    setScanning(true); setError(""); setMsg("");
    try {
      const r = await api.quantScanSignals();
      setMsg(r.checked_strategies === 0
        ? "暂无开启信号监控的策略，请先在下方打开至少一条策略的开关"
        : `已检查 ${r.checked_strategies} 条监控策略，发现 ${r.new_signals.length} 条新信号`);
      await onRefresh();
    } catch (e) { setError(errText(e)); }
    finally { setScanning(false); }
  };

  const execute = async (sig: QuantSignal) => {
    setBusyId(sig.id); setError(""); setMsg("");
    try {
      await api.quantExecuteSignal(sig.id);
      setMsg(`信号「${sig.name} ${sideLabel(sig.side)}」已同步执行到模拟盘`);
      await onRefresh();
    } catch (e) { setError(errText(e)); }
    finally { setBusyId(null); }
  };

  const ignore = async (sig: QuantSignal) => {
    setBusyId(sig.id); setError(""); setMsg("");
    try {
      await api.quantIgnoreSignal(sig.id);
      await onRefresh();
    } catch (e) { setError(errText(e)); }
    finally { setBusyId(null); }
  };

  const visible = filter === "all" ? signals : signals.filter((s) => s.status === filter);

  return (
    <div className="grid">
      <div className="card span12">
        <div className="q-card-head">
          <div>
            <h2>策略信号监控与通知</h2>
            <p className="muted">应用运行期间每小时检查一次已开启监控的策略；同一策略同一标的每个行情日最多通知一次。所有信号均为模拟信号，非投资建议。</p>
          </div>
          <button className="q-btn" disabled={scanning} onClick={scanNow}>{scanning ? "扫描中…" : "立即检查信号"}</button>
        </div>

        {strategies.length === 0 ? (
          <div className="empty">还没有保存的策略，先去「策略回测」保存策略后即可开启信号监控</div>
        ) : (
          strategies.map((s) => (
            <div className="row" key={s.id}>
              <div className="t">
                <b>{s.name} <span className="badge">{strategyLabel(s.kind)}</span></b>
                <span>{s.symbols.map((x) => x.name).join(" / ")}</span>
              </div>
              <label className="check" style={{ margin: 0 }}>
                <input type="checkbox" checked={s.signal_enabled} onChange={(e) => toggleMonitor(s, e.target.checked)} />
                <span>{s.signal_enabled ? "监控中" : "已关闭"}</span>
              </label>
            </div>
          ))
        )}
        {error && <div className="notice bad">{error}</div>}
        {msg && <div className="notice info">{msg}</div>}
      </div>

      <div className="card span12">
        <div className="sec-head" style={{ display: "flex", justifyContent: "space-between", alignItems: "center", flexWrap: "wrap", gap: 10 }}>
          <h3>信号历史中心（共 {visible.length} 条）</h3>
          <SlidingGroup active={filter} className="seg" role="tablist" aria-label="信号状态筛选">
            {([["all", "全部"], ["pending", "待处理"], ["executed", "已同步"], ["ignored", "已忽略"]] as const).map(([k, l]) => (
              <button key={k} role="tab" aria-selected={filter === k} className={filter === k ? "on" : ""} onClick={() => setFilter(k)}>{l}</button>
            ))}
          </SlidingGroup>
        </div>

        {visible.length === 0 ? (
          <div className="empty">暂无符合条件的策略信号</div>
        ) : (
          <table className="tbl">
            <thead>
              <tr><th>行情日</th><th>策略</th><th>标的</th><th>方向</th><th>参考价</th><th className="note-cell">触发理由</th><th>状态</th><th>操作</th></tr>
            </thead>
            <tbody>
              {visible.map((s) => (
                <tr key={s.id}>
                  <td>{s.quote_day}</td>
                  <td><b>{s.strategy_name}</b></td>
                  <td>{s.name}</td>
                  <td><span className={`chip ${s.side === "buy" ? "bad" : s.side === "sell" ? "good" : "warn"}`}>{sideLabel(s.side)}</span></td>
                  <td className="num">{s.ref_price.toFixed(3)}</td>
                  <td className="note-cell muted">{s.reason}</td>
                  <td>
                    <span className={`chip ${s.status === "pending" ? "warn" : s.status === "executed" ? "good" : "muted"}`}>
                      {signalStatusLabel(s.status)}
                    </span>
                  </td>
                  <td className="row-acts">
                    {s.status === "pending" ? (
                      <>
                        <button className="lnk" disabled={busyId === s.id} onClick={() => execute(s)}>执行到模拟盘</button>
                        <button className="lnk" disabled={busyId === s.id} onClick={() => ignore(s)}>忽略</button>
                      </>
                    ) : <span className="muted">—</span>}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}
