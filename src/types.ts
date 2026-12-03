export interface GeminiRate {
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
  gemini: Record<string, GeminiRate>;
  openai: Record<string, OpenAiRate>;
  claude: Record<string, ClaudeRate>;
  zcode: Record<string, GeminiRate>;
  deepseek: Record<string, GeminiRate>;
}

export interface AppPreferences {
  tray_mode: "today" | "cur_week" | "icon_only" | string;
  monthly_plan_usd: number;
  cycle_start_weekday: number;
}

export type PlatformId = "antigravity" | "codex" | "claude" | "zcode" | "dsh";
export type RangeKey = "all" | "d90" | "d30" | "week" | "cur_week" | "today";

export interface PlatformCostMap {
  antigravity: number;
  codex: number;
  claude: number;
  zcode: number;
  dsh: number;
}

export interface PlatformTokenMap {
  antigravity: number;
  codex: number;
  claude: number;
  zcode: number;
  dsh: number;
}

export interface RollingSlot {
  label: string;
  full_label: string;
  ag_cost: number;
  cx_cost: number;
  cl_cost: number;
  zc_cost: number;
  dsh_cost: number;
  ag_n: number;
  cx_n: number;
  cl_n: number;
  zc_n: number;
  dsh_n: number;
  ag_tok: number;
  cx_tok: number;
  cl_tok: number;
  zc_tok: number;
  dsh_tok: number;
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
  today_by_platform: PlatformCostMap;
  today_tokens_by_platform: PlatformTokenMap;
  today_requests_by_platform: PlatformTokenMap;
  cur_week_cost: number;
  cur_week_tokens: number;
  cur_week_by_platform: PlatformCostMap;
  cur_week_tokens_by_platform: PlatformTokenMap;
  last_event_ts_ms: number | null;
  last_event_platform: string | null;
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
  codex: PlatformDayBucket;
  claude: PlatformDayBucket;
  zcode: PlatformDayBucket;
  dsh: PlatformDayBucket;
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
  ci: number;
  ccr: number;
  ccw: number;
  co: number;
}

export interface RangeCountMap {
  today: number;
  cur_week: number;
  week: number;
  d30: number;
  d90: number;
  all: number;
}

export interface SummaryMeta {
  ag_skipped_zero: number;
  ag_unpriced: Record<string, number>;
  cx_auto_review: number;
  cx_zst_files: number;
  cx_unpriced: Record<string, number>;
  cl_unpriced: Record<string, number>;
  zc_unpriced: Record<string, number>;
  dsh_unpriced: Record<string, number>;
  dsh_zst_files: number;
  ag_cur_week_cost: number;
  cx_cur_week_cost: number;
  cl_full_weeks_avg: number;
  cx_full_weeks_avg: number;
}

export interface SummaryData {
  days: number;
  range_start: string;
  range_end: string;
  d90_start: string;
  d30_start: string;
  week_start: string;
  cur_week_start: string;
  today_date: string;
  meta: SummaryMeta;
  sessions: Record<PlatformId, RangeCountMap>;
  daily: SummaryDailyRow[];
  models: Record<RangeKey, SummaryModelRow[]>;
}

export interface AgSessionRow {
  proj_idx: number;
  day_idx: number;
  hour: number;
  minute: number;
  prompts: number;
  active_min: number;
  calls: number;
  tools: number;
  errors: number;
  in: number;
  cr: number;
  out: number;
  cost: number;
  top_model_idx: number;
  top_think_idx: number;
  title: string;
}

export interface AntigravityDetail {
  first_day: string;
  today: string;
  day_count: number;
  idle_gap_minutes: number;
  db_files: number;
  skipped_zero: number;
  unpriced: Record<string, number>;
  projects: string[];
  models: string[];
  thinkings: string[];
  tools: [string, string][];
  // [dayIdx, hour, projIdx, modelIdx, thinkIdx, n, in, cr, out, cost, ci, ccr, co, cacheSaved]
  usage: [number, number, number, number, number, number, number, number, number, number, number, number, number, number][];
  prompts: [number, number, number, number][];
  active: [number, number, number, number][];
  tool_calls: [number, number, number, number][];
  events: [number, number, number][];
  session_days: [number, number][];
  sessions: AgSessionRow[];
}

export interface CodexSessionRow {
  proj_idx: number;
  day_idx: number;
  hour: number;
  entry_idx: number;
  prompts: number;
  active_min: number;
  reqs: number;
  tools: number;
  in: number;
  cr: number;
  cw: number;
  out: number;
  reason: number;
  cost: number;
  long_ctx: number;
  top_model_idx: number;
  title: string;
}

export interface CodexDetail {
  first_day: string;
  today: string;
  day_count: number;
  idle_gap_minutes: number;
  files_scanned: number;
  zst_files: number;
  unpriced: Record<string, number>;
  projects: string[];
  models: string[];
  efforts: string[];
  tools: [string, string][];
  entries: string[];
  // [dayIdx, hour, projIdx, modelIdx, effIdx, n, in, cr, cw, out, reason, cost, ci, ccr, ccw, co, longCnt, cacheSaved]
  usage: [number, number, number, number, number, number, number, number, number, number, number, number, number, number, number, number, number, number][];
  prompts: [number, number, number, number, number][];
  active: [number, number, number, number][];
  tool_calls: [number, number, number, number][];
  events: [number, number, number, number, number][];
  session_days: [number, number][];
  sessions: CodexSessionRow[];
}

export interface ClaudeSessionRow {
  proj_idx: number;
  day_idx: number;
  hour: number;
  prompts: number;
  active_min: number;
  reqs: number;
  in: number;
  cw_5m: number;
  cw_1h: number;
  cr: number;
  out: number;
  cost: number;
  title: string;
}

export interface ClaudeDetail {
  first_day: string;
  today: string;
  day_count: number;
  idle_gap_minutes: number;
  unpriced: Record<string, number>;
  projects: string[];
  models: string[];
  model_ids: string[];
  tools: [string, string][];
  entries: string[];
  efforts: string[];
  prompts: [number, number, number, number, number][];
  active: [number, number, number, number][];
  // [dayIdx, hour, projIdx, modelIdx, n, in, cw5m, cw1h, cr, out, cost, ci, ccr, ccw, co, cacheSaved]
  usage: [number, number, number, number, number, number, number, number, number, number, number, number, number, number, number, number][];
  lines: [number, number, number, number, number][];
  tool_calls: [number, number, number, number][];
  effort_calls: [number, number, number, number][];
  session_days: [number, number][];
  events: [number, number, number, number, number, number][];
  sessions: ClaudeSessionRow[];
}

export interface ZcodeSessionRow {
  proj_idx: number;
  day_idx: number;
  hour: number;
  prompts: number;
  active_min: number;
  reqs: number;
  tools: number;
  in: number;
  cr: number;
  cw: number;
  out: number;
  reason: number;
  cost: number;
  top_model_idx: number;
  title: string;
}

export interface ZcodeDetail {
  first_day: string;
  today: string;
  day_count: number;
  idle_gap_minutes: number;
  unpriced: Record<string, number>;
  projects: string[];
  models: string[];
  modes: string[];
  tools: [string, string][];
  // [dayIdx, hour, projIdx, modelIdx, modeIdx, n, in, cr, cw, out, reason, cost, ci, ccr, ccw, co, cacheSaved]
  usage: [number, number, number, number, number, number, number, number, number, number, number, number, number, number, number, number, number][];
  prompts: [number, number, number, number][];
  active: [number, number, number, number][];
  tool_calls: [number, number, number, number][];
  session_days: [number, number][];
  sessions: ZcodeSessionRow[];
}

export interface DshSessionRow {
  proj_idx: number;
  day_idx: number;
  hour: number;
  prompts: number;
  active_min: number;
  reqs: number;
  tools: number;
  in: number;
  cr: number;
  cw: number;
  out: number;
  cost: number;
  top_model_idx: number;
  top_prov_idx: number;
  title: string;
}

export interface DshDetail {
  first_day: string;
  today: string;
  day_count: number;
  idle_gap_minutes: number;
  files_scanned: number;
  unpriced: Record<string, number>;
  projects: string[];
  models: string[];
  providers: string[];
  tools: [string, string][];
  // [dayIdx, hour, projIdx, modelIdx, provIdx, n, in, cr, cw, out, cost, ci, ccr, ccw, co, cacheSaved]
  usage: [number, number, number, number, number, number, number, number, number, number, number, number, number, number, number, number][];
  prompts: [number, number, number, number][];
  active: [number, number, number, number][];
  tool_calls: [number, number, number, number][];
  events: [number, number, number, number, number][];
  session_days: [number, number][];
  sessions: DshSessionRow[];
}

export interface DashboardSnapshot {
  generated_at: string;
  generated_ts_ms: number;
  scan_duration_ms: number;
  utc_offset: string;
  changed_platforms: string[];
  pricing: PricingTable;
  preferences: AppPreferences;
  live: LiveTelemetry;
  summary: SummaryData;
  antigravity: AntigravityDetail;
  codex: CodexDetail;
  claude: ClaudeDetail;
  zcode: ZcodeDetail;
  dsh: DshDetail;
}
