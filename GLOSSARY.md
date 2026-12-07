# TokenBar 术语表

本表定义项目内统一使用的业务概念、指标名称与平台分层命名。前后端界面文案、代码注释与文档保持一致。

## 平台命名分层

所有平台名称统一从 [format.ts](src/utils/format.ts) 中的 `PLATFORM_META` 读取，不在视图中硬编码。

| `PlatformId` | 完整名（`name`） | 侧栏与明细表显示名（`navName`） | 紧凑显示名（`short`，筛选、设置、总览分栏、图例与调用流水） |
|---|---|---|---|
| `antigravity` | Antigravity | Antigravity | Antigravity |
| `claude` | Claude Code | Claude Code | Claude |
| `codex` | Codex | Codex | Codex |
| `dsh` | DeepSeek Harness | DeepSeek | DeepSeek |
| `grok` | Grok Build | Grok Build | Grok |
| `kimi` | Kimi Code | Kimi Code | Kimi |
| `minimax` | MiniMax Code | MiniMax Code | MiniMax |
| `zcode` | Zcode | Zcode | Zcode |

各平台在侧栏、筛选标签、总览分栏、图例与托盘菜单中统一按平台名称字母顺序排列。

## 核心用量与计费概念

| 术语 | 定义 | 避免使用的别称 |
|---|---|---|
| 请求 | 向模型发起的一次计费 API 调用（后端字段 `n` / `reqs`）。Grok Build 本地只按轮次记录用量，一条记录可包含多次请求（后端字段 `requests`）。 | 调用、调用次数 |
| 提问 | 用户在会话中发出的一轮自然语言消息，也称轮次。 | — |
| Token | 模型计费与统计的基本单位，总量包含输入、缓存读、缓存写、输出与推理（按各平台计费口径）。 | — |
| 非缓存输入 | 未命中缓存的普通输入 Token（后端字段 `inp`）。 | — |
| 缓存读 | 命中 Prompt 缓存并按折扣单价计费的输入 Token（后端字段 `cr`）。 | — |
| 缓存写 | 写入 Prompt 缓存的输入 Token（后端字段 `cw`，Claude 细分 `5m` 与 `1h` 两档）。 | — |
| 输出 | 模型生成的回复 Token（后端字段 `out`）。 | — |
| 推理 | 深度思考 / 思维链阶段产生的 Token（后端字段 `reas` / `thought`）。 | — |
| API 等价费用 | 按各家官方公开 API 单价表折算出的参考美元费用，用于量化订阅或本地客户端的实际算力消耗。 | 实际账单、花费 |
| 未定价模型 | 本地记录中出现、但当前单价表未收录的模型名称；保留全部 Token 统计，费用记为 0，并在设置抽屉提示补录。 | — |

## 效率、速度与会话概念

| 术语 | 定义 | 避免使用的别称 |
|---|---|---|
| 端到端输出速度 | 输出（含推理）Token 数除以整次请求耗时，单位 `tok/s`。 | — |
| 纯解码速度 | 扣除首字延迟后的纯生成阶段输出速度（目前 Antigravity、DeepSeek Harness、Grok Build、Kimi Code 与 MiniMax Code 可采集），单位 `tok/s`。 | — |
| TTFT | 首字延迟（Time To First Token），从请求发出到收到首个输出 Token 的耗时，单位 `ms` 或 `s`。 | — |
| 缓存命中率 | `缓存读 / (非缓存输入 + 缓存读 + 缓存写)`，衡量上下文缓存复用效率。 | — |
| 活跃时长 | 同一会话内相邻事件间隔不超过 10 分钟（`IDLE_GAP_SECS = 600`）的累计工作时间。 | — |
| 独立对话 / 未记录项目 | 会话无工作区路径时的回退项目名：Antigravity 与 MiniMax Code 无绑定工作区时记为“独立对话”，其余六家无目录记录时记为“未记录项目”。 | 未记录 |

## 顶栏显示模式

| 枚举值（`TrayMode`） | 界面文案 | 含义 |
|---|---|---|
| `today` | 今日 Token | 菜单栏图标旁实时显示已启用平台的今日总 Token 数。 |
| `icon_only` | 仅图标 | 菜单栏仅显示应用图标，隐藏文字。 |
