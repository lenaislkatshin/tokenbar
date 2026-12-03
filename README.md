# TokenBar

本机 AI 工具的实时用量监测桌面应用（macOS）。实时监听 Antigravity、Codex、Claude Code、Zcode 与 DeepSeek Harness 五个本地客户端的会话记录，按官方标准 API 单价折算费用，常驻顶部菜单栏并在主窗口展示多维趋势与实时调用流水。

## 核心能力

- **顶部菜单栏常驻**：顶栏图标旁实时显示今日 Token 消耗（可切换为本周期 Token 或仅图标）。点击菜单栏查看五家今日 Token 与费用明细、本周期累计与快捷操作；关闭主窗口时隐藏到后台继续监听，不退出进程。
- **FSEvents 实时更新**：Rust 原生引擎监听以下目录，文件写入后 450ms 内完成增量解析并推送至界面和菜单栏：
  - Antigravity：`~/.gemini/antigravity/conversations/*.db`（含 `-wal`）与 `brain` 转录日志
  - Codex：`~/.codex/sessions` 与 `archived_sessions`（内存直解 `.jsonl.zst`，优先解析 `token_usage_record`）
  - Claude Code：`~/.claude/projects/**/*.jsonl`（完整解析多轮 `iterations` 与 5m/1h 缓存写）
  - Zcode：`~/.zcode/cli/db/db.sqlite`（含 `-wal`）
  - DeepSeek Harness：`~/.dsh/sessions/**/session.v4.jsonl.zstd`（按 UTC 自动区分高峰与非高峰半价）
- **九大视图（默认 Token 优先展示，费用随时对照切换）**：
  - **总览（`⌘1`）**：五家总 Token 消耗、日均与缓存命中率、API 等价费用对照、五平台 Token 比例直尺与 14 天微折线、按日/按周趋势图（支持 Token / 费用 / 调用切换）、Token/费用构成与主力模型排行。
  - **实时动态（`⌘2`）**：今日 Token 实时汇总、过去 24 小时 30 分钟分箱走势、今日活跃会话与最近 60 条调用流水，支持单平台联动筛选。
  - **模型账单（`⌘3`）**：跨五家、默认按总 Token 降序、可搜索且支持任意列排序的全量模型明细与合计；未定价模型保留全部 Token 统计并提示补录单价。
  - **套餐测算（`⌘4`）**：按本机实测周耗与额度占比测算订阅杠杆，支持自定义月费基准与利用率。
  - **五端专项（`⌘5`–`⌘9`）**：Antigravity、Codex、Claude Code、Zcode、DeepSeek Harness 各自的活动日历、趋势、7×24 矩阵、模型明细、模式/强度/通道分布、项目与工具排行及全量会话明细。
- **偏好与动态单价（`⌘,`）**：支持登录 Mac 自动启动、自定义本周期起始日（周一至周日）、浅色/深色/跟随系统主题切换，以及五家 API 单价表可视化编辑（含 Claude 5m/1h 缓存写与 Codex 长上下文阈值，仅增量持久化改动项至 `~/Library/Application Support/com.tokenbar.desktop/`）。

## 目录结构

```text
tokenbar/
├── package.json              # 前端依赖与构建脚本
├── index.html                # 前端入口
├── vite.config.ts            # Vite 配置
├── src/                      # React + TypeScript 界面与高精 SVG 图表
│   ├── App.tsx
│   ├── styles/tokens.css     # 双主题设计令牌与去卡片化网格样式
│   ├── components/           # 堆叠图、活动日历、7×24 矩阵、微折线等组件
│   └── views/                # 总览、实时、账单、套餐、五端专项与设置抽屉
└── src-tauri/                # Tauri v2 + Rust 原生后端
    ├── Cargo.toml
    ├── tauri.conf.json
    ├── icons/                # macOS 应用图标与菜单栏模板图标
    └── src/
        ├── lib.rs            # Tauri 命令、菜单栏与窗口生命周期
        ├── pricing.rs        # 五家官方单价表、计费函数与用户配置读写
        ├── models.rs         # 前后端共享数据模型
        ├── watcher.rs        # FSEvents 监听与防抖
        └── collectors/       # 五端增量缓存解析与统一聚合引擎
```

## 隐私与离线保证

- **纯本地只读解析**：仅读取本机五个客户端已落盘的会话数据库与日志文件，不修改任何源文件，不发起外部网络请求，不上传对话内容或项目路径。
- **任意子集开箱即用**：未安装的 AI 工具目录自动跳过；后续安装并产生会话记录后自动接入实时监听。
- **配置隔离**：用户偏好与自定义单价增量保存在 `~/Library/Application Support/com.tokenbar.desktop/`。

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

# 运行 Rust 后端静态检查与测试
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --release --manifest-path src-tauri/Cargo.toml -- --nocapture
```

## 常用快捷键

- `⌘1`–`⌘4`：总览、实时动态、模型账单、套餐测算
- `⌘5`–`⌘9`：Antigravity、Codex、Claude Code、Zcode、DeepSeek Harness
- `⌘R`：立即全量校验并刷新数据
- `⌘D`：切换浅色 / 深色主题
- `⌘,`：打开设置与单价表
