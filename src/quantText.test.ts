import { describe, expect, it } from "vitest";
import { chgTone, defaultParams, equalizeWeights, fmtRatio, fmtSignedPct, signalStatusLabel, strategyLabel, summarizeParams, yearsAgo } from "./quantText";

describe("quantText", () => {
  it("formats signed percentages and ratios without NaN", () => {
    expect(fmtSignedPct(12.345)).toBe("+12.35%");
    expect(fmtSignedPct(-3.4)).toBe("−3.40%");
    expect(fmtSignedPct(0)).toBe("0.00%");
    expect(fmtSignedPct(null)).toBe("—");
    expect(fmtRatio(1.456)).toBe("1.46");
    expect(fmtRatio(null)).toBe("—");
    expect(chgTone(0.5)).toBe("up");
    expect(chgTone(-0.5)).toBe("down");
    expect(chgTone(0)).toBe("flat");
  });

  it("summarizes each strategy template", () => {
    expect(strategyLabel("ma_cross")).toBe("双均线趋势");
    expect(summarizeParams("ma_cross", defaultParams("ma_cross"))).toBe("SMA 10/30");
    expect(summarizeParams("grid", defaultParams("grid"))).toContain("等差");
    expect(summarizeParams("mean_reversion", defaultParams("mean_reversion"))).toContain("RSI(14)");
    expect(summarizeParams("momentum_rotation", defaultParams("momentum_rotation"))).toContain("Top1");
    expect(summarizeParams("dca_rebalance", defaultParams("dca_rebalance"))).toContain("偏离5%");
    expect(signalStatusLabel("executed")).toBe("已同步模拟盘");
  });

  it("equalizes multi-symbol weights to sum exactly to 100", () => {
    const syms = [
      { secid: "1.510300", code: "510300", name: "300" },
      { secid: "105.QQQ", code: "QQQ", name: "QQQ" },
      { secid: "1.518880", code: "518880", name: "黄金" },
    ];
    const eq = equalizeWeights(syms);
    const sum = eq.reduce((acc, s) => acc + (s.weight ?? 0), 0);
    expect(Math.round(sum * 100) / 100).toBe(100);
    expect(yearsAgo("2026-12-05", 2)).toBe("2024-12-05");
  });
});
