import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  aggregateDailyToMonthly,
  aggregateDailyToWeekly,
  compareNullableNum,
  fmtDuration,
  fmtPct,
  fmtSessionTime,
  fmtUSDCompact,
  resolveActiveSeriesKeys,
  toggleSeriesSelection,
} from "../src/utils/format.ts";

describe("format 工具函数", () => {
  it("fmtUSDCompact 使用大写 K 且保留合适小数位", () => {
    assert.equal(fmtUSDCompact(0), "$0");
    assert.equal(fmtUSDCompact(0.42), "$0.42");
    assert.equal(fmtUSDCompact(12.34), "$12.3");
    assert.equal(fmtUSDCompact(256.7), "$257");
    assert.equal(fmtUSDCompact(1250), "$1.25K");
    assert.equal(fmtUSDCompact(12500), "$12.5K");
  });

  it("fmtDuration 统一输出中文时长", () => {
    assert.equal(fmtDuration(45), "45 分钟");
    assert.equal(fmtDuration(120), "2 小时");
    assert.equal(fmtDuration(135), "2 小时 15 分");
    assert.equal(fmtDuration(6000), "100 小时");
  });

  it("fmtPct 与 fmtSessionTime 输出格式准确", () => {
    assert.equal(fmtPct(0), "0%");
    assert.equal(fmtPct(12.34), "12.3%");
    assert.equal(fmtSessionTime("2026-12-01", 2, 9, 5), "12-03 09:05");
  });

  it("compareNullableNum 无论升降序都将 null 置底", () => {
    const vals: Array<number | null> = [300, null, 100, 200, null];
    const asc = [...vals].sort((a, b) => compareNullableNum(a, b, 1));
    const desc = [...vals].sort((a, b) => compareNullableNum(a, b, -1));
    assert.deepEqual(asc, [100, 200, 300, null, null]);
    assert.deepEqual(desc, [300, 200, 100, null, null]);
  });

  it("aggregateDailyToWeekly 按周一合并同周数据", () => {
    const daily = [
      { iso: "2026-12-01", values: { a: 10 }, total: 10 },
      { iso: "2026-12-03", values: { a: 25 }, total: 25 },
      { iso: "2026-12-08", values: { a: 5 }, total: 5 },
    ];
    const weeks = aggregateDailyToWeekly(daily);
    assert.equal(weeks.length, 2);
    assert.equal(weeks[0].label, "11-30");
    assert.equal(weeks[0].total, 35);
    assert.equal(weeks[0].values.a, 35);
    assert.equal(weeks[1].label, "12-07");
    assert.equal(weeks[1].total, 5);
  });

  it("aggregateDailyToMonthly 跨年时在标签中显示年份", () => {
    const daily = [
      { iso: "2025-12-30", values: { a: 4 }, total: 4 },
      { iso: "2026-01-02", values: { a: 6 }, total: 6 },
    ];
    const months = aggregateDailyToMonthly(daily);
    assert.equal(months.length, 2);
    assert.equal(months[0].label, "25/12");
    assert.equal(months[1].label, "26/01");
  });

  it("toggleSeriesSelection 支持多选组合、自动归全与 Option 反向排除", () => {
    const all = ["claude", "codex", "antigravity", "zcode", "dsh"];
    // 全显态点击单项 -> 仅看该项
    let sel = toggleSeriesSelection([], all, "codex");
    assert.deepEqual(sel, ["codex"]);
    // 继续点击另一项 -> 叠加组合并保持稳定顺序
    sel = toggleSeriesSelection(sel, all, "antigravity");
    assert.deepEqual(sel, ["codex", "antigravity"]);
    // 再次点击已选项 -> 移出组合
    sel = toggleSeriesSelection(sel, all, "codex");
    assert.deepEqual(sel, ["antigravity"]);
    // 取消最后一项 -> 恢复全显
    sel = toggleSeriesSelection(sel, all, "antigravity");
    assert.deepEqual(sel, []);
    // 全显态 Option+点击 -> 隐藏该项，显示其余全部
    sel = toggleSeriesSelection([], all, "claude", true);
    assert.deepEqual(sel, ["codex", "antigravity", "zcode", "dsh"]);
    // 补选回最后缺失项 -> 覆盖全部，自动归回全显
    sel = toggleSeriesSelection(sel, all, "claude");
    assert.deepEqual(sel, []);
    // 仅有单个有效系列时始终视为全显
    assert.equal(resolveActiveSeriesKeys(["codex"], ["codex"]), null);
  });
});
