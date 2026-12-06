export interface StandardRate {
  input: number;
  cache_read: number;
  output: number;
}

export interface OpenAiRate {
  input: number;
  cache_read: number;
  output: number;
  long_ctx: number;
}

export interface ClaudeRate {
  display: string;
  input: number;
  cache_write_5m: number;
  cache_write_1h: number;
  cache_read: number;
  output: number;
}

export interface PricingTable {
  checked_on: string;
  gemini: Record<string, StandardRate>;
  openai: Record<string, OpenAiRate>;
  claude: Record<string, ClaudeRate>;
  zcode: Record<string, StandardRate>;
  deepseek: Record<string, StandardRate>;
  kimi: Record<string, StandardRate>;
  minimax: Record<string, StandardRate>;
}

export type TrayMode = "today" | "icon_only";

export interface AppPreferences {
  tray_mode: TrayMode;
  enabled_platforms: PlatformId[];
}

/** 只提交改动的偏好字段，由后端在持锁状态下合并 */
export type PreferencesPatch = Partial<AppPreferences>;

export type PlatformId = "antigravity" | "claude" | "codex" | "dsh" | "kimi" | "minimax" | "zcode";
export type PlatformFilter = "all" | PlatformId;
export type RangeKey = "all" | "d90" | "d30" | "week" | "today";
export type PlatformMap<T> = Record<PlatformId, T>;

export interface RollingSlot {
  label: string;
  full_label: string;
  cost: PlatformMap<number>;
  n: PlatformMap<number>;
  tok: PlatformMap<number>;
}

export interface LiveEventItem {
  ts_ms: number;
  time_label: string;
  platform: PlatformId;
  model: string;
  effort: string;
  project: string;
  session_title: string;
  input: number;
  cache_read: number;
  cache_write: number;
  output: number;
  cost: number;
  e2e_ms: number | null;
  tps: number | null;
  decode_tps: number | null;
  ttft_ms: number | null;
}

export interface LiveSessionItem {
  platform: PlatformId;
  session_id: string;
  project: string;
  title: string;
  model: string;
  last_ts_ms: number;
  calls: number;
  cost: number;
  tokens: number;
}

export interface LiveTelemetry {
  today_date: string;
  today_cost: number;
  today_requests: number;
  today_tokens: number;
  today_by_platform: PlatformMap<number>;
  today_tokens_by_platform: PlatformMap<number>;
  today_requests_by_platform: PlatformMap<number>;
  last_event_ts_ms: number | null;
  rolling_24h: RollingSlot[];
  recent_events: LiveEventItem[];
  active_sessions: LiveSessionItem[];
}

export interface PlatformDayBucket {
  n: number;
  in: number;
  cr: number;
  cw: number;
  out: number;
  cost: number;
  ci: number;
  ccr: number;
  ccw: number;
  co: number;
}

export interface SummaryDailyRow {
  d: string;
  antigravity: PlatformDayBucket;
  claude: PlatformDayBucket;
  codex: PlatformDayBucket;
  dsh: PlatformDayBucket;
  kimi: PlatformDayBucket;
  minimax: PlatformDayBucket;
  zcode: PlatformDayBucket;
}

export interface SummaryModelRow {
  platform: PlatformId;
  model: string;
  sessions: number;
  n: number;
  in: number;
  cr: number;
  cw: number;
  out: number;
  cost: number;
  tps_out: number;
  tps_ms: number;
  dec_out: number;
  dec_ms: number;
  ttft_ms: number;
  ttft_n: number;
}

export interface RangeCountMap {
  today: number;
  week: number;
  d30: number;
  d90: number;
  all: number;
}

export interface SummaryData {
  days: number;
  range_start: string;
  range_end: string;
  d90_start: string;
  d30_start: string;
  week_start: string;
  today_date: string;
  unpriced: PlatformMap<Record<string, number>>;
  sessions: Record<PlatformId, RangeCountMap>;
  daily: SummaryDailyRow[];
  models: Record<RangeKey, SummaryModelRow[]>;
}

export interface BaseSessionRow {
  id: string;
  proj_idx: number;
  day_idx: number;
  hour: number;
  minute: number;
  prompts: number;
  active_min: number;
  cost: number;
  title: string;
}

export interface AgSessionRow extends BaseSessionRow {
  calls: number;
  tools: number;
  in: number;
  cr: number;
  out: number;
  top_model_idx: number;
  top_think_idx: number;
}

export type AgUsageRow = readonly [
  dayIdx: number,
  hour: number,
  projIdx: number,
  modelIdx: number,
  thinkIdx: number,
  n: number,
  inp: number,
  cr: number,
  out: number,
  cost: number,
  ci: number,
  ccr: number,
  co: number,
  cacheSaved: number,
  tpsOut: number,
  tpsMs: number,
  decOut: number,
  decMs: number,
  ttftMs: number,
  ttftN: number,
];

export interface AntigravityDetail {
  first_day: string;
  today: string;
  day_count: number;
  projects: string[];
  models: string[];
  thinkings: string[];
  tools: [string, string][];
  usage: AgUsageRow[];
  prompts: [dayIdx: number, hour: number, projIdx: number, cnt: number][];
  active: [dayIdx: number, hour: number, projIdx: number, mins: number][];
  tool_calls: [dayIdx: number, projIdx: number, toolIdx: number, cnt: number][];
  events: [dayIdx: number, errors: number, checkpoints: number][];
  session_days: [dayIdx: number, sessIdx: number][];
  sessions: AgSessionRow[];
}

export interface CodexSessionRow extends BaseSessionRow {
  entry_idx: number;
  reqs: number;
  tools: number;
  in: number;
  cr: number;
  cw: number;
  out: number;
  top_model_idx: number;
}

export type CodexUsageRow = readonly [
  dayIdx: number,
  hour: number,
  projIdx: number,
  modelIdx: number,
  effIdx: number,
  n: number,
  inp: number,
  cr: number,
  cw: number,
  out: number,
  reason: number,
  cost: number,
  ci: number,
  ccr: number,
  ccw: number,
  co: number,
  cacheSaved: number,
  tpsOut: number,
  tpsMs: number,
];

export interface CodexDetail {
  first_day: string;
  today: string;
  day_count: number;
  projects: string[];
  models: string[];
  efforts: string[];
  tools: [string, string][];
  entries: string[];
  usage: CodexUsageRow[];
  prompts: [dayIdx: number, hour: number, projIdx: number, entryIdx: number, cnt: number][];
  active: [dayIdx: number, hour: number, projIdx: number, mins: number][];
  tool_calls: [dayIdx: number, projIdx: number, toolIdx: number, cnt: number][];
  events: [
    dayIdx: number,
    autoReview: number,
    compactions: number,
    aborts: number,
    longCtx: number,
  ][];
  session_days: [dayIdx: number, sessIdx: number][];
  sessions: CodexSessionRow[];
}

export interface ClaudeSessionRow extends BaseSessionRow {
  reqs: number;
  in: number;
  cw_5m: number;
  cw_1h: number;
  cr: number;
  out: number;
}

export type ClaudeUsageRow = readonly [
  dayIdx: number,
  hour: number,
  projIdx: number,
  modelIdx: number,
  n: number,
  inp: number,
  cw5m: number,
  cw1h: number,
  cr: number,
  out: number,
  cost: number,
  ci: number,
  ccr: number,
  ccw: number,
  co: number,
  cacheSaved: number,
  tpsOut: number,
  tpsMs: number,
];

export interface ClaudeDetail {
  first_day: string;
  today: string;
  day_count: number;
  projects: string[];
  models: string[];
  tools: [string, string][];
  entries: string[];
  efforts: string[];
  prompts: [dayIdx: number, hour: number, projIdx: number, entryIdx: number, cnt: number][];
  active: [dayIdx: number, hour: number, projIdx: number, mins: number][];
  usage: ClaudeUsageRow[];
  lines: [dayIdx: number, hour: number, projIdx: number, added: number, removed: number][];
  tool_calls: [dayIdx: number, projIdx: number, toolIdx: number, cnt: number][];
  effort_calls: [dayIdx: number, modelIdx: number, effIdx: number, cnt: number][];
  session_days: [dayIdx: number, sessIdx: number][];
  events: [
    dayIdx: number,
    interrupts: number,
    apiErrors: number,
    compactions: number,
    refusals: number,
    images: number,
  ][];
  sessions: ClaudeSessionRow[];
}

export interface ZcodeSessionRow extends BaseSessionRow {
  reqs: number;
  tools: number;
  in: number;
  cr: number;
  cw: number;
  out: number;
  top_model_idx: number;
}

export type ZcodeUsageRow = readonly [
  dayIdx: number,
  hour: number,
  projIdx: number,
  modelIdx: number,
  modeIdx: number,
  n: number,
  inp: number,
  cr: number,
  cw: number,
  out: number,
  reason: number,
  cost: number,
  ci: number,
  ccr: number,
  ccw: number,
  co: number,
  cacheSaved: number,
  tpsOut: number,
  tpsMs: number,
];

export interface ZcodeDetail {
  first_day: string;
  today: string;
  day_count: number;
  projects: string[];
  models: string[];
  modes: string[];
  tools: [string, string][];
  usage: ZcodeUsageRow[];
  prompts: [dayIdx: number, hour: number, projIdx: number, cnt: number][];
  active: [dayIdx: number, hour: number, projIdx: number, mins: number][];
  tool_calls: [dayIdx: number, projIdx: number, toolIdx: number, cnt: number][];
  session_days: [dayIdx: number, sessIdx: number][];
  sessions: ZcodeSessionRow[];
}

export interface DshSessionRow extends BaseSessionRow {
  reqs: number;
  tools: number;
  in: number;
  cr: number;
  cw: number;
  out: number;
  top_model_idx: number;
  top_prov_idx: number;
}

export type DshUsageRow = readonly [
  dayIdx: number,
  hour: number,
  projIdx: number,
  modelIdx: number,
  provIdx: number,
  n: number,
  inp: number,
  cr: number,
  cw: number,
  out: number,
  cost: number,
  ci: number,
  ccr: number,
  ccw: number,
  co: number,
  cacheSaved: number,
  tpsOut: number,
  tpsMs: number,
  decOut: number,
  decMs: number,
  ttftMs: number,
  ttftN: number,
];

export interface DshDetail {
  first_day: string;
  today: string;
  day_count: number;
  projects: string[];
  models: string[];
  providers: string[];
  tools: [string, string][];
  usage: DshUsageRow[];
  prompts: [dayIdx: number, hour: number, projIdx: number, cnt: number][];
  active: [dayIdx: number, hour: number, projIdx: number, mins: number][];
  tool_calls: [dayIdx: number, projIdx: number, toolIdx: number, cnt: number][];
  events: [dayIdx: number, retries: number, compactions: number, aborts: number, errors: number][];
  session_days: [dayIdx: number, sessIdx: number][];
  sessions: DshSessionRow[];
}

export interface MinimaxSessionRow extends BaseSessionRow {
  reqs: number;
  tools: number;
  in: number;
  cr: number;
  cw: number;
  out: number;
  top_model_idx: number;
  top_think_idx: number;
}

export type MinimaxUsageRow = readonly [
  dayIdx: number,
  hour: number,
  projIdx: number,
  modelIdx: number,
  thinkIdx: number,
  n: number,
  inp: number,
  cr: number,
  cw: number,
  out: number,
  cost: number,
  ci: number,
  ccr: number,
  ccw: number,
  co: number,
  cacheSaved: number,
  tpsOut: number,
  tpsMs: number,
  decOut: number,
  decMs: number,
  ttftMs: number,
  ttftN: number,
];

export interface MinimaxDetail {
  first_day: string;
  today: string;
  day_count: number;
  projects: string[];
  models: string[];
  thinkings: string[];
  tools: [string, string][];
  usage: MinimaxUsageRow[];
  prompts: [dayIdx: number, hour: number, projIdx: number, cnt: number][];
  active: [dayIdx: number, hour: number, projIdx: number, mins: number][];
  tool_calls: [dayIdx: number, projIdx: number, toolIdx: number, cnt: number][];
  events: [dayIdx: number, compactions: number, aborts: number, errors: number][];
  session_days: [dayIdx: number, sessIdx: number][];
  sessions: MinimaxSessionRow[];
}

export interface KimiSessionRow extends BaseSessionRow {
  reqs: number;
  tools: number;
  in: number;
  cr: number;
  cw: number;
  out: number;
  top_model_idx: number;
  top_think_idx: number;
}

export type KimiUsageRow = readonly [
  dayIdx: number,
  hour: number,
  projIdx: number,
  modelIdx: number,
  thinkIdx: number,
  n: number,
  inp: number,
  cr: number,
  cw: number,
  out: number,
  cost: number,
  ci: number,
  ccr: number,
  ccw: number,
  co: number,
  cacheSaved: number,
  tpsOut: number,
  tpsMs: number,
  decOut: number,
  decMs: number,
  ttftMs: number,
  ttftN: number,
];

export interface KimiDetail {
  first_day: string;
  today: string;
  day_count: number;
  projects: string[];
  models: string[];
  thinkings: string[];
  tools: [string, string][];
  usage: KimiUsageRow[];
  prompts: [dayIdx: number, hour: number, projIdx: number, cnt: number][];
  active: [dayIdx: number, hour: number, projIdx: number, mins: number][];
  tool_calls: [dayIdx: number, projIdx: number, toolIdx: number, cnt: number][];
  events: [dayIdx: number, compactions: number, aborts: number, errors: number][];
  session_days: [dayIdx: number, sessIdx: number][];
  sessions: KimiSessionRow[];
}

export interface DashboardSnapshot {
  revision: number;
  generated_at: string;
  pricing: PricingTable;
  preferences: AppPreferences;
  live: LiveTelemetry;
  summary: SummaryData;
  antigravity: AntigravityDetail;
  claude: ClaudeDetail;
  codex: CodexDetail;
  dsh: DshDetail;
  kimi: KimiDetail;
  minimax: MinimaxDetail;
  zcode: ZcodeDetail;
}
