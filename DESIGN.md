# DeepDeep 产品与架构设计文档

> **深潜鲸鱼娘 Agent 进度伴侣（DeepDeep）**
> 跨平台轻量常驻桌面伴侣：将分散在 CLI、Codex、Antigravity 与 Orca 等 ADE 中的 AI Coding Agent 执行过程，统一转化为可解释的双层阶段进度、基于历史数据的剩余时间（ETA）预测与带状态动作动画的 Q 版鲸鱼娘悬浮 HUD，彻底告别“盲目等待”。

---

## 1. 项目概览与核心目标

### 1.1 核心痛点

在本地同时运行一个或多个 AI Coding Agent 时，开发者通常面临以下问题：

- **黑盒等待**：发完指令后往往只能看到零散滚动的工具调用或“Thinking...”，难以判断当前处于探索、编码还是测试验证阶段，更不知道还要等多久。
- **切屏不可见**：人切去浏览器、文档或沟通软件后，无法感知 Agent 是否已经完成、是否在等待审批授权、或者已经陷入报错重试/长时间静默卡死。
- **并行管理混乱**：使用 Orca 等多 git worktree ADE 同时运行多个任务时，需要逐个切换工作区检查状态，注意力碎片化严重。
- **缺少历史基线**：每个仓库的编译/测试耗时、不同模型与 Agent 的步数节奏差异很大，却没有本地统计数据用于辅助估算与瓶颈复盘。

### 1.2 产品定位

DeepDeep 是一个基于 **Tauri v2（Rust 后台引擎 + React/TypeScript 前端）** 构建的跨平台（macOS / Windows / Linux）轻量常驻桌面伴侣，常驻内存目标 30–60MB，空闲 CPU 占用 < 1%。

它通过**透明置顶悬浮胶囊进度条 + 原生系统托盘 + Q 版二次元鲸鱼娘小 Bot**，实时汇总所有活跃 Agent 的执行状态、当前阶段/步骤剩余时间与整轮任务总 ETA；空闲时自动隐藏进托盘，有任务时自动浮现。

### 1.3 核心设计原则汇总

| 维度 | 决策 | 设计说明 |
| :--- | :--- | :--- |
| 监控生态 | CLI + 桌面软件 + ADE 全覆盖 | 首批适配 Claude Code、Codex（CLI & 桌面端）、Antigravity（CLI / App / IDE）以及 Orca 等并行 ADE |
| 运行平台 | 跨平台桌面端 | 同时支持 macOS 和 Windows，兼顾 Linux（X11/Wayland 渐进降级） |
| 桌面形态 | 悬浮进度条 + 小 Bot + 托盘 | 透明无边框置顶胶囊，内置 Q 版鲸鱼娘状态动作动画；有任务自动浮现，空闲自动隐藏 |
| 阶段粒度 | 双层自适应 | 优先提取显式计划步骤，无计划时自动归类为标准开发阶段；同步展示当前阶段 ETA 与本轮总 ETA |
| 采集方式 | 混合采集架构 | 默认无侵入监听本地 JSONL 日志（零配置 + 历史回溯冷启动）+ 可选一键安装 Hooks + 本地 HTTP 开放上报接口 |
| ETA 引擎 | 本地统计为主 + 可选 LLM 辅助 | 纯本地层级经验贝叶斯与条件生存分析（零成本、离线可用）+ 可选 Ollama/快模型 API 做语义定级与异常归因 |
| 不确定性体验 | 诚实区间 + 动态重校准 | 波动大/样本少时展示区间与置信度；渐近进度映射永不卡死 99%；审批/重试/卡死显式变态提醒 |
| 并行多任务 | 智能焦点胶囊 + 展开队列 | 主槽位按优先级露出最需关注任务，角标提示 `+N`；悬停/点击展开全部并行任务并支持手动钉住 |
| 角色动画 | 原创 Q 版鲸鱼娘 + 开放皮肤包 | 内置轻量分层矢量 SVG 动画覆盖 8 大状态与微互动；支持导入 `svg-rig` / `spritesheet` / `webp` / `gif` / `apng` 皮肤包 |
| 交互增强 | 5 项全量支持 | 关键节点通知与轻提示音、预测拆解详情、一键唤起对应窗口、独立历史统计/瓶颈看板、微互动与全局快捷键 |
| 技术栈 | Tauri v2 | Rust 承担监听、解析、SQLite、预测、窗口唤起；React/TS 承担 HUD 与看板 UI |
| 数据与隐私 | 纯本地完整归档 | 本机 SQLite 完整保存任务摘要与事件轨迹，用于深度复盘与离线重训，默认全程绝不联网上传 |

---

## 2. 系统总体架构

### 2.1 分层架构图

```mermaid
flowchart TD
    subgraph ECO["1. 外部 Agent 生态层"]
        CC["Claude Code (CLI)"]
        CX["Codex (CLI / 桌面端)"]
        AG["Antigravity (CLI / App / IDE)"]
        ORCA["Orca 及其他并行 ADE"]
        OTHER["自定义脚本 / 其他 CLI Agent"]
    end

    subgraph COLLECT["2. 混合采集与适配层 (Rust)"]
        WATCH["Passive Transcript Watcher (notify + 字节偏移 tail)"]
        BACKFILL["Cold-Start Backfill (低优先级历史扫描)"]
        HOOK["1-Click Hook Receiver (127.0.0.1 HTTP + Token)"]
        CORR["Process & Git Worktree Correlator (PID / cwd / 分支)"]
    end

    subgraph CORE["3. 核心推理与存储引擎 (deepdeep-core)"]
        BUS["Canonical Event Bus (AgentEvent 统一事件流)"]
        FSM["双层自适应阶段状态机 (显式计划 / 隐式阶段 / 异常态)"]
        ETA["ETA 预测引擎 (层级平滑 + 条件生存分析 + 命令基准)"]
        LLM["可选语义辅助器 (Ollama / 快模型 API, 默认关闭)"]
        DB[("纯本地完整归档 SQLite (WAL 模式)")]
    end

    subgraph UI["4. Tauri v2 桌面交互层 (Rust IPC + React/TS)"]
        HUD["透明置顶悬浮 HUD (鲸鱼娘小 Bot + 焦点胶囊 + 队列)"]
        TRAY["原生系统托盘 (状态文案 / 免打扰 / 演示开关)"]
        PANEL["独立分析与设置窗口 (懒加载, 关闭即释放)"]
        WIN["跨平台窗口唤起器 (macOS / Windows / Linux)"]
        ALERT["系统通知与轻提示音引擎"]
    end

    CC --> WATCH
    CC --> HOOK
    CX --> WATCH
    CX --> HOOK
    AG --> WATCH
    AG --> HOOK
    ORCA --> CORR
    ORCA --> HOOK
    OTHER --> HOOK

    WATCH --> BUS
    BACKFILL --> DB
    BACKFILL --> ETA
    HOOK --> BUS
    CORR --> BUS

    BUS --> FSM
    BUS --> DB
    FSM --> ETA
    ETA -.->|"可选稀疏触发"| LLM
    LLM -.->|"定级/归因建议"| ETA
    ETA --> DB

    FSM --> HUD
    ETA --> HUD
    FSM --> TRAY
    FSM --> ALERT
    HUD -->|"IPC Command"| WIN
    HUD -->|"按需打开"| PANEL
    DB --> PANEL
```

### 2.2 推荐仓库目录结构

采用 Rust Workspace 分离无 UI 核心引擎（`crates/deepdeep-core`）与 Tauri 壳（`src-tauri`），便于脱离桌面环境高速运行单元测试、模拟回放与离线重训基准测试。

```text
deepdeep/
├── DESIGN.md                        # 本产品与架构设计文档
├── package.json                     # 前端依赖与构建脚本 (pnpm)
├── tsconfig.json
├── vite.config.ts
├── Cargo.toml                       # Rust Workspace 根配置
├── crates/
│   └── deepdeep-core/               # 纯 Rust 核心引擎（无 GUI 依赖）
│       ├── Cargo.toml
│       └── src/
│           ├── lib.rs
│           ├── event.rs             # AgentEvent 统一事件模型与脱敏正则
│           ├── adapters/            # 各 Agent 适配与防御性 JSONL 解析器
│           │   ├── mod.rs
│           │   ├── claude_code.rs
│           │   ├── codex.rs
│           │   ├── antigravity.rs
│           │   └── generic_http.rs
│           ├── collector/           # 混合采集：文件监听、历史回溯、进程/worktree 关联
│           │   ├── watcher.rs
│           │   ├── backfill.rs
│           │   └── correlator.rs
│           ├── state/               # 双层自适应阶段状态机与异常检测
│           │   ├── mod.rs
│           │   ├── plan_tracker.rs
│           │   └── anomaly.rs
│           ├── predictor/           # 层级经验贝叶斯 + 生存分析 + 命令归一化
│           │   ├── mod.rs
│           │   ├── cmd_norm.rs
│           │   ├── survival.rs
│           │   ├── backoff.rs
│           │   └── llm_assist.rs    # 可选 Ollama / 快模型 API 稀疏辅助
│           ├── storage/             # SQLite (WAL) schema、迁移与批量写入
│           │   ├── mod.rs
│           │   └── migrations.rs
│           ├── scheduler.rs         # 多任务智能焦点评分调度器
│           └── simulator.rs         # 内置多场景模拟演示事件生成器
├── src-tauri/                       # Tauri v2 桌面外壳与系统集成
│   ├── Cargo.toml
│   ├── tauri.conf.json
│   ├── capabilities/
│   └── src/
│       ├── main.rs
│       ├── ipc.rs                   # Tauri Commands & 节流事件推送
│       ├── http_ingest.rs           # 127.0.0.1 本地 Hook/ADE 接收服务
│       ├── hooks_installer.rs       # Claude Code / Antigravity / Codex 一键 Hook 配置
│       ├── tray.rs                  # 系统托盘与全局快捷键
│       ├── window_focus/            # 分平台一键唤起目标窗口
│       │   ├── mod.rs
│       │   ├── macos.rs
│       │   ├── windows.rs
│       │   └── linux.rs
│       ├── skin_loader.rs           # 自定义皮肤包校验、解压与热加载
│       └── notifier.rs              # 原生系统通知与免打扰调度
├── src/                             # React + TypeScript 前端
│   ├── main.tsx
│   ├── hud/                         # 悬浮 HUD 窗口入口（极致轻量）
│   │   ├── HudApp.tsx
│   │   ├── FocusCapsule.tsx         # 紧凑胶囊进度条与角标
│   │   ├── TaskQueue.tsx            # 多任务展开队列与 Pin 控制
│   │   ├── DetailPopover.tsx        # 预测拆解、步骤时间轴与历史对比
│   │   └── mascot/
│   │       ├── MascotRenderer.tsx   # 多后端动画渲染器 (SVG / 序列帧 / WebP / GIF / APNG)
│   │       └── DefaultWhaleSvg.tsx  # 内置原创 Q 版鲸鱼娘分层矢量动画
│   ├── dashboard/                   # 独立历史统计/瓶颈分析与设置窗口
│   │   ├── DashboardApp.tsx
│   │   ├── AnalyticsView.tsx        # MAE / P80 命中率 / 阶段耗时 / 慢命令排行
│   │   ├── HistoryReplayView.tsx    # 完整任务轨迹复盘
│   │   └── SettingsView.tsx         # Hooks、皮肤包、LLM 辅助、通知、隐私与迁移
│   ├── audio/
│   │   └── chime.ts                 # 轻盈水泡/鲸鸣提示音（Web Audio）
│   └── types/
│       └── ipc.ts                   # 与 Rust 对齐的 TypeScript 类型契约
├── skins/
│   └── default-whale/               # 内置默认皮肤包
│       ├── skin.json
│       └── assets/
└── fixtures/                        # 各 Agent 真实/脱敏 JSONL 测试固件
    ├── claude_code/
    ├── codex/
    ├── antigravity/
    └── orca/
```

---

## 3. 目标 Agent 适配与混合数据采集设计

### 3.1 首批生态适配明细

| Agent / 环境 | 本地数据源路径 | 实时采集策略 | 边界情况与去重策略 |
| :--- | :--- | :--- | :--- |
| **Claude Code** | `~/.claude/projects/<project-slug>/*.jsonl`（以及子 Agent 日志） | 默认 `notify` 增量 tail；可选一键合并 `~/.claude/settings.json` 注册 Hooks（`SessionStart`、`UserPromptSubmit`、`PreToolUse`、`PostToolUse`、`PostToolUseFailure`、`PermissionRequest`、`Notification`、`Stop`、`SubagentStop`） | 安装 Hooks 前自动备份 `settings.json`，卸载时精确移除带 `deepdeep` 标记的条目，不影响用户原有 Hook；主会话与子 Agent 通过 `parent_session_id` 关联归组，避免重复占用主任务槽位 |
| **Codex（CLI & 桌面端）** | `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-*.jsonl`、`$CODEX_HOME/archived_sessions/`、`$CODEX_HOME/session_index.jsonl`（默认 `~/.codex`；Windows `%USERPROFILE%\.codex`；macOS 桌面诊断补充检查 `~/Library/Logs/com.openai.codex/YYYY/MM/DD`） | 默认监听 `sessions` 目录增量解析 JSONL，提取 `session_meta`（含 `cwd`、模型名）、工具调用、计划变更与完成事件；支持可选 notify/hook 配置 | 当活跃 rollout 被移入 `archived_sessions/` 时，按 rollout canonical ID 与文件头指纹去重，确保历史库中始终只保留一条记录；兼容 `.zst` 等压缩归档文件的冷启动跳过或按需解压 |
| **Antigravity（CLI / App / IDE）** | `~/.gemini/antigravity-cli/brain/<id>/.system_generated/logs/transcript.jsonl`、`~/.gemini/antigravity/brain/...`、`~/.gemini/antigravity-ide/brain/...` | 默认增量 tail JSONL（解析步骤类型与工具调用，如文件编辑 `write_to_file`/`replace_file_content`、计划更新 `update_steps` 等）；通过可选 Hook 补齐 `cwd`、实时工具启动及审批等待事件 | 因纯 transcript 中可能缺少工作目录 `cwd`，未开启 Hook 时优先尝试结合摘要元信息或回退展示会话标题，并将项目维度标注为 `unknown` 待 Hook 或后续信息补全 |
| **Orca 及同类并行 ADE** | 底层仍运行各 CLI Agent 的原生 session 文件，并为每个任务创建独立 git worktree | 三重关联：① 监听底层 CLI Transcript / Hook；② **Git Worktree 归一化**（读取 `.git` 文件指针与 `git-common-dir`，将多个 worktree 归入同一 `repo_id`，同时保留独立 `worktree_branch` 标签）；③ **进程树 / 父进程识别**（匹配父进程名为 `Orca` / `orca` 标记 `host_app = orca`）；④ 开放本地 HTTP 上报接口供脚本或 ADE 插件直接推送 | 多个 worktree 并行时各拥有独立 `session_id`，互不覆盖；统计 ETA 时以归一化后的 `repo_id` 共享编译/测试历史基准，大幅提升新 worktree 的预测精度 |
| **其他 CLI / 自定义脚本** | 无固定路径要求 | 通过本地 HTTP 上报接口（`POST http://127.0.0.1:<port>/v1/events`）主动推送规范化事件 | 鉴权失败返回 `401`；未知字段宽容忽略，仅要求最小必填字段 |

### 3.2 本地 HTTP 开放上报接口（Ingest API）

仅绑定本机回环地址 `127.0.0.1:<port>`（默认端口如 `47821`，冲突时自动递增并写入配置文件）。首次启动时生成高熵随机 Bearer Token，保存至应用数据目录（文件权限 `0600`），供 Hooks 回调脚本与 Orca/自定义工具读取。

- **端点**：`POST http://127.0.0.1:<port>/v1/events`
- **请求头**：`Authorization: Bearer <local-token>`、`Content-Type: application/json`
- **健康检查**：`GET http://127.0.0.1:<port>/v1/health`（返回版本、监听状态与活跃会话数，不含敏感数据）
- **请求体示例**：

```json
{
  "schema_version": 1,
  "source": "claude_code_hook",
  "host_app": "orca",
  "agent": "claude_code",
  "model": "claude-sonnet",
  "session_id": "sess_01j9x8k2...",
  "parent_session_id": null,
  "cwd": "/Users/dev/worktrees/deepdeep-feat-hud",
  "event_type": "tool_start",
  "timestamp_ms": 1798272800000,
  "turn_id": "turn_3",
  "payload": {
    "tool_name": "Bash",
    "command": "cargo test -p deepdeep-core",
    "title": "Run core engine tests"
  }
}
```

- **响应**：`202 Accepted`（异步入队，Hook 进程在 < 15ms 内立即退出，绝不阻塞或影响 Agent 自身执行；若 DeepDeep 未启动，Hook 脚本使用极短连接超时并静默退出 `0`）。

### 3.3 启动历史回溯（Day-1 Cold-Start Backfill）

用户首次安装打开 DeepDeep 时，电脑里通常已经积累了大量历史会话日志。后台会立即启动低优先级异步回溯任务：

1. **范围与限流**：扫描上述已知 Agent 目录的历史 JSONL（默认回溯最近 90 天或最近 500 个会话，可在设置页调整上限），通过单线程低 IO 优先级分批读取并主动 `yield`，确保启动即不抢占 CPU 与磁盘。
2. **断点与去重**：按文件绝对路径 + `inode`（Windows 用文件 ID）+ 大小/修改时间建立索引，已扫描且未增长的文件直接跳过。
3. **只建基线不弹窗**：历史回溯事件仅写入 SQLite 并重建阶段/命令耗时分布基准，**绝不**触发实时悬浮条、通知或提示音；进度通过 `backfill:progress` 事件在设置页/看板顶部轻提示。
4. **即时生效**：扫描完成后用户第一次跑任务即可跳过完全空白的冷启动阶段，直接获得贴近本机习惯的 ETA 预测。

### 3.4 统一规范化事件模型 `AgentEvent`

所有适配器（Watcher / Hook / HTTP）的输出在进入核心引擎前统一归一化为 `AgentEvent`：

| 字段 | 类型 | 必填 | 说明 |
| :--- | :--- | :--- | :--- |
| `event_id` | `String` | 是 | 事件唯一 ID（用于幂等去重，Hook 与 Transcript 双路到达时合并） |
| `schema_version` | `u16` | 是 | 协议版本，当前为 `1` |
| `agent` | `AgentKind` | 是 | `ClaudeCode` \| `Codex` \| `Antigravity` \| `GeminiCli` \| `OpenCode` \| `Custom(String)` |
| `host_app` | `HostApp` | 是 | `Terminal` \| `Orca` \| `CodexDesktop` \| `AntigravityApp` \| `AntigravityIde` \| `Unknown` |
| `model` | `Option<String>` | 否 | 归一化模型标识（如 `claude-sonnet`、`gpt-codex`、`gemini-pro`） |
| `session_id` | `String` | 是 | 归一化会话 ID |
| `parent_session_id` | `Option<String>` | 否 | 子 Agent 的父会话 ID |
| `turn_id` | `Option<String>` | 否 | 单轮用户指令对应的 Turn 标识 |
| `cwd` | `Option<String>` | 否 | 原始工作目录路径 |
| `repo_id` | `Option<String>` | 否 | 经 git worktree 归一化后的仓库根标识 |
| `branch` | `Option<String>` | 否 | 当前 Git 分支 / worktree 名称 |
| `source_pid` | `Option<u32>` | 否 | 关联的终端/Agent 进程 PID（用于窗口唤起） |
| `event_type` | `EventType` | 是 | `SessionStart` \| `PromptSubmit` \| `PlanUpdate` \| `ToolStart` \| `ToolEnd` \| `ToolFail` \| `PermissionRequest` \| `Notification` \| `AssistantText` \| `TurnStop` \| `SubagentStop` \| `SessionEnd` |
| `timestamp_ms` | `i64` | 是 | UTC 毫秒时间戳 |
| `duration_ms` | `Option<u64>` | 否 | 已知耗时（如 ToolEnd 时由框架直接给出或前后配对计算） |
| `summary` | `String` | 是 | 脱敏处理后的短摘要 / 标题（用于展示与轨迹归档） |
| `raw_tool` | `Option<String>` | 否 | 原始工具名（如 `Bash`、`replace_file_content`、`TodoWrite`） |
| `command_sig` | `Option<String>` | 否 | 归一化命令签名（如 `cargo test`、`pytest`、`pnpm build`） |
| `plan_items` | `Option<Vec<PlanItem>>` | 否 | 显式计划清单快照（状态：`pending` / `in_progress` / `completed` / `skipped` / `failed`） |
| `payload_json` | `serde_json::Value` | 是 | 结构化扩展载荷（完整本地归档，敏感 Token 已按正则过滤） |
| `ingest_channel` | `IngestChannel` | 是 | `Transcript` \| `Hook` \| `HttpApi` \| `Simulator` |

**双路到达去重规则**：同一会话同时开启 Transcript 监听和 Hooks 时，Hook 事件优先驱动实时状态机（延迟低），Transcript 补齐缺失字段（如工具返回摘要、模型名、Token 统计）。配对窗口（±3s 内同 `session_id` + `raw_tool` + `command_sig` 或 `turn_id`）内视为同一动作，绝不重复累计工具耗时或步数。

---

## 4. 双层自适应阶段状态机与异常检测

### 4.1 双层阶段识别机制

#### 第一层：显式计划优先（Explicit Plan Layer）

当适配器检测到结构化计划更新工具时，状态机自动切换至 `PlanGuided` 模式：

- **Claude Code**：`TodoWrite` / `TaskCreate` / `TaskUpdate`
- **Antigravity**：`update_steps`
- **Codex**：`update_plan`

状态机维护有序 `PlanItem` 列表、`active_step_index`、`completed_count`、`total_count` 以及每个步骤的起止时间戳。当 Agent 在执行过程中动态拆分或新增步骤时，列表平滑更新并同步触发剩余时间重算（在 UI 上温和标注“计划新增 1 步”）。

#### 第二层：隐式标准阶段自动归类（Implicit Phase Layer）

当 Agent 未输出显式计划时（或作为显式步骤内部的细分标签），根据工具语义与流转上下文自动映射到 5 个标准开发阶段：

| 阶段枚举 | 典型信号（工具名 / 行为特征） | 阶段语义 |
| :--- | :--- | :--- |
| `Exploring` | 读文件、glob/grep 搜索、目录浏览、`git status` / `git log` / `git diff` | 调研代码库、定位上下文 |
| `Planning` | 进入 plan 模式、写设计/计划文件、首次编辑前的较长推理思考 | 制定修改策略与方案 |
| `Coding` | 写入/创建文件、替换/编辑代码块、应用 diff/patch | 编写与重构代码 |
| `Verifying` | 执行测试、构建、类型检查或 lint 命令（`pytest`、`cargo test`、`npm/pnpm test`、`tsc`、`go test`、`ruff`、`eslint` 等） | 运行验证与排查错误 |
| `Summarizing` | 验证通过后或连续无工具调用仅输出最终文本总结 | 汇总改动与交付说明 |

**防抖滞后规则（Hysteresis）**：在 `Coding` 中偶尔读 1 个相关文件（单次 `Exploring` 调用）不立即回退整个主阶段标签，仅更新当前活动子动作；连续 ≥2 次同类别工具调用或关键状态转换（如首次编辑、首次测试）才正式切换主阶段，避免进度条和鲸鱼娘动作频繁闪烁抽搐。

### 4.2 三类正交异常/提醒状态

异常状态独立叠加在阶段之上（不丢失当前所处阶段信息），确保重回正常时能无缝恢复：

1. **`WaitingApproval`（等待审批/输入）**：
   - 触发：收到 `PermissionRequest` / 审批类 `Notification` Hook，或 Transcript 解析出明确确认等待特征。
   - 恢复：收到后续 `ToolStart` / `PromptSubmit` / `ToolEnd` 任意进展事件立即解除。
2. **`Retrying`（报错重试循环）**：
   - 触发：连续 ≥ 2 次 `ToolFail`（测试/构建/命令非零退出），或在 `Verifying` 失败后 ≥ 2 次在相同文件集上反复 `Coding ↔ Verifying`。
   - 计数：记录 `retry_round`（第 N 轮修复），输入 ETA 预测器叠加重试惩罚增量。
3. **`Stalled`（疑似卡死/长时间无响应）**：
   - 触发：无进行中的已知长耗时命令（如 `cargo build --release` 或长测试）且距上次有效事件超过**动态静默阈值**；若有已知命令在运行，则阈值放宽至 `max(动态默认阈值, 命令历史 P80 × 1.8)`，避免把正常大编译误报成卡死。
   - 默认动态静默阈值：`Exploring`/`Coding`/`Summarizing` 默认 60s（若为高思考模型在 `Planning` 阶段放宽至 120s），且随历史同模型思考间隔分布自适应调整。

### 4.3 状态流转图

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Exploring: "PromptSubmit / 读文件搜索"
    Idle --> Planning: "PromptSubmit / 思考与规划"
    Exploring --> Planning: "进入方案设计"
    Exploring --> Coding: "直接开始编辑文件"
    Planning --> Coding: "写入/修改代码"
    Coding --> Verifying: "运行测试/编译/lint"
    Verifying --> Coding: "发现问题进入修改 (retry_round + 1)"
    Verifying --> Summarizing: "验证通过输出总结"
    Coding --> Summarizing: "小改动直接总结"
    Exploring --> Summarizing: "纯问答类任务"
    Summarizing --> Done: "TurnStop / SessionEnd"
    Done --> Idle: "庆祝结束 (15s 后)"

    state "正交异常/提醒状态 (可与任一运行阶段叠加)" as Anomaly {
        WaitingApproval: "等待用户审批/输入"
        Retrying: "报错重试循环"
        Stalled: "长时间静默疑似卡死"
    }

    Exploring --> WaitingApproval: "PermissionRequest"
    Coding --> WaitingApproval: "PermissionRequest"
    Verifying --> WaitingApproval: "PermissionRequest"
    WaitingApproval --> Exploring: "用户响应继续"
    WaitingApproval --> Coding: "用户响应继续"
    WaitingApproval --> Verifying: "用户响应继续"

    Verifying --> Retrying: "连续失败 >= 2 次"
    Retrying --> Summarizing: "修复通过"

    Exploring --> Stalled: "超时无新事件"
    Planning --> Stalled: "超时无新事件"
    Coding --> Stalled: "超时无新事件"
    Verifying --> Stalled: "超出命令 P80 x 1.8 无输出"
    Stalled --> Exploring: "收到新事件恢复"
    Stalled --> Coding: "收到新事件恢复"
    Stalled --> Verifying: "收到新事件恢复"
```

### 4.4 双进度输出契约

每次状态机与 ETA 引擎输出统一的 `SessionProgressView`：

- **`stage_progress`（主视角：当前阶段 / 当前计划步骤）**：
  - `mode`: `"explicit_step"` | `"implicit_phase"`
  - `label`: 如 `"3/6 编写 ETA 预测模块"` 或 `"测试验证 (Verifying)"`
  - `elapsed_ms`: 当前阶段/步骤已耗时
  - `progress_pct`: `0.0..=98.0`（未收到真实结束事件前永不达到 `100%`）
  - `eta_p50_ms`, `eta_p80_ms`, `eta_low_ms`, `eta_high_ms`
  - `is_overrun`: 是否超过初始估算（超过后触发重校准提示）
- **`turn_progress`（副视角：整轮任务总进度）**：
  - `completed_units` / `estimated_total_units`
  - `elapsed_ms`
  - `progress_pct`: `0.0..=98.0`
  - `eta_p50_ms`, `eta_p80_ms`, `eta_low_ms`, `eta_high_ms`
- **`confidence`**: `"high"` | `"medium"` | `"low"`
- **`reason_text`**: 规则生成的可解释中文短句（如“正在运行 `cargo test`（本仓库历史 P50 38s），之后预计还剩 2 步计划”）。

---

## 5. ETA 预测与动态重校准引擎

### 5.1 任务原型与层级平滑回退（Hierarchical Empirical Backoff）

不同任务的耗时差异巨大（纯问答 vs 改单文件 Bug vs 跨文件重构），因此引擎首先基于轻量启发式规则对 Turn 粗分**任务原型（Archetype）**：`qa`（问答调研）、`bugfix`（修复排查）、`feature`（新增功能）、`refactor`（重构迁移）、`unknown`（未知，开局随事件动态更新）。

为在数据稀少时依然稳定、在数据丰富时高度贴合本机习惯，采用 5 层分桶回退：

- **L1**：`(repo_id, agent, model, archetype, stage)` — 最精细的本仓库个性化基线
- **L2**：`(repo_id, stage)` — 同一仓库跨模型/任务类型的通用阶段节奏
- **L3**：`(agent, model, archetype, stage)` — 跨仓库的同模型/工具习惯
- **L4**：`(archetype, stage)` — 任务原型全局统计
- **L5**：内置静态全局先验（Day-0 兜底，如单轮探索 15–45s、编码 30–120s、验证 20–90s 等保守宽区间）

采用 **Empirical Bayes 收缩权重**逐层混合估计（避免小样本剧烈抖动）：

$$w_i = \frac{n_i}{n_i + k}, \qquad \hat{\mu}_i = w_i \cdot \bar{\mu}_i + (1 - w_i) \cdot \hat{\mu}_{i+1}$$

其中样本量 `n_i` 为该分桶（带时间衰减权重，半衰期默认 30 天，使基线能跟随用户项目规模或模型升级自然漂移）的有效样本数，平滑常数 `k = 5`。

### 5.2 命令级耗时基准（Command Signature Baseline）

Shell 命令（编译、测试、安装依赖、Lint）通常是阶段中最大且最可预测的耗时块。引擎对 `Bash` / 终端工具的命令执行归一化（提取 `command_sig`）：

- 剥离具体文件路径、测试函数过滤参数、环境变量前缀与临时目录。
- 保留工具主命令与关键子命令/模式，例如：
  - `cargo test -p deepdeep-core survival::tests` → `cargo test`
  - `pytest tests/api/test_auth.py -k login` → `pytest`
  - `pnpm --filter web build` → `pnpm build`
  - `npm run lint -- --fix` → `npm run lint`
- 按 `(repo_id, command_sig)` 单独维护最近 200 次运行耗时的 P50 / P80 与成功率。一旦捕获到某命令的 `ToolStart`，引擎**立即**将该命令的预期剩余时间纳入当前阶段 ETA；若命令耗时已超过历史 P50，则自动切换到条件生存分析重估。

### 5.3 条件生存概率重校准（永不卡死 99%）

常规线性进度条在超时后往往卡死在 `99% / 剩余 0s`，极具挫败感。DeepDeep 基于**条件生存分布**计算动态剩余时间：

1. **分布拟合**：对同桶历史耗时样本同时保留经验分位数（样本量 ≥ 20 时）并拟合对数正态尾分布 $\ln T \sim \mathcal{N}(\mu, \sigma^2)$（对极端长尾做温和正则限制，防止单次挂起污染整体基线）。
2. **条件剩余分布**：已知当前阶段/命令已经运行了 $t$ 秒且仍未完成，则真实剩余时间分布为：
   $$R(t) = (T - t \mid T > t)$$
   通过条件生存函数 $S(t + \Delta) / S(t)$ 在离散网格上求得条件中位数 $R_{\text{p50}}(t)$ 与条件 80 分位 $R_{\text{p80}}(t)$。
   - **直观效果**：随着 $t$ 接近或超过原 P50，由于长尾任务特征，$R_{\text{p50}}(t)$ 不会归零，而是平滑给出“大概还要多久”（例如：原预计 40s，跑到 45s 还没结束时，动态上调至“重估约 +25–55s”）。
3. **渐近进度映射**：
   $$p(t) = \min\left(p_{\max},\ \frac{t}{t + R_{\text{p50}}(t)}\right) \times 100\%$$
   其中未收到真实完成事件前上限 $p_{\max}$ 固定为 **0.96（隐式阶段）/ 0.98（显式步骤）**；唯有真实收到步骤完成或 `TurnStop` 事件时才跃迁至 `100%`。
4. **显式计划速率因子（Pace Factor）**：
   - 在显式计划模式下，假设已完成前 $m$ 步（总共 $M$ 步），计算前 $m$ 步实际耗时之和与历史先验预测之和的比值，并经阻尼系数（避免前一步极快/极慢造成剧烈震荡）限制在 `[0.4, 2.5]` 区间：
     $$\alpha = \text{clamp}\left(\frac{\sum_{j=1}^m t_j + \lambda}{\sum_{j=1}^m \hat{t}_j + \lambda},\ 0.4,\ 2.5\right)$$
   - 将速率因子 $\alpha$ 乘入剩余 $M - m$ 步的先验预期中，实现“越跑越准”的动态追随。
5. **重试循环惩罚项**：当 `retry_round >= 1` 时，叠加同仓库历史平均单轮修复增量 $\Delta_{\text{retry}}$（冷启动先验默认每轮 `+45s–90s`），并在理由文案中明确提示“进入第 2 轮测试修复，已上调预估”。

### 5.4 诚实区间与置信度评级

| 置信度 | 判定条件 | UI 展示风格示例 |
| :--- | :--- | :--- |
| `high` | 命中 L1/L2 且有效样本 `n >= 15`，区间相对宽度 `(high - low) / p50 <= 0.6` | 主值：`约 1m 20s`（悬停看区间 `1m–1m 50s`） |
| `medium` | 命中 L1–L3 且 `n >= 5`，或处于显式计划前 2 步 | 诚实短区间：`1–2.5m` |
| `low` | 冷启动 / 命中 L4–L5 / 重试循环波动大 / 超时重校准中 | 诚实宽区间：`2–5m（校准中）` |

**可解释预测理由模板（规则生成，零延迟零成本）**：
- 正常命令执行：`正在运行 cargo test（本项目历史 P50 38s），之后还剩 2 步计划`
- 显式计划加速：`前 2 步比平时快 28%，剩余 3 步按新节奏预估`
- 隐式阶段冷启动：`当前仓库暂无足够样本，参考同原型历史中位数估算`
- 超时重校准：`已超出原预计 +18s，按历史长尾分布重估，可能包含复杂排查`
- 重试循环：`连续失败进入第 2 轮修复，已叠加历史修复均值 +1m 10s`

### 5.5 可选轻量 LLM / Ollama 语义辅助

默认**关闭**，保持 100% 纯本地统计、零网络调用与零费用。用户可在设置页主动启用以下任一通道（推荐优先使用本地 Ollama）：

- **本地 Ollama**：如 `http://127.0.0.1:11434`，选用极轻量快模型（如 `qwen`/`llama`/`gemma` 小参数量版本）。
- **自定义 OpenAI 兼容快模型 API**：仅在用户填入 Endpoint 与 Key 并勾选知情同意后启用。

**严格触发边界（绝不在每次工具调用时请求 LLM）**：
1. **开局任务定级**（每轮 Turn 最多 1 次）：仅在收到复杂 `PromptSubmit` 时判断任务原型与复杂度乘子（`simple` / `medium` / `large`，输出严格 JSON Schema，乘子限制在 `[0.6, 2.2]`）。
2. **异常原因归纳**（进入 `Stalled` 或 `retry_round >= 2` 时最多 1 次）：基于最近 5 条脱敏事件摘要生成一句更易懂的中文诊断说明。
3. **容错与降级**：硬超时 `4s`、并发上限 `1`、每会话冷却时间 `60s`；超时、格式非法或失败时无缝回退纯本地规则结果，界面绝不卡顿报错。

### 5.6 在线校准与准确度度量

每次阶段进度刷新（或关键跃迁点，如阶段启动、中点、超时重算、命令开始）向 SQLite 的 `prediction_snapshots` 写入一条预测快照。任务或阶段真正结束后，异步回填 `actual_remaining_ms`，用于看板持续评估：

- **MAE（平均绝对误差）**：评估整体偏离秒数。
- **P80 区间覆盖率**：检验 `actual_remaining_ms <= eta_p80_ms` 的真实命中比例是否稳定在 75%–85%（若显著偏低则自动校准膨胀系数）。
- **一键离线重训**：在设置/分析页支持随时基于本地完整归档轨迹重新计算全部分桶分布与衰减权重。

---

## 6. 纯本地完整归档与隐私安全设计

### 6.1 存储原则

按照已对齐的产品原则，DeepDeep 采用 **纯本地完整归档**：

- **零遥测、零云端同步、默认零外网请求**：本机完整保留任务摘要与结构化事件轨迹，便于深度复盘问题链路与日后重新训练更精细的预测模型。
- **本地 SQLite + WAL 模式**：使用 `rusqlite`（或 `sqlx`）启用 `PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;`，读写分离 + 后台独立写线程按批（如 50ms 或 32 条）异步落盘，避免高频日志阻塞 HUD 状态推送。
- **各平台标准存储路径**：
  - macOS：`~/Library/Application Support/dev.deepdeep.app/deepdeep.db`
  - Windows：`%APPDATA%\DeepDeep\deepdeep.db`
  - Linux：`~/.local/share/deepdeep/deepdeep.db`

### 6.2 核心 SQLite 表结构（DDL）

```sql
CREATE TABLE IF NOT EXISTS sessions (
    session_id          TEXT PRIMARY KEY,
    parent_session_id   TEXT,
    agent               TEXT NOT NULL,          -- claude_code / codex / antigravity / custom
    host_app            TEXT NOT NULL,          -- terminal / orca / codex_desktop / antigravity_*
    model               TEXT,
    repo_id             TEXT,                   -- git-common-dir 归一化仓库标识
    cwd                 TEXT,
    branch              TEXT,
    title               TEXT,                   -- 任务短标题
    source_path         TEXT,                   -- 原始 transcript 文件路径（若来自文件）
    source_pid          INTEGER,
    status              TEXT NOT NULL,          -- running / waiting / stalled / done / archived
    started_at_ms       INTEGER NOT NULL,
    last_event_at_ms    INTEGER NOT NULL,
    ended_at_ms         INTEGER,
    is_backfilled       INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS turns (
    turn_id             TEXT PRIMARY KEY,
    session_id          TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
    turn_index          INTEGER NOT NULL,
    prompt_summary      TEXT,                   -- 任务指令摘要
    archetype           TEXT NOT NULL DEFAULT 'unknown', -- qa / bugfix / feature / refactor / unknown
    complexity_factor   REAL NOT NULL DEFAULT 1.0,
    plan_mode           TEXT NOT NULL DEFAULT 'implicit', -- explicit / implicit
    plan_snapshot_json  TEXT,                   -- 最新显式计划清单 JSON
    retry_rounds        INTEGER NOT NULL DEFAULT 0,
    started_at_ms       INTEGER NOT NULL,
    ended_at_ms         INTEGER,
    duration_ms         INTEGER,
    outcome             TEXT                    -- completed / aborted / error
);

CREATE TABLE IF NOT EXISTS stage_spans (
    span_id             INTEGER PRIMARY KEY AUTOINCREMENT,
    turn_id             TEXT NOT NULL REFERENCES turns(turn_id) ON DELETE CASCADE,
    session_id          TEXT NOT NULL,
    repo_id             TEXT,
    agent               TEXT NOT NULL,
    model               TEXT,
    archetype           TEXT NOT NULL,
    stage_kind          TEXT NOT NULL,          -- explicit_step / exploring / planning / coding / verifying / summarizing
    stage_label         TEXT NOT NULL,
    step_index          INTEGER,
    retry_round         INTEGER NOT NULL DEFAULT 0,
    started_at_ms       INTEGER NOT NULL,
    ended_at_ms         INTEGER,
    duration_ms         INTEGER,
    tool_count          INTEGER NOT NULL DEFAULT 0,
    fail_count          INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS events (
    event_id            TEXT PRIMARY KEY,
    session_id          TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
    turn_id             TEXT,
    event_type          TEXT NOT NULL,
    ingest_channel      TEXT NOT NULL,          -- transcript / hook / http_api / simulator
    raw_tool            TEXT,
    command_sig         TEXT,
    summary             TEXT NOT NULL,
    payload_json        TEXT NOT NULL,          -- 完整结构化事件载荷（经本地常见秘钥正则脱敏）
    timestamp_ms        INTEGER NOT NULL,
    duration_ms         INTEGER
);

CREATE TABLE IF NOT EXISTS command_stats (
    repo_id             TEXT NOT NULL,          -- 全局兜底使用 '__global__'
    command_sig         TEXT NOT NULL,
    sample_count        INTEGER NOT NULL DEFAULT 0,
    success_count       INTEGER NOT NULL DEFAULT 0,
    p50_ms              INTEGER,
    p80_ms              INTEGER,
    mean_log_ms         REAL,
    std_log_ms          REAL,
    recent_samples_json TEXT NOT NULL,          -- 滚动保留最近 200 条耗时样本
    updated_at_ms       INTEGER NOT NULL,
    PRIMARY KEY (repo_id, command_sig)
);

CREATE TABLE IF NOT EXISTS prediction_snapshots (
    snapshot_id         INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id          TEXT NOT NULL,
    turn_id             TEXT NOT NULL,
    span_id             INTEGER,
    scope               TEXT NOT NULL,          -- stage / turn
    bucket_level        TEXT NOT NULL,          -- L1 / L2 / L3 / L4 / L5
    confidence          TEXT NOT NULL,          -- high / medium / low
    elapsed_ms          INTEGER NOT NULL,
    pred_p50_ms         INTEGER NOT NULL,
    pred_p80_ms         INTEGER NOT NULL,
    pred_low_ms         INTEGER NOT NULL,
    pred_high_ms        INTEGER NOT NULL,
    reason_text         TEXT NOT NULL,
    actual_remaining_ms INTEGER,                -- 阶段/Turn 结束后回填
    created_at_ms       INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_events_session_ts ON events(session_id, timestamp_ms);
CREATE INDEX IF NOT EXISTS idx_spans_bucket ON stage_spans(repo_id, agent, model, archetype, stage_kind, started_at_ms);
CREATE INDEX IF NOT EXISTS idx_snapshots_turn ON prediction_snapshots(turn_id, scope);
```

此外维护轻量辅助表 `backfill_cursors (file_path PRIMARY KEY, inode, file_size, mtime_ms, byte_offset, last_scanned_at_ms)` 用于增量断点续读。

### 6.3 隐私、安全与数据可控性

- **回环服务安全**：本地 HTTP 端口仅监听 `127.0.0.1`（绝不监听 `0.0.0.0`），强制校验本地随机 Bearer Token 并拒绝非预期 Origin 浏览器跨域请求。
- **可选秘钥正则过滤**：入库前默认启用轻量常见凭据掩码（如 `sk-...`、`ghp_...`、`Bearer ...` 等明显 API Key 模式替换为 `[REDACTED]`），在保留完整复盘价值的同时降低本地误存明文密钥风险（用户可在设置页调整开关）。
- **迁移与清理**：支持一键导出/导入 SQLite 快照或打包备份（换机可完整迁走“养熟”的预测基线）；提供按项目/时间清理旧事件与数据库容量上限软提醒（默认提示阈值 500MB，支持仅保留统计与摘要、清理明细 `events`）。
- **外发边界透明提示**：唯有用户手动开启“外部云端快模型辅助”时才存在网络请求，界面显式注明外发内容仅为裁剪后的任务/异常短摘要（不含代码正文与历史库）；推荐使用本地 Ollama 维持 100% 离线。

---

## 7. 桌面 HUD 交互、多 Agent 并行队列与五大增强功能

### 7.1 Tauri v2 多窗口架构

| 窗口 / 组件 | 默认状态 | 关键属性与生命周期 |
| :--- | :--- | :--- |
| **悬浮 HUD 窗口（`hud`）** | 活跃任务时自动显示，全部空闲超 15s 后淡出隐藏至托盘（可设为常驻显示） | 透明背景、无边框、`alwaysOnTop`、不抢焦点（`focus: false`）、不占任务栏/Dock（`skipTaskbar: true`）、跨虚拟桌面可见（macOS 支持全屏空间跟随可选开关）、支持鼠标拖拽与贴边吸附、紧凑态与展开态按内容平滑动态 `setSize` |
| **原生系统托盘（Tray）** | 应用启动即常驻 | 图标带微型状态点（运行中/等审批/异常/空闲）；菜单包含：显示/隐藏 HUD、切换免打扰、打开历史分析看板、开启/关闭模拟演示模式、设置、退出 |
| **历史分析与设置窗口（`dashboard`）** | 懒加载（未打开时不占用 WebView 内存） | 标准圆角桌面窗口，关闭时直接销毁 WebView 释放内存，再次打开时瞬时从 SQLite 拉取数据 |

### 7.2 智能焦点多任务调度算法

当多个 Agent（例如在 Orca 里并行 4 个 worktree 任务）同时运行时，HUD 默认保持**单个紧凑焦点胶囊 + 一只鲸鱼娘小 Bot**，主槽位自动展示得分最高的任务（除非用户手动 Pin 钉住了某个任务）：

| 优先级状态 | 基础分 | 调度逻辑 |
| :--- | :--- | :--- |
| `WaitingApproval` | `100` | 最急需人工介入，立刻顶上主槽位并触发动画/提醒 |
| `Stalled` | `85` | 疑似卡死需要排查 |
| `Retrying` | `75` | 正在报错重试循环中，可能很快需要干预 |
| `FinishingSoon` | `65` | 预测 `eta_p50_ms < 20s` 且置信度非低，提前露出方便准备验收 |
| `Running` | `50` | 正常执行中，同分按最近活跃时间 `last_event_at_ms` 倒序 |
| `RecentlyDone` | `30` | 刚完成，保留 15s 撒花庆祝态后降级或移出活跃队列 |
| `Idle` | `0` | 无任务时自动退回托盘 |

**防抖切换（Anti-Thrash）**：两个 `Running` 状态任务之间仅靠活跃时间切换时，至少保留 **5 秒** 最小驻留时间，防止主槽位随两个 Agent 交替打日志来回跳变；高优先级异常态（`WaitingApproval` / `Stalled`）可立即抢占。

**界面层级**：
- **紧凑胶囊态**（约 `340 × 64 px`）：左侧 Q 版鲸鱼娘小 Bot（略微探出胶囊边缘增加萌感），右侧两行紧凑信息：
  - 上行：`[Agent 图标 · 宿主/分支短标签]` + 当前阶段/步骤名称 + 诚实 ETA（如 `1–2m`）+ 并行角标（如 `+3` 与迷你状态色点）。
  - 下行：双层细进度条（主条为当前阶段进度，底部极细副条为本轮总进度；`WaitingApproval` 变琥珀色脉动，`Retrying`/`Stalled` 变珊瑚橙，`Done` 变海蓝色闪光）。
- **悬停/点击展开态**（自适应高度）：
  - **队列 tab / 区块**：列出所有活跃 Agent（来源图标、宿主标签如 `Orca` / `Codex` / `Antigravity`、仓库与分支、阶段进度、ETA、`Pin` 钉住按钮、点击一键唤起窗口）。
  - **详情 tab / 区块**：当前选中任务的预测拆解与步骤时间轴（见 7.3 第 2 项）。

### 7.3 五大增强功能落地方案

#### 1. 关键节点通知与轻提示音
- **触发事件**：`TurnStop`（完成）、`WaitingApproval`（等待审批）、`Stalled`（疑似卡住）、`Retrying`（连续失败重试达到第 2 轮）。
- **提醒形式**：调用原生系统通知 + 内置轻量水泡/鲸鸣提示音（Web Audio 合成或轻量 OGG/WAV 资源，体积 < 50KB）。
- **克制策略**：支持总静音、免打扰（DND）开关、定时免打扰时段、按事件类型单独开关；同一会话同类型提醒设置冷却期（如 60s）避免刷屏；如果用户当前正在聚焦对应的 Agent 窗口，可选自动跳过系统弹窗通知。

#### 2. 预测拆解详情面板
- 显式步骤列表（勾选/进行中/待执行/新增标记，显示每步已耗时或预期耗时）或 5 阶段时间轴。
- **对比可视化条**：当前阶段已耗时 vs 本仓库历史 P50 / P80 刻度线标记（直观看出当前是快了还是慢了）。
- **预测依据卡片**：展示命中层级（如“本仓库个性化 L1”或“全局兜底 L5”）、有效样本量、置信度徽章与中文一句理由（以及开启可选 LLM 后的补充诊断标签）。
- 同类历史任务 Top 3 快速参考（点击可直接跳进独立分析窗口复盘）。

#### 3. 点击任务一键唤起对应窗口
点击队列项或详情页的“跳转窗口”按钮，Rust 侧 `window_focus` 按平台策略将目标终端/ADE 拉至前台：

| 平台 | 实现策略 | 降级与权限处理 |
| :--- | :--- | :--- |
| **macOS** | 优先按 `host_app` 匹配 Bundle ID（Antigravity、Codex、Orca、iTerm2、Terminal、Warp、Ghostty、VS Code）；再通过 AppleScript / Accessibility API 匹配包含 `branch` / `repo_name` / `cwd` 末段的窗口标题并置前 | 若未授予 macOS 辅助功能（Accessibility）权限，仅激活对应 App 并弹出一次性引导卡片提示如何授权（不崩溃、不弹窗轰炸） |
| **Windows** | 使用 Win32 API `EnumWindows` 遍历顶层窗口，优先按 `source_pid` 进程树向上回溯匹配，次选进程名 + 窗口标题模糊匹配（分支/仓库名），调用 `ShowWindow` + `SetForegroundWindow` | 若前台焦点锁定受限，使用 `AttachThreadInput` 温和提示或触发任务栏闪烁 |
| **Linux** | X11 环境调用 `wmctrl` / `xdotool` 按 PID 或窗口标题切换；Wayland 环境检测合成器类型并尝试 D-Bus / `xdg-open` 目录兜底 | 无法精确切窗时复制会话信息并发送轻量提示 |

#### 4. 独立历史统计与瓶颈分析看板
- **全局筛选**：按项目（归一化 `repo_id`）、Agent、模型、时间范围（7 天 / 30 天 / 90 天 / 全部）交叉筛选。
- **四大核心视图**：
  1. **阶段耗时占比**：展示各项目在 `Exploring / Planning / Coding / Verifying / Summarizing` 上的平均时间分布，识别时间到底花在写代码还是跑测试。
  2. **最慢命令排行**：基于 `command_stats` 展示 P50/P80 最耗时命令及失败率（例如直观暴露某仓库 `pytest` 常耗时 90s 且重试率高）。
  3. **预测准确度复盘**：展示随时间变化的 MAE 曲线与 P80 区间覆盖率，验证预测引擎是否越用越准，附带“一键重新训练本地基线”按钮。
  4. **历史任务轨迹回放**：直接检索本地完整归档的 `sessions` / `turns` / `events`，按时间轴回看任意历史任务每一步的决策、命令与耗时偏差。

#### 5. 小 Bot 桌面微互动与全局快捷键
- **戳一戳互动**：点击/双击小 Bot 触发 `poked` 表情动作与随机气泡台词（会感知当前状态，例如跑测试时被戳会说“别晃啦，测试快出结果了！”）。
- **拖拽物理反馈**：拖动悬浮条时小 Bot 自动切换为 `dragging` 悬空/扑腾游泳姿态，松手时弹性归位。
- **贴边半隐藏（Edge Peek）**：将 HUD 拖至屏幕左/右/顶部边缘时自动磁吸隐藏主胶囊，只探出鲸鱼娘半个小脑袋与微型呼吸灯色点；鼠标移入边缘立即丝滑滑出完整进度条。
- **全局快捷键**：默认 `Cmd + Shift + D`（macOS）/ `Ctrl + Shift + D`（Windows/Linux）一键显隐悬浮 HUD，支持在设置页自定义改键。

---

## 8. Q 版二次元鲸鱼娘小 Bot 与开放皮肤包规范

### 8.1 默认内置原创角色

内置原创 **深潜 Q 版二次元鲸鱼娘**（深海蓝渐层发色、迷你鲸尾与水手领发饰、柔和像素级矢量描边）：

- **底层实现**：分层矢量 SVG（拆分为头饰/眼睛眨眼层、身体呼吸层、手臂道具层、鲸尾摆动层、气泡/粒子特效层），配合 CSS transform / GPU 合成动画。
- **性能守卫**：
  - 仅使用合成层属性（`transform`、`opacity`），避免触发浏览器重排。
  - 当 HUD 处于隐藏态、屏幕锁定或无活跃任务且进入休眠超过 30s 时，自动暂停 CSS/RAF 循环，确保后台常驻 CPU 趋近于 `0%`。

### 8.2 状态 → 动作与视觉反馈映射表

| 状态 ID | 触发条件 | 鲸鱼娘动作表现 | 配套色调/微特效 | 默认气泡台词示例 |
| :--- | :--- | :--- | :--- | :--- |
| `idle_sleep` | 全部 Agent 空闲 | 趴着眯眼打盹、胸口慢速呼吸、头顶缓慢吐小泡泡 | 柔和深海靛蓝 | “深潜待命中…zzZ” |
| `exploring` | `Exploring` 阶段 | 戴上小圆框眼镜、手里翻看代码卷轴/探照灯左右寻宝 | 青蓝微光 | “正在代码海洋里捞线索~” |
| `planning` | `Planning` 阶段 | 托腮思考、鲸尾轻点、头顶亮起小星光/气泡灯泡 | 淡紫星芒 | “理一下思路，准备下潜！” |
| `coding` | `Coding` 阶段 | 干劲十足疯狂敲迷你键盘、小尾巴欢快摆动 | 蔚蓝电光 + 飘字粒子 | “噼里啪啦赶工中！” |
| `verifying` | `Verifying` 阶段 | 戴护目镜紧张盯测试仪/摇晃小试管 | 薄荷绿 ↔ 琥珀 | “跑测试啦，千万全绿！” |
| `waiting_approval` | `WaitingApproval` | 凑近屏幕前轻轻敲窗、举起小感叹号牌子招手 | 琥珀黄呼吸光环 | “主人！这里等你拍板呢~” |
| `retrying_stalled` | `Retrying` 或 `Stalled` | 脸颊冒大汗珠、有点晕乎乎地扑腾水花修 Bug / 张望 | 珊瑚橙抖动 | “哎呀卡了一下，我再试试！” |
| `celebrating` | `Done`（保留 15s） | 开心跃起转圈、撒出蓝色水花与星星彩带 | 天蓝渐变高亮 | “搞定收工，漂漂亮亮！” |
| `poked`（互动） | 用户点击/双击小 Bot | 眯眼害羞/嘟嘴小跳一下 | 爱心/水花 | 随当前状态动态抽取 |
| `dragging`（互动） | 用户拖拽悬浮条 | 像漂浮在水流里一样轻轻晃动尾巴 | 轻微失重摆动 | “哇~要去哪片海域？” |
| `edge_peek`（互动） | 吸附在屏幕边缘隐藏 | 只探出半个小脑袋与耳朵悄悄偷看 | 极简状态光点 | 悬停滑出后恢复 |

### 8.3 开放皮肤包规范（Custom Skin Pack Spec）

为了让用户后续可以零代码替换为画师约稿或任何喜欢的二次元角色，定义如下开放皮肤包格式。皮肤包是一个本地文件夹或 `.ddskin`（ZIP 压缩包），导入后解压至 `<AppData>/skins/<skin_id>/` 并支持实时热切换：

```text
my-custom-whale/
├── skin.json
├── preview.png
├── assets/
│   ├── idle_sleep.webp
│   ├── coding.apng
│   ├── waiting_approval.gif
│   └── spritesheet_exploring.png
└── sfx/
    ├── done.wav
    └── approval.wav
```

**`skin.json` Schema 示例**：

```json
{
  "schema_version": 1,
  "id": "my-custom-whale",
  "name": "深海晴空鲸鱼娘",
  "author": "DeepDeep Community",
  "version": "1.0.0",
  "renderer": "mixed",
  "default_size": { "width": 72, "height": 72 },
  "anchor": "bottom-center",
  "states": {
    "idle_sleep": {
      "type": "webp",
      "src": "assets/idle_sleep.webp",
      "loop": true
    },
    "exploring": {
      "type": "spritesheet",
      "src": "assets/spritesheet_exploring.png",
      "frame_width": 128,
      "frame_height": 128,
      "frames": 8,
      "fps": 10,
      "loop": true
    },
    "coding": {
      "type": "apng",
      "src": "assets/coding.apng",
      "loop": true
    },
    "waiting_approval": {
      "type": "gif",
      "src": "assets/waiting_approval.gif",
      "loop": true
    }
  },
  "fallback_state": "idle_sleep",
  "dialogues": {
    "poked": ["别戳啦，尾巴要打结了！", "在认真帮你盯着进度呢~"],
    "waiting_approval": ["主人快来看看这里~"],
    "celebrating": ["任务完成！摸摸头！"]
  },
  "sfx": {
    "done": "sfx/done.wav",
    "waiting_approval": "sfx/approval.wav"
  }
}
```

- 支持 `type` 类型：`svg-rig`（内置或符合命名层的 SVG 骨架）、`spritesheet`（PNG 横向雪碧图）、`webp`、`gif`、`apng`。
- **安全与健壮性**：导入时严格校验 ZIP 解压路径防目录穿越（Zip Slip），限制单包体积（如 ≤ 30MB）与禁止脚本型资源；缺省某个状态时自动回退至 `fallback_state` 或默认内置皮肤的对应动作；通过 Tauri 的安全 `asset:` 协议加载本地静态资源，不开放任意文件系统读权限。

---

## 9. Tauri IPC 通信协议与内置模拟演示模式

### 9.1 Tauri Commands（前端 → Rust）

| Command 名称 | 参数 | 返回值 | 说明 |
| :--- | :--- | :--- | :--- |
| `get_hud_snapshot` | 无 | `HudSnapshot` | 初始化或重连时拉取当前活跃队列、焦点任务与配置摘要 |
| `pin_session` | `session_id: Option<String>` | `()` | 手动钉住或取消钉住主焦点槽位 |
| `dismiss_session` | `session_id: String` | `()` | 暂时从 HUD 活跃视图隐藏某个会话（不影响后台记录） |
| `focus_session_window` | `session_id: String` | `FocusResult` | 一键唤起对应终端 / Codex / Antigravity / Orca 窗口 |
| `set_hud_mode` | `mode: "compact" \| "queue" \| "detail" \| "edge_peek"` | `()` | 驱动窗口按安全边界平滑调整物理尺寸 |
| `get_analytics` | `filter: AnalyticsFilter` | `AnalyticsReport` | 看板查询阶段占比、慢命令排行、MAE/P80 命中率 |
| `list_history_sessions` | `query: HistoryQuery` | `PagedSessions` | 历史任务检索与轨迹回放入口 |
| `get_session_trace` | `session_id: String` | `SessionTrace` | 拉取单次会话的完整归档 `turns` / `stage_spans` / `events` |
| `retrain_baseline` | 无 | `RetrainSummary` | 基于本地 SQLite 完整归档立即重算分桶先验与命令基准 |
| `install_hooks` / `uninstall_hooks` | `target: "claude_code" \| "antigravity" \| "codex"` | `HookInstallResult` | 一键备份、合并安装或安全回滚原生 Hooks |
| `list_skins` / `import_skin_pack` / `set_active_skin` | 皮肤包路径或 `skin_id` | `SkinManifest` | 皮肤包校验导入与热切换 |
| `update_settings` | `patch: SettingsPatch` | `Settings` | 更新通知、免打扰、快捷键、LLM 辅助、存储上限等设置 |
| `export_archive` / `import_archive` | 目标文件路径 | `ArchiveOpResult` | 本地数据库一键备份导出/迁移导入 |
| `set_demo_mode` | `enabled: bool, scenario?: String` | `()` | 开启/关闭或切换内置模拟演示场景 |

### 9.2 Tauri Events（Rust → 前端推送）

为避免 Agent 高频打印日志时反复刷新 WebView 造成 CPU 飙升，Rust 侧对状态变更实施 **节流与合并（默认 250ms–500ms tick 窗口，关键状态跃迁如 `WaitingApproval` / `TurnStop` 立即穿透推送）**：

- `hud:state_updated`：推送最新的 `HudSnapshot`（含智能焦点 `focus_session_id`、排序后的队列、`StageProgressView`、`TurnProgressView`）。
- `hud:alert`：推送关键提醒事件（`kind`: `done` / `waiting_approval` / `stalled` / `retrying`，含标题、短句及建议音效）。
- `backfill:progress`：推送冷启动历史扫描进度（`scanned_files` / `total_files` / `imported_sessions`）。
- `skin:changed`：皮肤包切换或热更新通知。

### 9.3 内置模拟演示模式（Simulator / Demo Mode）

在 `deepdeep-core/src/simulator.rs` 中内置零副作用的虚拟事件流生成器（写入独立内存态或可一键清理的 `ingest_channel = Simulator` 标记，**绝不污染真实历史预测基线**）。提供 5 个预设演示场景，既方便开发期快速验收 UI/动画，也让新用户在暂未启动 Agent 时能第一时间体验全部特性：

1. **单任务顺畅流**：模拟显式 5 步计划从 `Exploring → Planning → Coding → Verifying → Summarizing → Celebrating` 完整闭环。
2. **Orca 多 worktree 并行**：同时模拟 3–4 个归属同一仓库不同分支的 Claude Code / Codex 任务并行推进，演示智能焦点切换与 `+N` 展开队列。
3. **等待审批抢占**：在正常任务运行途中突然切入另一个任务的 `WaitingApproval`，验证优先级抢占、鲸鱼娘敲窗动作与通知音效。
4. **测试失败重试 & 超时重校准**：模拟 `pytest` 连续失败进入 `retry_round = 2` 以及原预计 40s 超时后平滑重估且进度条不卡死 99%。
5. **长时间静默疑似卡死**：演示超过动态静默阈值后切换至 `Stalled` 预警，再收到新事件平滑恢复。

---

## 10. 工程风险、跨平台陷阱与应对策略

| 风险类别 | 具体隐患 | 应对策略 |
| :--- | :--- | :--- |
| **透明置顶窗差异** | macOS 透明圆角阴影伪影、需要 `macOSPrivateApi` 实现不抢焦点及全屏空间跟随；Windows WebView2 在透明窗口偶发白闪、边框残留或 `SetWindowPos` 意外抢夺编辑器焦点 | 初始化阶段固定窗口透明样式与 `backgroundColor: [0,0,0,0]`；macOS 启用 `macOSPrivateApi` 并关闭系统原生阴影由 CSS 绘制柔和光晕；Windows 禁用窗口激活标志（`WS_EX_NOACTIVATE`），并通过系统托盘保留可恢复入口 |
| **Agent 日志格式演进** | Claude Code、Codex、Antigravity 版本迭代频繁，字段名或目录结构可能随时变更 | 全部适配器采用防御性解析（未知字段静默忽略、缺失字段安全回退默认值、错误行仅计数跳读不中断整文件监听）；在 `fixtures/` 中沉淀多版本真实脱敏样本作为 CI 回归测试集 |
| **超大输出日志冲击** | Agent 运行构建/测试时单行 JSONL 可能达到数 MB，高频追加易造成 IO 和内存尖峰 | 读取器强制单行解析字节上限保护（如超出 1MB 时只提取头部关键元信息与类型标记，跳过巨型输出正文）；使用固定容量缓冲和 `notify` 合并窗口防抖 |
| **跨平台切窗与权限** | macOS 需辅助功能（Accessibility）权限才能精确切换终端/IDE 特定窗口；Linux Wayland 严格限制窗口置前 | macOS 权限未授予时优雅降级为仅激活目标 App 并提示授权路径；Windows 结合 PID 树向上查找与标题匹配提高命中率；Linux 自动检测 `XDG_SESSION_TYPE` 走不同分支 |
| **多屏与 DPI 缩放** | 外接显示器热插拔、混合 DPI（Retina 2x + 普通 1080p）易导致贴边半隐藏坐标越界或悬浮条飞出屏幕 | 每次 `display_changed` 或显示 HUD 时重新校验窗口坐标是否落在任一可用显示器工作区内（考虑任务栏/菜单栏安全边距），越界自动吸附回主屏右上角 |
| **本地数据库膨胀** | “纯本地完整归档”长期运行半年后，`events` 表可能积累大量记录 | 为索引字段合理建表并使用 WAL；设置页提供数据库体积实时查看、按天数清理明细（保留统计汇总桶）与软上限提醒，确保查询分析看板始终保持毫秒级响应 |

---

## 11. 分阶段实施路线图（V1 里程碑拆解）

### Milestone 1：核心引擎与本地数据层（`deepdeep-core`）
- 初始化 Rust Workspace 与 Tauri v2 基础项目骨架（不引入多余依赖）。
- 落地 `storage` SQLite WAL 层与 6 张核心表迁移逻辑。
- 实现 `AgentEvent` 模型与 Claude Code / Codex / Antigravity 适配器 + Orca worktree 归一化关联 + `fixtures/` 回归测试。
- 实现 `watcher`（增量 tail）与 `backfill`（冷启动低优先级历史扫描）。
- 实现双层自适应阶段状态机、三类正交异常检测、命令归一化基准与条件生存分析 ETA 预测器。
- 达成标准：`cargo test -p deepdeep-core` 全绿，能直接解析真实/样本 JSONL 回放并输出稳定合理的阶段进度与区间 ETA。

### Milestone 2：悬浮 HUD、鲸鱼娘小 Bot 与演示闭环
- 搭建 Tauri v2 透明置顶无边框悬浮 HUD 窗口、系统托盘与全局快捷键。
- 实现智能焦点调度算法、紧凑胶囊双进度条、展开式并行任务队列与 `Pin` 钉住功能。
- 完成原创 Q 版二次元鲸鱼娘分层矢量 SVG 动画（8 种核心状态 + 3 种互动动作）与 `skin.json` 开放皮肤包校验加载器。
- 接入内置模拟演示模式（5 套预设场景）与贴边半隐藏（Edge Peek）体验。
- 达成标准：零外部 Agent 依赖下即可通过模拟模式流畅验收全部视觉状态、动画切换、超时重校准与多任务抢占交互。

### Milestone 3：五大增强体验与生态深度集成
- 完成 `127.0.0.1` 本地 HTTP Ingest 服务与 Claude Code / Antigravity / Codex 一键 Hooks 安装/备份/回滚器。
- 完成关键节点原生系统通知、免打扰与轻提示音。
- 完成分平台窗口唤起器（macOS / Windows / Linux）。
- 完成展开态预测拆解详情与懒加载独立历史分析/瓶颈复盘/设置窗口（含 MAE / P80 命中率图表、完整轨迹回放、导入导出迁移）。
- 接入默认关闭的可选 Ollama / 快模型 API 语义辅助模块。
- 达成标准：真实日常使用中开启 Hooks 或纯监听均能端到端稳定工作并形成准确度闭环。

### Milestone 4：跨平台打磨与发布
- 在 macOS（Apple Silicon/Intel）、Windows 11 与 Linux 上完成透明窗口、多屏混合 DPI、低内存与空闲 < 1% CPU 专项调优。
- 编写 GitHub Actions 三端自动构建、测试与打包流水线。
- 收集真实多日样本校验 P80 区间覆盖率与默认 L5 先验，固化 V1.0 正式发布基线。
