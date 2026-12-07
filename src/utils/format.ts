import type { PlatformId, RangeKey, ThemeChoice } from "../types";

export const THEME_STORAGE_KEY = "tokenbar-theme";

export function readSavedTheme(): ThemeChoice {
  const saved = localStorage.getItem(THEME_STORAGE_KEY);
  return saved === "light" || saved === "dark" || saved === "system" ? saved : "system";
}

export const SUMMARY_RANGE_OPTIONS: { value: RangeKey; label: string }[] = [
  { value: "all", label: "全部" },
  { value: "d90", label: "90 天" },
  { value: "d30", label: "30 天" },
  { value: "week", label: "7 天" },
  { value: "today", label: "今日" },
];

const intFmt = new Intl.NumberFormat("en-US");

export function fmtInt(v: number): string {
  return intFmt.format(Math.round(v || 0));
}

export function fmtUSD(v: number, digits = 2): string {
  const n = Number(v || 0);
  return (
    "$" +
    n.toLocaleString("en-US", {
      minimumFractionDigits: digits,
      maximumFractionDigits: digits,
    })
  );
}

export function fmtTok(v: number): string {
  if (v >= 1e9) return (v / 1e9).toFixed(2) + "B";
  if (v >= 1e6) return (v / 1e6).toFixed(1) + "M";
  if (v >= 1e3) return (v / 1e3).toFixed(1) + "K";
  return fmtInt(v);
}

function stripTrailingZeros(s: string): string {
  return s.includes(".") ? s.replace(/\.?0+$/, "") : s;
}

export function fmtTokAxis(v: number): string {
  if (v <= 0) return "0";
  if (v >= 1e9) return stripTrailingZeros((v / 1e9).toFixed(2)) + "B";
  if (v >= 1e6) return stripTrailingZeros((v / 1e6).toFixed(1)) + "M";
  if (v >= 1e3) return stripTrailingZeros((v / 1e3).toFixed(1)) + "K";
  return fmtInt(v);
}

export function fmtUSDAxis(v: number): string {
  if (v <= 0) return "$0";
  if (v >= 1000) return "$" + stripTrailingZeros((v / 1000).toFixed(2)) + "K";
  if (v >= 100) return "$" + Math.round(v);
  if (v >= 10) return "$" + stripTrailingZeros(v.toFixed(1));
  if (v >= 1) return "$" + stripTrailingZeros(v.toFixed(2));
  if (v >= 0.01) return "$" + stripTrailingZeros(v.toFixed(3));
  return "$" + stripTrailingZeros(v.toFixed(4));
}

export function fmtDurationAxis(minutes: number): string {
  if (minutes <= 0) return "0";
  if (minutes < 60) return `${Math.round(minutes)}m`;
  return `${stripTrailingZeros((minutes / 60).toFixed(1))}h`;
}

export type AxisScaleMode = "number" | "integer" | "duration";

export interface NiceAxisScale {
  max: number;
  ticks: number[];
}

const NICE_STEP_MULTS = [1, 1.5, 2, 2.5, 3, 5];
const DURATION_BASE_STEPS = [5, 10, 15, 20, 30, 60, 120, 180, 240, 300, 360, 480, 600, 720];

function findNiceStep(rawStep: number, integerOnly: boolean): number {
  if (rawStep <= 0) return 1;
  const exp = Math.floor(Math.log10(rawStep));
  for (let e = exp; e <= exp + 1; e++) {
    const pow = 10 ** e;
    for (const m of NICE_STEP_MULTS) {
      const cand = Number((m * pow).toPrecision(12));
      if (integerOnly && (!Number.isInteger(cand) || cand < 1)) continue;
      if (cand >= rawStep - 1e-12) return cand;
    }
  }
  return Number((10 ** (exp + 1)).toPrecision(12));
}

function findNiceDurationStep(rawStep: number): number {
  for (const step of DURATION_BASE_STEPS) {
    if (step >= rawStep - 1e-12) return step;
  }
  return findNiceStep(rawStep / 60, true) * 60;
}

/** 计算视觉友好的等差纵轴刻度（优先 3 段，显著减少顶部空白时切 4 段） */
export function buildNiceAxisTicks(rawMax: number, mode: AxisScaleMode = "number"): NiceAxisScale {
  if (!Number.isFinite(rawMax) || rawMax <= 0) {
    return { max: 0, ticks: [0] };
  }
  if ((mode === "integer" || mode === "duration") && rawMax <= 4) {
    const segs = Math.max(1, Math.ceil(rawMax));
    return {
      max: segs,
      ticks: Array.from({ length: segs + 1 }, (_, i) => i),
    };
  }

  let bestSegs = 3;
  let bestStep = 0;
  let bestTop = Infinity;

  for (const segs of [3, 4]) {
    const rawStep = rawMax / segs;
    const step =
      mode === "duration"
        ? findNiceDurationStep(rawStep)
        : findNiceStep(rawStep, mode === "integer");
    const top = Number((step * segs).toPrecision(12));
    if (top < bestTop - 1e-12) {
      bestTop = top;
      bestStep = step;
      bestSegs = segs;
    }
  }

  const ticks = Array.from({ length: bestSegs + 1 }, (_, i) =>
    Number((bestStep * i).toPrecision(12))
  );
  return { max: bestTop, ticks };
}

export function fmtPct(v: number): string {
  if (v <= 0) return "0%";
  if (v < 0.1) return "<0.1%";
  return `${v.toFixed(1)}%`;
}

export function calcTps(out: number, ms: number): number | null {
  if (!ms || ms <= 0 || !out || out <= 0) return null;
  return (out * 1000) / ms;
}

export function fmtTps(tps: number | null, unit: "full" | "short" | "none" = "full"): string {
  if (tps === null || !Number.isFinite(tps) || tps <= 0) return "—";
  const num = tps.toFixed(1);
  if (unit === "none") return num;
  if (unit === "short") return `${num} t/s`;
  return `${num} tok/s`;
}

export function fmtLatency(ms: number | null): string {
  if (ms === null || !Number.isFinite(ms) || ms <= 0) return "—";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(ms >= 10_000 ? 1 : 2)}s`;
  const m = Math.floor(ms / 60_000);
  const s = Math.round((ms % 60_000) / 1000);
  return `${m}m${s}s`;
}

export function fmtDuration(minutes: number): string {
  const m = Math.round(minutes || 0);
  if (m < 60) return `${m} 分钟`;
  const h = Math.floor(m / 60);
  const rem = m % 60;
  if (h >= 100) return `${h.toLocaleString("en-US")} 小时`;
  return rem > 0 ? `${h} 小时 ${rem} 分` : `${h} 小时`;
}

export function fmtDurationShort(minutes: number): string {
  const m = Math.round(minutes || 0);
  if (m < 60) return `${m}m`;
  const h = (m / 60).toFixed(1);
  return `${h}h`;
}

export function fmtRelative(tsMs: number | null, nowMs: number): string {
  if (!tsMs) return "暂无记录";
  const diff = Math.max(0, Math.floor((nowMs - tsMs) / 1000));
  if (diff < 5) return "刚刚";
  if (diff < 60) return `${diff} 秒前`;
  if (diff < 3600) return `${Math.floor(diff / 60)} 分钟前`;
  if (diff < 86400) return `${Math.floor(diff / 3600)} 小时前`;
  return `${Math.floor(diff / 86400)} 天前`;
}

export function addDaysIso(firstDay: string, offset: number): string {
  const [y, m, d] = firstDay.split("-").map(Number);
  const dt = new Date(y, m - 1, d + offset);
  const mm = String(dt.getMonth() + 1).padStart(2, "0");
  const dd = String(dt.getDate()).padStart(2, "0");
  return `${dt.getFullYear()}-${mm}-${dd}`;
}

export function weekdayFromIso(iso: string): number {
  const [y, m, d] = iso.split("-").map(Number);
  const dow = new Date(y, m - 1, d).getDay();
  return dow === 0 ? 6 : dow - 1; // 0=周一 .. 6=周日
}

export function fmtSessionTime(
  firstDay: string,
  dayIdx: number,
  hour: number,
  minute: number
): string {
  const iso = addDaysIso(firstDay, dayIdx);
  return `${iso.slice(5)} ${String(hour).padStart(2, "0")}:${String(minute).padStart(2, "0")}`;
}

export function shortProject(proj: string): string {
  if (!proj) return "未记录项目";
  const parts = proj.split("/").filter(Boolean);
  if (parts.length <= 2) return proj;
  return parts.slice(-2).join("/");
}

/** 可空数值排序比较：null 无论升降序均固定置底 */
export function compareNullableNum(a: number | null, b: number | null, dir: 1 | -1): number {
  if (a === null && b === null) return 0;
  if (a === null) return 1;
  if (b === null) return -1;
  return (a - b) * dir;
}

export interface DailySeriesPoint {
  iso: string;
  values: Record<string, number>;
  total: number;
}

export interface AggregatedPeriodBin {
  label: string;
  fullLabel: string;
  values: Record<string, number>;
  total: number;
}

/** 按自然周（周一至周日）聚合每日分系列数据 */
export function aggregateDailyToWeekly(
  days: DailySeriesPoint[],
  skipZero = false
): AggregatedPeriodBin[] {
  const wkMap = new Map<string, { full: string; values: Record<string, number>; total: number }>();
  for (const day of days) {
    const monIso = addDaysIso(day.iso, -weekdayFromIso(day.iso));
    const sunIso = addDaysIso(monIso, 6);
    let entry = wkMap.get(monIso);
    if (!entry) {
      entry = {
        full: `周 ${monIso.slice(5)}–${sunIso.slice(5)}`,
        values: {},
        total: 0,
      };
      wkMap.set(monIso, entry);
    }
    for (const [k, v] of Object.entries(day.values)) {
      if (v <= 0) continue;
      entry.values[k] = (entry.values[k] || 0) + v;
    }
    entry.total += day.total;
  }
  return Array.from(wkMap.entries())
    .sort((a, b) => a[0].localeCompare(b[0]))
    .filter(([, item]) => !skipZero || item.total > 0)
    .map(([monIso, item]) => ({
      label: monIso.slice(5),
      fullLabel: item.full,
      values: item.values,
      total: item.total,
    }));
}

/** 按自然月聚合每日分系列数据，跨年时在首月和一月附加年份 */
export function aggregateDailyToMonthly(
  days: DailySeriesPoint[],
  skipZero = false
): AggregatedPeriodBin[] {
  const moMap = new Map<string, { values: Record<string, number>; total: number }>();
  for (const day of days) {
    const ym = day.iso.slice(0, 7);
    let entry = moMap.get(ym);
    if (!entry) {
      entry = { values: {}, total: 0 };
      moMap.set(ym, entry);
    }
    for (const [k, v] of Object.entries(day.values)) {
      if (v <= 0) continue;
      entry.values[k] = (entry.values[k] || 0) + v;
    }
    entry.total += day.total;
  }
  const entries = Array.from(moMap.entries())
    .filter(([, item]) => !skipZero || item.total > 0)
    .sort((a, b) => a[0].localeCompare(b[0]));
  const spansMultiYear =
    entries.length > 1 && entries[0][0].slice(0, 4) !== entries[entries.length - 1][0].slice(0, 4);
  return entries.map(([ym, item]) => {
    const m = Number(ym.slice(5, 7));
    const label =
      spansMultiYear && (m === 1 || ym === entries[0][0])
        ? `${ym.slice(2, 4)}/${ym.slice(5, 7)}`
        : `${m}月`;
    return { label, fullLabel: ym, values: item.values, total: item.total };
  });
}

/** 计算堆叠图当前生效的系列筛选集合；null 表示显示全部系列 */
export function resolveActiveSeriesKeys(
  selected: string[],
  availableKeys: string[]
): Set<string> | null {
  if (availableKeys.length <= 1 || selected.length === 0) return null;
  const availableSet = new Set(availableKeys);
  const kept = selected.filter((k) => availableSet.has(k));
  if (kept.length === 0 || kept.length >= availableKeys.length) return null;
  return new Set(kept);
}

/** 切换堆叠图图例多选状态：普通点击加入或移出组合，excludeMode 在全显态下反向排除该项 */
export function toggleSeriesSelection(
  selected: string[],
  availableKeys: string[],
  key: string,
  excludeMode = false
): string[] {
  if (availableKeys.length <= 1 || !availableKeys.includes(key)) return [];
  const active = resolveActiveSeriesKeys(selected, availableKeys);
  if (!active) {
    return excludeMode ? availableKeys.filter((k) => k !== key) : [key];
  }
  const next = active.has(key)
    ? availableKeys.filter((k) => active.has(k) && k !== key)
    : availableKeys.filter((k) => active.has(k) || k === key);
  if (next.length === 0 || next.length >= availableKeys.length) return [];
  return next;
}

export const ALL_PLATFORMS: PlatformId[] = [
  "antigravity",
  "claude",
  "codex",
  "dsh",
  "grok",
  "kimi",
  "minimax",
  "zcode",
];

/** 按规范字母顺序解析当前已启用平台列表，缺省或为空时回退全启用 */
export function resolveEnabledPlatforms(enabled?: PlatformId[]): PlatformId[] {
  if (!enabled || enabled.length === 0) return ALL_PLATFORMS;
  const set = new Set(enabled);
  const filtered = ALL_PLATFORMS.filter((p) => set.has(p));
  return filtered.length > 0 ? filtered : ALL_PLATFORMS;
}

export const PLATFORM_META: Record<
  PlatformId,
  { name: string; navName: string; short: string; cssVar: string }
> = {
  antigravity: {
    name: "Antigravity",
    navName: "Antigravity",
    short: "Antigravity",
    cssVar: "var(--ag)",
  },
  claude: {
    name: "Claude Code",
    navName: "Claude Code",
    short: "Claude",
    cssVar: "var(--cl)",
  },
  codex: {
    name: "Codex",
    navName: "Codex",
    short: "Codex",
    cssVar: "var(--cx)",
  },
  dsh: {
    name: "DeepSeek Harness",
    navName: "DeepSeek",
    short: "DeepSeek",
    cssVar: "var(--dsh)",
  },
  grok: {
    name: "Grok Build",
    navName: "Grok Build",
    short: "Grok",
    cssVar: "var(--gk)",
  },
  kimi: {
    name: "Kimi Code",
    navName: "Kimi Code",
    short: "Kimi",
    cssVar: "var(--km)",
  },
  minimax: {
    name: "MiniMax Code",
    navName: "MiniMax Code",
    short: "MiniMax",
    cssVar: "var(--mm)",
  },
  zcode: {
    name: "Zcode",
    navName: "Zcode",
    short: "Zcode",
    cssVar: "var(--zc)",
  },
};

export const WEEKDAY_LABELS = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];

const FAMILY_SHADE_VARS: Record<PlatformId, string[]> = {
  antigravity: ["var(--ag-1)", "var(--ag-2)", "var(--ag-3)", "var(--ag-4)", "var(--ag-5)"],
  claude: ["var(--cl-1)", "var(--cl-2)", "var(--cl-3)", "var(--cl-4)", "var(--cl-5)"],
  codex: ["var(--cx-1)", "var(--cx-2)", "var(--cx-3)", "var(--cx-4)", "var(--cx-5)"],
  dsh: ["var(--dsh-1)", "var(--dsh-2)", "var(--dsh-3)", "var(--dsh-4)", "var(--dsh-5)"],
  grok: ["var(--gk-1)", "var(--gk-2)", "var(--gk-3)", "var(--gk-4)", "var(--gk-5)"],
  kimi: ["var(--km-1)", "var(--km-2)", "var(--km-3)", "var(--km-4)", "var(--km-5)"],
  minimax: ["var(--mm-1)", "var(--mm-2)", "var(--mm-3)", "var(--mm-4)", "var(--mm-5)"],
  zcode: ["var(--zc-1)", "var(--zc-2)", "var(--zc-3)", "var(--zc-4)", "var(--zc-5)"],
};

/** 依据模型名称识别其所属模型家族，无法识别时回退到所在平台 */
export function detectModelFamily(modelName: string, fallback: PlatformId): PlatformId {
  const m = (modelName || "").toLowerCase();
  if (m.includes("gemini") || m.includes("imagen") || m.includes("veo")) return "antigravity";
  if (
    m.includes("claude") ||
    m.includes("opus") ||
    m.includes("sonnet") ||
    m.includes("haiku") ||
    m.includes("fable")
  ) {
    return "claude";
  }
  if (m.includes("deepseek")) return "dsh";
  if (m.includes("grok")) return "grok";
  if (
    m.includes("kimi") ||
    m.includes("moonshot") ||
    /(^|[\s/_-])k[23](\.\d+)?($|[\s/_-])/.test(m)
  ) {
    return "kimi";
  }
  if (m.includes("minimax") || m.includes("abab")) return "minimax";
  if (m.includes("glm") || m.includes("chatglm") || m.includes("zhipu")) return "zcode";
  if (
    m.includes("gpt") ||
    m.includes("codex") ||
    /(^|[\s/_-])o[134]($|[\s/_.-])/.test(m) ||
    m.includes("openai")
  ) {
    return "codex";
  }
  return fallback;
}

/** 计算平台网格每行列数：每行最多 5 列，超过 5 个按最少行数均分 */
export function platformGridCols(count: number): number {
  if (count <= 1) return 1;
  return Math.ceil(count / Math.ceil(count / 5));
}

/** 按同家族内的模型数量自适应抽取阶度（模型少时拉开阶差，模型多时平滑过渡） */
export function pickFamilyShade(
  family: PlatformId,
  indexInFamily: number,
  familyTotal: number
): string {
  const shades = FAMILY_SHADE_VARS[family];
  const slots =
    familyTotal <= 1
      ? [0]
      : familyTotal === 2
        ? [0, 2]
        : familyTotal === 3
          ? [0, 1, 3]
          : familyTotal === 4
            ? [0, 1, 2, 4]
            : [0, 1, 2, 3, 4];
  const slotIdx = slots[Math.min(indexInFamily, slots.length - 1)];
  return shades[slotIdx];
}

export type TokenBreakdownRole = "output" | "input" | "cache_read";

const NEUTRAL_ROLE_SHADES: Record<TokenBreakdownRole, string> = {
  output: "var(--neu-1)",
  input: "var(--neu-2)",
  cache_read: "var(--neu-4)",
};

const ROLE_SHADE_INDEX: Record<TokenBreakdownRole, number> = {
  output: 0,
  input: 1,
  cache_read: 3,
};

/** 按 Token 单价层级映射同色系阶度（输出最深、未缓存输入居中、缓存读最轻柔） */
export function pickTokenRoleShade(
  platform: PlatformId | "neutral",
  role: TokenBreakdownRole
): string {
  if (platform === "neutral") return NEUTRAL_ROLE_SHADES[role];
  return FAMILY_SHADE_VARS[platform][ROLE_SHADE_INDEX[role]];
}
