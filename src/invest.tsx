import { useEffect, useState } from "react";
import { LongPortConfig, useApi } from "./api";
import { InterestPanel } from "./interest";
import { PortfolioSection } from "./portfolio";
import { MarketView } from "./market";
import { MarketSourceModal } from "./marketSource";
import { QuantView } from "./quant";
import { SlidingGroup } from "./sliding";

type Tab = "market" | "advice" | "interest" | "quant";

/** 侧栏"理财":行情、组合建议、利息计算与量化交易。各标签页分开放,每页都不会太长。 */
export function InvestView() {
  const api = useApi();
  const [tab, setTab] = useState<Tab>("market");
  const [mode, setMode] = useState<"chart" | "table">("chart");
  // 利息页改了账户年利率后,组合建议要重新取数
  const [bump, setBump] = useState(0);
  const [sourceOpen, setSourceOpen] = useState(false);
  const [lpCfg, setLpCfg] = useState<LongPortConfig | null>(null);
  const changed = () => setBump((b) => b + 1);

  useEffect(() => {
    api.getMarketSourceConfig().then(setLpCfg).catch(() => {});
  }, [api]);

  const lpActive = Boolean(lpCfg?.enabled && lpCfg.app_key.trim());

  return (
    <>
      <div className="head">
        <h1>理财</h1>
        <button className="source-pill" onClick={() => setSourceOpen(true)} title="配置长桥 OpenAPI 与免费多源兜底">
          <i className={`source-dot${lpActive ? " live" : ""}`} />
          <span>数据源：{lpActive ? "长桥 + 免费兜底" : "免费多源"}</span>
        </button>
      </div>
      <div className="filters">
        <SlidingGroup active={tab} className="seg" role="tablist" aria-label="理财">
          <button role="tab" aria-selected={tab === "market"} className={tab === "market" ? "on" : ""} onClick={() => setTab("market")}>行情</button>
          <button role="tab" aria-selected={tab === "advice"} className={tab === "advice" ? "on" : ""} onClick={() => setTab("advice")}>组合建议</button>
          <button role="tab" aria-selected={tab === "interest"} className={tab === "interest" ? "on" : ""} onClick={() => setTab("interest")}>利息计算</button>
          <button role="tab" aria-selected={tab === "quant"} className={tab === "quant" ? "on" : ""} onClick={() => setTab("quant")}>量化</button>
        </SlidingGroup>
        {tab !== "interest" && (
          <SlidingGroup active={mode} className="seg" role="group" aria-label="显示方式">
            <button className={mode === "chart" ? "on" : ""} onClick={() => setMode("chart")}>图表</button>
            <button className={mode === "table" ? "on" : ""} onClick={() => setMode("table")}>表格</button>
          </SlidingGroup>
        )}
      </div>
      {tab === "market" && <MarketView mode={mode} />}
      {tab === "advice" && <PortfolioSection mode={mode} refreshKey={bump} onChanged={changed} />}
      {tab === "interest" && <InterestPanel refreshKey={bump} onChanged={changed} />}
      {tab === "quant" && <QuantView mode={mode} />}
      {sourceOpen && <MarketSourceModal onClose={() => setSourceOpen(false)} onSaved={setLpCfg} />}
    </>
  );
}
