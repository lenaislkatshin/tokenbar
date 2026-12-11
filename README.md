# TokenBar

本机 AI 工具的实时用量监测桌面应用（macOS）。实时监听 Antigravity、Claude Code、Codex、DeepSeek Harness、Grok Build、Kimi Code、MiniMax Code 与 Zcode 八个本地客户端的会话记录，按官方标准 API 单价折算费用，常驻顶部菜单栏并在主窗口展示多维趋势与实时请求流水。

## 核心能力

- **顶部菜单栏常驻**：顶栏图标旁实时显示已启用平台的今日 Token 消耗（可切换为仅图标）。左键点击弹出轻量账本面板查看今日汇总与各平台明细并直达对应专项页，右键提供快捷操作菜单；关闭主窗口时隐藏到后台继续监听，不退出进程。
- **FSEvents 实时更新**：Rust 原生引擎监听以下目录，文件写入后经 450ms 防抖（持续流式写入时最长 1.5s 强制刷新）完成增量解析并推送至界面和菜单栏。每 30 秒巡检一次新出现的工具目录、自然日切换与半小时时间槽切换：
  - Antigravity：`~/.gemini/antigravity/conversations/*.db`（含 `-wal`）与 `brain` 转录日志
  - Claude Code：`~/.claude/projects/**/*.jsonl`（完整解析多轮 `iterations` 与 5m / 1h 缓存写）
  - Codex：`~/.codex/sessions` 与 `archived_sessions`（流式解压 `.jsonl.zst`，优先解析 `token_usage_record`；自动安全审查 `codex-auto-review` 不计入用量与费用，仅在 Codex 运行事件中记录次数）
  - DeepSeek Harness：`~/.dsh/sessions/**/session.v4.jsonl.zstd`（按 UTC 自动区分高峰与非高峰半价）
  - Grok Build 终端版：`~/.grok/sessions/<工作目录>/<会话>/`，从 `usage.json` 读取按轮次记录的 Token 与请求数，从 `updates.jsonl` 读取每轮按模型拆分的端到端 API 耗时、上下文压缩与子代理关联，从 `events.jsonl` 读取提问、工具调用与中止/报错；子代理会话（含续跑与分叉）的用量已计入父会话，仅汇总工具调用与事件。一轮包含多次请求时按轮次入账，平均每次请求的提示 Token 达到 200K 时按 xAI 长上下文价计费。桌面版 `Grok Build.app` 本地不记录 Token，不在统计范围内
  - Kimi Code：`~/.kimi-code/sessions/<工作区>/<会话>/agents/*/wire.jsonl`，并与同会话 `logs/kimi-code.log` 配对获取 TTFT 与纯解码耗时
  - MiniMax Code：`~/.minimax/v2/sqlite/runtime-state.sqlite`（含 `-wal`）
  - Zcode：`~/.zcode/cli/db/db.sqlite`（含 `-wal`）
- **十一个视图（默认 Token 优先展示，费用随时对照切换）**：
  - **总览（`⌘1`）**：顶部一主三副指标（总 Token 消耗，以及 API 等价费用、API 请求、缓存命中率；日均 Token、会话数等次级明细见悬停提示）、各平台 Token 比例直尺与 14 天微折线、按日 / 按周 / 按月趋势图（支持 Token / 费用 / 请求切换与隐藏空日期）、Token 与费用构成及主力模型排行。
  - **实时动态（`⌘2`）**：今日 Token 实时汇总、过去 24 小时 30 分钟分箱走势、今日活跃会话与最近 60 条请求流水（含单次端到端 `tok/s` 与耗时提示；Grok Build 每条为一轮，提示中显示本轮请求数），支持单平台联动筛选。
  - **模型账单（`⌘3`）**：跨平台、支持按 Token / 费用 / 请求 / 速度（`tok/s`）条状排名与任意列排序的全量模型账表；未定价模型保留全部 Token 统计。
  - **平台专项（`⌘4`–`⌘9`、`⌘0`）**：八个平台各自的活动日历、按日 / 按周 / 按月趋势、7×24 矩阵、效率与输出速度（Antigravity、DeepSeek Harness、Kimi Code 与 MiniMax Code 额外拆分纯解码 `tok/s` 与平均 TTFT）、模型排名（Top 5 与其余汇总，点击跳转模型账单）、模式 / 强度 / 通道分布、项目与工具排行及全量会话明细（统一 `MM-DD HH:MM` 时间格式，超过 80 条可展开全部）。
- **偏好与动态单价（`⌘,`）**：存在未定价模型时顶部栏显示未定价提示按钮，点击直达设置抽屉补录。设置抽屉支持配置登录 Mac 自动启动、顶栏显示切换（今日 Token / 仅图标）、启用平台（至少保留一个）、浅色 / 深色 / 跟随系统主题切换，并按已启用平台分页可视化编辑或补录 API 单价（Antigravity 页为 Gemini 单价，Codex 页为 OpenAI 单价；含 Claude 5m / 1h 缓存写与 Codex 长上下文阈值，仅增量持久化改动项至 `~/Library/Application Support/com.tokenbar.desktop/`）。

## 目录结构

```text
tokenbar/
├── package.json              # 前端依赖、构建与代码检查脚本
├── eslint.config.js          # ESLint 扁平配置
├── .prettierrc               # Prettier 格式化配置
├── index.html                # 前端入口
├── vite.config.ts            # Vite 配置
├── LICENSE                   # MIT 开源协议
├── GLOSSARY.md               # 项目术语表
├── AGENTS.md                 # 仓库级 AI 协作约束（CLAUDE.md 为软链接）
├── src/                      # React + TypeScript 界面与高精 SVG 图表
│   ├── App.tsx               # 应用主框架、主题同步与快捷键
│   ├── types.ts              # 与后端对齐的快照与配置类型定义
│   ├── utils/format.ts       # 数值格式化、日期分桶与平台元数据
│   ├── styles/tokens.css     # 双主题设计令牌与去卡片化网格样式
│   ├── components/           # 平台专项共享骨架、堆叠图、活动日历、7×24 矩阵等组件
│   └── views/                # 总览、实时、模型账单、八个平台专项与设置抽屉
├── tests/                    # 前端工具函数单元测试
└── src-tauri/                # Tauri v2 + Rust 原生后端
    ├── Cargo.toml
    ├── tauri.conf.json
    ├── icons/                # macOS 应用图标与菜单栏模板图标
    └── src/
        ├── lib.rs            # Tauri 命令、菜单栏与窗口生命周期
        ├── pricing.rs        # 各平台官方单价表、计费函数与用户配置读写
        ├── models.rs         # 前后端共享数据模型
        ├── watcher.rs        # FSEvents 监听、防抖、目录巡检与跨日 / 跨时间槽刷新
        └── collectors/       # 八个平台的增量缓存解析、公共工具（common.rs）与聚合引擎
```

## 隐私与离线保证

- **纯本地只读解析**：仅读取本机各客户端已落盘的会话数据库与日志文件，不修改任何源文件，不发起外部网络请求，不上传对话内容或项目路径。
- **任意子集开箱即用**：未安装的 AI 工具目录自动跳过；后续安装并产生会话记录后自动接入实时监听。
- **配置隔离**：用户偏好与自定义单价增量保存在 `~/Library/Application Support/com.tokenbar.desktop/`。
- **历史缓存**：Antigravity、Claude Code 与 Codex 超过 7 天未修改的日志解析结果保存在本机临时 SQLite 库。需要重新汇总时读取缓存，退出应用后临时库自动清理。

## 环境要求

- macOS 12 及以上（Apple Silicon / Intel）
- Node.js 20+ 与 npm
- Rust 工具链（`rustup` / `cargo`）与 Xcode Command Line Tools

## 开发与打包

```bash
# 安装前端依赖
npm install

# 开发模式（热重载）
npm run tauri dev

# 构建 macOS 原生应用并安装到 /Applications
npm run tauri build
rm -rf "/Applications/TokenBar.app"
cp -R "src-tauri/target/release/bundle/macos/TokenBar.app" "/Applications/TokenBar.app"
open "/Applications/TokenBar.app"

# 前端代码格式化、Lint、单测与构建检查
npm run format:check
npm run lint
npm test
npm run build

# Rust 后端格式化、静态检查与测试
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml -- --nocapture
```

## 常用快捷键

- `⌘1`–`⌘3`：总览、实时动态、模型账单
- `⌘4`–`⌘9`、`⌘0`：按侧栏顺序切换到前七个已启用的平台专项（全部启用时依次为 Antigravity、Claude Code、Codex、DeepSeek Harness、Grok Build、Kimi Code、MiniMax Code，Zcode 无快捷键）
- `⌘R`：立即全量校验并刷新数据
- `⌘D`：切换浅色 / 深色主题
- `⌘,`：打开设置与单价表

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
