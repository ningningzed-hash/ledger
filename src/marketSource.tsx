import { useEffect, useState } from "react";
import { LongPortConfig, LongPortProbe, useApi } from "./api";

const errText = (e: unknown) => (typeof e === "string" ? e : String(e));

export function MarketSourceModal({ onClose, onSaved }: {
  onClose: () => void;
  onSaved: (cfg: LongPortConfig) => void;
}) {
  const api = useApi();
  const [cfg, setCfg] = useState<LongPortConfig | null>(null);
  const [testing, setTesting] = useState(false);
  const [saving, setSaving] = useState(false);
  const [probe, setProbe] = useState<LongPortProbe | null>(null);
  const [error, setError] = useState("");
  const [savedMsg, setSavedMsg] = useState("");

  useEffect(() => {
    api.getMarketSourceConfig().then(setCfg).catch((e) => setError(errText(e)));
  }, [api]);

  const setField = <K extends keyof LongPortConfig>(k: K, v: LongPortConfig[K]) => {
    setCfg((c) => c && { ...c, [k]: v });
    setSavedMsg("");
    setError("");
  };

  const test = async () => {
    if (!cfg) return;
    setTesting(true); setError(""); setProbe(null);
    try { setProbe(await api.testLongportConnection(cfg)); }
    catch (e) { setError(errText(e)); }
    finally { setTesting(false); }
  };

  const save = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!cfg) return;
    setSaving(true); setError(""); setSavedMsg("");
    try {
      const next = await api.saveMarketSourceConfig(cfg);
      setCfg(next);
      onSaved(next);
      setSavedMsg("行情数据源配置已保存并立即生效");
    } catch (e2) { setError(errText(e2)); }
    finally { setSaving(false); }
  };

  return (
    <div className="modal on" onClick={(e) => e.target === e.currentTarget && !saving && onClose()}>
      <form className="sheet wide" onSubmit={save}>
        <h2>行情与量化数据源</h2>
        <div className="notice info" style={{ marginTop: 0, marginBottom: 12 }}>
          <b>当前路由策略：</b>
          {cfg?.enabled && cfg.app_key.trim()
            ? "优先长桥 OpenAPI（A 股 / 港股 / 美股前复权日线与实时报价），不支持或查不到的标的自动回退免费多源池（东方财富 → 腾讯 → Yahoo）。"
            : "免费多源自动故障转移（东方财富 push2his → 腾讯 fqkline → Yahoo Finance v8），免注册开箱即用。"}
        </div>

        {!cfg ? (
          <p className="muted">{error || "正在加载配置…"}</p>
        ) : (
          <>
            <label className="check" style={{ marginBottom: 12 }}>
              <input type="checkbox" checked={cfg.enabled} onChange={(e) => setField("enabled", e.target.checked)} />
              <span>
                <b>启用长桥（LongPort）OpenAPI 作为主力源</b>
                <em>官方 Rust SDK（HTTP 模式，不占 WebSocket 连接数）；4 年内日线优先不扣月度历史标的额度。</em>
              </span>
            </label>

            <div className="q-field" style={{ marginBottom: 10 }}>
              <label className="q-label" htmlFor="lp-key">App Key</label>
              <input id="lp-key" className="q-ctrl" autoComplete="off" value={cfg.app_key}
                placeholder="从长桥开发者后台复制 App Key" onChange={(e) => setField("app_key", e.target.value)} />
            </div>

            <div className="q-field" style={{ marginBottom: 10 }}>
              <label className="q-label" htmlFor="lp-secret">App Secret</label>
              <input id="lp-secret" className="q-ctrl" type="password" autoComplete="off" value={cfg.app_secret}
                placeholder="从长桥开发者后台复制 App Secret" onChange={(e) => setField("app_secret", e.target.value)} />
            </div>

            <div className="q-field" style={{ marginBottom: 10 }}>
              <label className="q-label" htmlFor="lp-token">Access Token</label>
              <input id="lp-token" className="q-ctrl" type="password" autoComplete="off" value={cfg.access_token}
                placeholder="从长桥开发者后台复制 Access Token（到期后可在此更新）" onChange={(e) => setField("access_token", e.target.value)} />
            </div>

            <p className="muted" style={{ fontSize: 12, marginBottom: 10 }}>
              凭据按用户独立保存在本机数据库，不会随 JSON 备份导出。未填写或关闭开关时自动使用免费多源兜底。
            </p>

            {probe && (
              <div className={`notice ${probe.ok ? "info" : "bad"}`} style={{ marginBottom: 10 }}>
                <b>{probe.message}</b>
                {probe.samples.length > 0 && <div className="muted" style={{ marginTop: 4 }}>样例报价：{probe.samples.join(" · ")}</div>}
              </div>
            )}
            {error && <div className="notice bad" style={{ marginBottom: 10 }}>{error}</div>}
            {savedMsg && <div className="notice info" style={{ marginBottom: 10 }}>{savedMsg}</div>}

            <div className="q-grid q-cols-2" style={{ marginBottom: 8 }}>
              <button type="button" className="q-btn alt" disabled={testing || saving} onClick={test}>
                {testing ? "正在测试长桥连接…" : "测试连接"}
              </button>
              <button type="submit" className="q-btn" disabled={saving || testing}>
                {saving ? "保存中…" : "保存配置"}
              </button>
            </div>
          </>
        )}
        <button type="button" className="cancel" disabled={saving} onClick={onClose}>关闭</button>
      </form>
    </div>
  );
}
