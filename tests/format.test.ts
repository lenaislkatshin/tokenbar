import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  aggregateDailyToMonthly,
  aggregateDailyToWeekly,
  ALL_PLATFORMS,
  buildNiceAxisTicks,
  compareNullableNum,
  detectModelFamily,
  fmtDuration,
  fmtDurationAxis,
  fmtPct,
  fmtSessionTime,
  fmtTokAxis,
  fmtUSDAxis,
  fmtUSDCompact,
  PLATFORM_META,
  platformGridCols,
  resolveActiveSeriesKeys,
  resolveEnabledPlatforms,
  STACK_ORDER,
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

  it("STACK_ORDER 与 ALL_PLATFORMS 保持统一字母顺序且紧凑名称无缩写代号", () => {
    assert.deepEqual(STACK_ORDER, ALL_PLATFORMS);
    assert.deepEqual(ALL_PLATFORMS, [
      "antigravity",
      "claude",
      "codex",
      "dsh",
      "grok",
      "kimi",
      "minimax",
      "zcode",
    ]);
    const navNames = ALL_PLATFORMS.map((p) => PLATFORM_META[p].navName);
    const sortedNavNames = [...navNames].sort((a, b) => a.localeCompare(b, "en"));
    assert.deepEqual(navNames, sortedNavNames);
    assert.equal(PLATFORM_META.antigravity.short, "Antigravity");
    assert.equal(PLATFORM_META.claude.short, "Claude");
    assert.equal(PLATFORM_META.codex.short, "Codex");
    assert.equal(PLATFORM_META.dsh.short, "DeepSeek");
    assert.equal(PLATFORM_META.grok.navName, "Grok Build");
    assert.equal(PLATFORM_META.grok.short, "Grok");
    assert.equal(PLATFORM_META.kimi.navName, "Kimi Code");
    assert.equal(PLATFORM_META.kimi.short, "Kimi");
    assert.equal(PLATFORM_META.minimax.navName, "MiniMax Code");
    assert.equal(PLATFORM_META.minimax.short, "MiniMax");
    assert.equal(PLATFORM_META.zcode.short, "Zcode");
    assert.equal(detectModelFamily("kimi-k3.1-pro", "zcode"), "kimi");
    assert.equal(detectModelFamily("grok-4.7-fast", "zcode"), "grok");
    assert.equal(detectModelFamily("MiniMax-M4", "zcode"), "minimax");
    assert.deepEqual(resolveEnabledPlatforms(undefined), ALL_PLATFORMS);
    assert.deepEqual(resolveEnabledPlatforms([]), ALL_PLATFORMS);
    assert.deepEqual(resolveEnabledPlatforms(["zcode", "kimi", "minimax", "zcode"]), [
      "kimi",
      "minimax",
      "zcode",
    ]);
  });

  it("buildNiceAxisTicks 生成等差整洁纵轴刻度", () => {
    assert.deepEqual(buildNiceAxisTicks(0), { max: 0, ticks: [0] });
    assert.deepEqual(buildNiceAxisTicks(523_500_000), {
      max: 600_000_000,
      ticks: [0, 200_000_000, 400_000_000, 600_000_000],
    });
    assert.deepEqual(buildNiceAxisTicks(880_000_000), {
      max: 900_000_000,
      ticks: [0, 300_000_000, 600_000_000, 900_000_000],
    });
    assert.deepEqual(buildNiceAxisTicks(44_100_000), {
      max: 45_000_000,
      ticks: [0, 15_000_000, 30_000_000, 45_000_000],
    });
    assert.deepEqual(buildNiceAxisTicks(18.2), {
      max: 20,
      ticks: [0, 5, 10, 15, 20],
    });
    // 整数模式不出现小数刻度
    assert.deepEqual(buildNiceAxisTicks(2, "integer"), { max: 2, ticks: [0, 1, 2] });
    assert.deepEqual(buildNiceAxisTicks(12, "integer"), { max: 12, ticks: [0, 3, 6, 9, 12] });
    // 时长模式按整分或整小时取整
    assert.deepEqual(buildNiceAxisTicks(45, "duration"), { max: 45, ticks: [0, 15, 30, 45] });
    assert.deepEqual(buildNiceAxisTicks(140, "duration"), { max: 180, ticks: [0, 60, 120, 180] });
    assert.deepEqual(buildNiceAxisTicks(210, "duration"), {
      max: 240,
      ticks: [0, 60, 120, 180, 240],
    });
  });

  it("轴刻度格式化省略无意义的尾部 .0", () => {
    assert.equal(fmtTokAxis(0), "0");
    assert.equal(fmtTokAxis(200_000_000), "200M");
    assert.equal(fmtTokAxis(1_500_000), "1.5M");
    assert.equal(fmtTokAxis(1_000_000_000), "1B");
    assert.equal(fmtTokAxis(1_250_000_000), "1.25B");

    assert.equal(fmtUSDAxis(0), "$0");
    assert.equal(fmtUSDAxis(0.05), "$0.05");
    assert.equal(fmtUSDAxis(2.5), "$2.5");
    assert.equal(fmtUSDAxis(20), "$20");
    assert.equal(fmtUSDAxis(1500), "$1.5K");
    assert.equal(fmtUSDAxis(2000), "$2K");

    assert.equal(fmtDurationAxis(0), "0");
    assert.equal(fmtDurationAxis(30), "30m");
    assert.equal(fmtDurationAxis(60), "1h");
    assert.equal(fmtDurationAxis(90), "1.5h");
  });

  it("平台网格列数在 1–12 个平台下每行不超过 5 列且尽量均衡", () => {
    assert.deepEqual(
      [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12].map(platformGridCols),
      [1, 2, 3, 4, 5, 3, 4, 4, 5, 5, 4, 4]
    );
  });
});
