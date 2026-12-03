import { PlatformId } from "../types";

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

export function fmtUSDCompact(v: number): string {
  if (v >= 1000) return "$" + (v / 1000).toFixed(v >= 10000 ? 1 : 2) + "k";
  if (v >= 100) return "$" + Math.round(v);
  if (v >= 1) return "$" + v.toFixed(1);
  if (v > 0) return "$" + v.toFixed(2);
  return "$0";
}

export function fmtUSD0(v: number): string {
  return "$" + Math.round(v || 0).toLocaleString("en-US");
}

export function fmtTok(v: number): string {
  if (v >= 1e9) return (v / 1e9).toFixed(2) + "B";
  if (v >= 1e6) return (v / 1e6).toFixed(1) + "M";
  if (v >= 1e3) return (v / 1e3).toFixed(1) + "K";
  return fmtInt(v);
}

export function fmtDuration(minutes: number): string {
  const m = Math.round(minutes || 0);
  if (m < 60) return `${m} 分钟`;
  const h = Math.floor(m / 60);
  const rem = m % 60;
  if (h >= 100) return `${h.toLocaleString("en-US")} 小时`;
  return rem > 0 ? `${h}h ${rem}m` : `${h} 小时`;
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

export function shortProject(proj: string): string {
  if (!proj) return "未记录";
  const parts = proj.split("/").filter(Boolean);
  if (parts.length <= 2) return proj;
  return parts.slice(-2).join("/");
}

export const ALL_PLATFORMS: PlatformId[] = [
  "antigravity",
  "codex",
  "claude",
  "zcode",
  "dsh",
];

export const PLATFORM_META: Record<
  PlatformId,
  { name: string; navName: string; short: string; cssVar: string; colorLight: string; colorDark: string }
> = {
  antigravity: {
    name: "Antigravity",
    navName: "Antigravity",
    short: "AG",
    cssVar: "var(--ag)",
    colorLight: "#6D62B3",
    colorDark: "#9F8ED6",
  },
  codex: {
    name: "Codex",
    navName: "Codex",
    short: "CX",
    cssVar: "var(--cx)",
    colorLight: "#3A7E6C",
    colorDark: "#68B39D",
  },
  claude: {
    name: "Claude Code",
    navName: "Claude Code",
    short: "CL",
    cssVar: "var(--cl)",
    colorLight: "#B56542",
    colorDark: "#CC8563",
  },
  zcode: {
    name: "Zcode",
    navName: "Zcode",
    short: "ZC",
    cssVar: "var(--zc)",
    colorLight: "#4E5563",
    colorDark: "#A2ACB9",
  },
  dsh: {
    name: "DeepSeek Harness",
    navName: "DeepSeek",
    short: "DSH",
    cssVar: "var(--dsh)",
    colorLight: "#3D699E",
    colorDark: "#6894C9",
  },
};

export const WEEKDAY_LABELS = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];

const FAMILY_SHADE_VARS: Record<PlatformId, string[]> = {
  antigravity: ["var(--ag-1)", "var(--ag-2)", "var(--ag-3)", "var(--ag-4)", "var(--ag-5)"],
  codex: ["var(--cx-1)", "var(--cx-2)", "var(--cx-3)", "var(--cx-4)", "var(--cx-5)"],
  claude: ["var(--cl-1)", "var(--cl-2)", "var(--cl-3)", "var(--cl-4)", "var(--cl-5)"],
  zcode: ["var(--zc-1)", "var(--zc-2)", "var(--zc-3)", "var(--zc-4)", "var(--zc-5)"],
  dsh: ["var(--dsh-1)", "var(--dsh-2)", "var(--dsh-3)", "var(--dsh-4)", "var(--dsh-5)"],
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

/** 按同家族内的模型数量自适应抽取阶度（模型少时拉开阶差，模型多时平滑过渡） */
export function pickFamilyShade(family: PlatformId, indexInFamily: number, familyTotal: number): string {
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
