# DeepDeep — 深潜鲸鱼娘 Agent 进度伴侣

> 跨平台（macOS / Windows / Linux）轻量常驻桌面伴侣：将分散在 Claude Code、Codex、Antigravity 与 Orca 等多 worktree ADE 中的 AI Coding Agent 执行过程，统一转化为可解释的双层阶段进度、基于本地历史的条件生存分析 ETA 预测，以及带 8 大核心状态 + 3 项微互动动画的 Q 版鲸鱼娘悬浮 HUD，告别“黑盒等待”。

详细产品与系统架构请参阅 [`DESIGN.md`](./DESIGN.md)。

---

## 核心特性

- **透明置顶悬浮胶囊 HUD & Q 版鲸鱼娘（Deep-chan）**：
  - 双层进度条（主条为当前阶段/计划步骤进度，底条为整轮任务总进度），配合诚实置信度区间（`约 1m 20s` / `1–2.5m` / `2–5m · 校准中`）。
  - 原创鲸鱼娘用 SVG 叠加动作特效，按当前状态加载一张透明 WebP 插画。覆盖 8 大状态（`idle_sleep` / `exploring` / `planning` / `coding` / `verifying` / `waiting_approval` / `retrying_stalled` / `celebrating`）与 3 项微互动（戳一戳气泡与水泡音效、拖拽晃动、贴边半隐藏 Edge Peek）。
  - 多任务智能焦点调度（`WaitingApproval 100 > Stalled 85 > Retrying 75 > FinishingSoon 65 > Running 50 > RecentlyDone 30`）+ 5 秒防抖驻留，支持展开并行队列、手动 `Pin` 钉住与一键唤起目标终端/ADE 窗口。
- **纯本地统计 ETA 预测引擎（`deepdeep-core`）**：
  - 显式计划（`TodoWrite` / `update_plan` / `update_steps`）优先，无计划时自动归类为 `Exploring → Planning → Coding → Verifying → Summarizing` 五阶段并带防抖滞后。
  - 5 层经验贝叶斯回退（`L1` 本仓库个性化 → `L5` 冷启动先验）+ 命令级 P50/P80 基准（`cargo test`、`pytest`、`pnpm build` 等）+ 条件生存分析 `R(t) = (T - t | T > t)`，超时平滑重校准且**永不卡死在 99% / 0s**。
  - 可选稀疏 LLM / Ollama 语义辅助（**默认关闭**，100% 离线零费用）。
- **纯本地完整归档与分析看板**：
  - 本机 SQLite WAL 模式完整归档会话、步骤、命令耗时与预测快照，默认自动对常见 API Key / Bearer Token 脱敏，零遥测、绝不主动上传云端。
  - 按需加载的统计、历史和设置页面提供阶段耗时分布、最慢命令排行、MAE 与 P80 区间覆盖率趋势、一键离线重训、历史任务全轨迹回放以及 SQLite 备份导入/导出。

---

## 快速开始

### 前置依赖

- **Node.js** `>= 22` 与 **pnpm** `12`
- **Rust**（stable toolchain，构建桌面端与核心引擎时需要）
- **Linux 桌面构建系统库**（Ubuntu / Debian）：
  ```bash
  sudo apt-get update && sudo apt-get install -y \
    libwebkit2gtk-4.1-dev \
    libgtk-3-dev \
    libayatana-appindicator3-dev \
    librsvg2-dev \
    patchelf
  ```

### 1. 浏览器独立演示预览（零后端依赖）

前端内置完整的 **Browser Standalone Demo Engine**，无需安装任何 Agent 即可在浏览器中直接体验全部 5 套演示场景（单任务顺畅流、Orca 多分支并行、等待审批抢占、测试失败重试与超时重校准、长时间静默卡死恢复）与历史分析/设置看板：

```bash
pnpm install
pnpm dev
```

打开终端提示的地址（默认 `http://localhost:1420`）进入任务概览。主卡片展示本轮总进度和预计剩余时间，点击任意任务可查看当前步骤、预测区间和历史基线。用图钉固定焦点，点击鲸鱼娘可以互动。浏览器中的任务、审批、集成和归档操作均为模拟。

- 点击右上角「悬浮预览」查看紧凑窗口。桌面版可从托盘打开任务概览，或用默认快捷键 `Ctrl/Cmd + Shift + D` 显示和隐藏悬浮窗。
- `#hud`、`#dashboard/overview`、`#dashboard/analytics`、`#dashboard/history` 和 `#dashboard/settings` 可单独访问各视图。
- 内置角色资源在 [public/whale](./public/whale)。在「设置与集成 → 通知与悬浮窗」开启「减少动态效果」可保留状态插画并暂停内置循环动画。

### 2. 运行与打包跨平台桌面端（Tauri v2）

```bash
# 本地开发模式（热更新前端 + Rust 后台引擎 + 系统托盘）
pnpm tauri dev

# 构建生产安装包（macOS .dmg/.app、Windows .msi/.exe、Linux .deb/.AppImage）
pnpm tauri build
```

---

## 支持的 Agent 生态、Hooks 与本地 HTTP 接口

| 生态 / 工具 | 默认零配置监听路径 | 增强集成方式 |
| :--- | :--- | :--- |
| **Claude Code** | `~/.claude/projects/<project>/*.jsonl` | 设置页一键备份并合并 `~/.claude/settings.json` Hooks |
| **Codex（CLI / 桌面端）** | `$CODEX_HOME/sessions/**/rollout-*.jsonl` & `archived_sessions/` | 自动按 canonical rollout ID 去重；支持一键配置 `notify` |
| **Antigravity（CLI / App / IDE）** | `~/.gemini/antigravity*/brain/**/transcript.jsonl` | 支持一键注册 Hooks 补齐 `cwd` 与实时审批信号 |
| **Orca 及并行 worktree ADE** | 自动解析 `.git` worktree 指针归一化同一 `repo_id` + 进程树识别 `host_app` | 同时支持本地 HTTP Ingest 接口主动推送 |

### 本地 HTTP 开放上报接口（`127.0.0.1`）

DeepDeep 启动时仅在回环地址 `127.0.0.1:<port>`（默认 `47821`，冲突自动递增）启动本地接收服务，并生成权限 `0600` 的随机 Bearer Token（拒绝非本机来源与未鉴权请求）：

- 健康检查：`GET http://127.0.0.1:47821/v1/health`
- 事件上报：`POST http://127.0.0.1:47821/v1/events`（返回 `202 Accepted`）

```bash
curl -sS -X POST http://127.0.0.1:47821/v1/events \
  -H "Authorization: Bearer <local-token>" \
  -H "Content-Type: application/json" \
  -d '{
    "schema_version": 1,
    "source": "orca_script",
    "host_app": "orca",
    "agent": "claude_code",
    "session_id": "sess_demo_01",
    "cwd": "/path/to/worktree",
    "event_type": "tool_start",
    "timestamp_ms": 1798272800000,
    "payload": {
      "tool_name": "Bash",
      "command": "cargo test",
      "title": "Running tests"
    }
  }'
```

---

## 自定义皮肤包指南（`.ddskin`）

内置默认角色清单位于 [`skins/default-whale/skin.json`](./skins/default-whale/skin.json)（`schema_version: 1`，`renderer: "svg-rig"`，包含全部 11 种状态与中文互动台词）。

支持在「设置与集成 → 鲸鱼娘皮肤」中导入 `.ddskin`（ZIP 压缩包）实现零代码换肤并实时热切换：

- 支持的资源类型：`svg-rig`（分层 SVG）、`spritesheet`（横向 PNG/WebP 雪碧图，配置 `frame_width`/`frame_height`/`frames`/`fps`/`loop`）、`webp`、`gif`、`apng`，以及自定义提示音 `sfx`（`wav`/`ogg`/`mp3`/`m4a`）。
- 缺省某个状态时自动回退至 `fallback_state` 或内置鲸鱼娘对应动作。
- 安全校验：导入器严格拦截目录穿越（Zip Slip）、符号链接、脚本文件（`.js`/`.html`）、含 `<script>`/事件处理器的 SVG 以及超过 30 MiB 的压缩包。

---

## 测试与质量检查

```bash
# 前端类型检查、Vitest 单元测试与生产构建
pnpm run typecheck
pnpm test
pnpm run build

# Rust 核心引擎 + Tauri 桌面外壳全量测试与 Clippy 零警告检查
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

---

## 仓库结构速览

```text
deepdeep/
├── DESIGN.md                  # 完整产品与架构设计文档
├── crates/deepdeep-core/      # 纯 Rust 核心引擎（适配解析、SQLite WAL、状态机、生存分析 ETA、调度与模拟）
├── src-tauri/                 # Tauri v2 桌面外壳（IPC、HTTP Ingest、Hooks 安装、托盘、切窗、皮肤加载、通知）
├── src/
│   ├── api/tauri.ts           # Tauri IPC 封装 + 浏览器独立 5 场景演示引擎
│   ├── types/ipc.ts           # 与 Rust 1:1 对齐的 snake_case 类型契约
│   ├── audio/chime.ts         # 零依赖 Web Audio 水泡/鲸鸣提示音合成器
│   ├── hud/                   # 透明悬浮胶囊、多任务队列、预测拆解、Q 版鲸鱼娘动作与皮肤渲染器
│   └── dashboard/             # 统计分析看板、历史轨迹回放与设置窗口
├── skins/default-whale/       # 内置默认鲸鱼娘皮肤清单
└── fixtures/                  # Claude Code / Codex / Antigravity / Orca 脱敏回归测试固件
```
