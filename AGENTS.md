# TokenBar 仓库开发约定

本项目为 Tauri v2 + Rust 后端与 React 19 + TypeScript + Vite 前端的 macOS 本地 AI 用量监测桌面应用。术语定义见 `GLOSSARY.md`。

## 前后端数据契约

- `src-tauri/src/models.rs` 与 `src/types.ts` 必须严格保持字段名、类型和顺序一致。
- 各平台 `*UsageRow` 为紧凑有序元组（18 至 22 维），序列化为 JSON 数组。增删字段或调整列位时，必须同步更新以下四处：
  1. 对应采集器（`src-tauri/src/collectors/<platform>.rs`）中的构造代码；Grok Build、Kimi Code 与 MiniMax Code 共用的 `ThinkingUsageRow` 在 `collectors/thinking_agent.rs` 中构造。
  2. `src-tauri/src/models.rs` 中的元组定义及具名访问器方法（`total_tokens()`、`tps_sample()`、`reqs()`）。
  3. `src/types.ts` 中的具名 readonly 元组定义。
  4. `src/views/<Platform>View.tsx` 中的解构下标；Grok Build、Kimi Code 与 MiniMax Code 为 `src/views/ThinkingAgentView.tsx`。
- 不向 IPC 快照添加前端未消费的冗余字段；需要展示的新指标随需求同步接入前后端。

## Rust 后端关键不变量

- **采集器共享逻辑**：文件签名（含 `SqliteFileSig`）、家目录路径、目录列举（`list_files` / `read_dir_entries`）、文本与 zstd 读取（`read_text_if_exists` / 流式逐行读取 `read_text_lines`）、SQLite 只读打开、活跃时长（`IDLE_GAP_SECS = 600`）、本地时间换算（`LocalClock`）、字符串驻留（`StrPool`）、去重键哈希（`key128` / `Key128` / `OptKey128`）、空闲内存页归还（`release_unused_memory`）、项目根路径解析、排序索引构建、平票稳定选取（`top_key_stable`）、空标题 12 字符回退、延迟有效性判定与 `round1/2/4` 统一位于 `src-tauri/src/collectors/common.rs`，不要在单个采集器内重新复制。
- **家目录注入与测试**：家目录由 `UsageEngine`（`with_config` 的 `home`）经 `sync_and_aggregate` 的 `home` 参数传给采集器，采集器内不得直接调用 `home_dir()`。解析器测试放在各采集器模块内；引擎级测试在 `collectors/engine_tests.rs`，用隔离的夹具家目录校验各平台口径一致（`assert_snapshot_consistent`），新增平台或改动口径时同步补充夹具。
- **各平台数据口径一致**：
  - 所有采集器构造 `collectors::UnifiedEvent` 并经 `PlatformSummaryBuilder` 流式折叠为单平台 `PlatformSummary`（不常驻全量历史事件列表）。请求数一律累加 `UnifiedEvent::requests`（`AgentRequest::requests`），不得按事件条数计数：Grok Build 只按轮次记录用量，一个事件可包含多次请求。
  - Grok Build、Kimi Code 与 MiniMax Code 的采集器只负责解析为 `thinking_agent::AgentRecords`，聚合统一由 `thinking_agent::aggregate` 完成，平台差异（计价函数、工具分类、回退项目名）通过 `ThinkingAgentSpec` 传入。
  - Grok Build 子代理会话（`session_kind` 为 `subagent`、`subagent_resume`、`subagent_fork`）的用量已计入父会话的 `usage.json`，只采集其工具调用与运行事件并归属至父会话，不得再计入请求与 Token；`summary.json` / `usage.json` 写入半截导致解析失败时必须按瞬态失败保留旧缓存。
  - Codex 自动安全审查子线程（`thread_source == "guardian_review"` 或模型 `codex-auto-review`）由 OpenAI 免费提供且不扣额度，不计入 Token、请求、模型账单、会话数与实时流水，仅在 `CodexDetail::events` 中记录触发次数。
  - 项目排名统一按总 Token 降序。
  - `first_day` 必须同时覆盖 `usage`、`prompts`、`tools` 与 `events` 事件日期。
  - 所有出现在会话、提问、活跃时长或工具记录中的项目必须进入 `proj_score`，不得静默回退到索引 `0`。
  - 所有 `*SessionRow` 必须携带稳定的 `id` 与精确到分的 `minute`。
  - 读取数据库、日志文件或列举目录发生瞬态失败时，必须保留原有缓存，不得清空。目录或文件不存在视为没有数据，其他读取错误（含权限错误）视为瞬态失败：解析返回 `None` 并保留上次结果，不得把读取失败当作空数据写入缓存；可能不存在的文件统一用 `read_text_if_exists` 读取。SQLite 走 `immutable` 降级打开时（`ReadonlyDb::degraded`），结果标记为待重读（`stale`），由 `UsageEngine::stale_platforms` 交给下一次巡检重试；已有完整结果时由 `should_replace_db_cache` 保留完整结果，降级结果不得覆盖它。
- **文件监听与线程安全**：
  - `src-tauri/src/watcher.rs` 中短超时防抖等待（`DEBOUNCE_DELAY` / `MAX_DEBOUNCE_WAIT`）与 30 秒低频巡检（`HOUSEKEEPING_INTERVAL`）保持独立计时，不得在短超时分支直接执行目录巡检。跨日（`DayRollover`）与跨半小时时间槽（`SlotRollover`）刷新由巡检触发，文件监听器创建失败时巡检照常运行并重试创建。
  - `src-tauri/src/lib.rs` 中菜单栏点击回调不得在主线程同步阻塞持锁或写磁盘。状态加锁统一通过 `lock_engine`，偏好修改统一通过 `update_preferences` 在同一把锁内完成读取、修改与保存。托盘更新与可见且未最小化窗口的通知统一通过 `publish_snapshot`，窗口获得焦点时由 `push_latest_snapshot` 补发。主窗口接收版本号通知后经 `ipc://` 拉取共用汇总与当前平台明细，关闭主窗口直接销毁 WebView 并在需要时重建；菜单栏面板仅接收今日汇总与偏好，失焦空闲 30 秒后销毁 WebView 释放后台内存。
- **单价与偏好**：
  - 单价和偏好增量存储在 `~/Library/Application Support/com.tokenbar.desktop/`。
  - `TrayMode` 为强枚举（`Today` / `IconOnly`），偏好加载、清洗（含 `enabled_platforms`）与保存方法归属 `AppPreferences`。
  - `RefreshScope` 为显式枚举，禁止向生产代码注入测试专用字符串标识。

## 前端关键不变量

- **平台元数据唯一来源**：平台完整名、侧栏简称、筛选标签、配色变量与平台排序（`ALL_PLATFORMS`）均从 `src/utils/format.ts` 读取，不在视图中硬编码。
- **平台专项页复用骨架**：`AntigravityView`、`ClaudeView`、`CodexView`、`DshView`、`ThinkingAgentView`（Grok Build、Kimi Code 与 MiniMax Code 共用）、`ZcodeView` 共享 `src/components/AgentDetailShell.tsx` 的筛选状态、会话筛选排序（`filterAndSortSessions`）、头部筛选条、通用排行列表、核心区块与会话明细（含超过 80 条展开和空态提示）。
- **状态同步边界**：
  - `SettingsModal` 仅在抽屉打开时同步单价草稿，打开期间不得被后台实时推送的 `data.pricing` 覆盖用户输入。
  - 5 秒相对时间刷新定时器仅保留在 `LiveView` 内部，不提升到 `App.tsx`。
  - 系统主题（`theme === "system"`）切换时必须同步更新 React 状态，保证顶栏图标与切换逻辑一致。
- **通用组件与样式**：
  - 全站悬停提示统一通过 `src/components/Tooltip.tsx` 的自绘 `TooltipProvider` / `useTip` / `TipCard` / `TipLine` 渲染，不使用 HTML 原生 `title` 属性。
  - `StackedBarChart` 通过 `seriesNoun` 接收系列名称，不硬编码具体业务词。
  - `src/styles/tokens.css` 中的 `.seg-soft` 与 `.seg-tabs` 由 `SegmentedControl.tsx` 通过模板字符串 `seg-${variant}` 动态拼接，属于有效样式。

## 验证与提交

改动完成后必须全部通过以下检查，通过后自动执行 `git commit` 提交到本地当前分支（提交信息使用中文 `<type>: <description>` 格式，不自动推送远端）：

```bash
npm run format:check
npm run lint
npm test
npm run build
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml -- --nocapture
```
