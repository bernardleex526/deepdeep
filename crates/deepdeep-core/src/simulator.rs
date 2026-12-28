//! Built-in zero-side-effect simulator generating synthetic [`AgentEvent`] streams for
//! all 5 preset demo scenarios in DESIGN.md Section 9.3:
//!
//! 1. [`DemoScenario::SingleSmooth`] — 5-step explicit plan `Exploring -> Planning -> Coding -> Verifying -> Summarizing -> Celebrating`
//! 2. [`DemoScenario::OrcaParallel`] — 4 concurrent Orca worktree sessions sharing one `repo_id`
//! 3. [`DemoScenario::ApprovalPreempt`] — urgent `WaitingApproval` preempting a running task
//! 4. [`DemoScenario::RetryOverrun`] — `pytest` retry loop (`retry_round = 2`) + overrun survival recalibration
//! 5. [`DemoScenario::StalledRecovery`] — silence past dynamic stall threshold -> `Stalled` -> smooth recovery
//!
//! All emitted events carry [`IngestChannel::Simulator`] so they never pollute real
//! historical ETA baselines or SQLite archives.

use serde_json::json;

use crate::event::{
    AgentEvent, AgentKind, EventType, HostApp, IngestChannel, PlanItem, PlanItemStatus,
    CURRENT_SCHEMA_VERSION,
};
use crate::types::DemoScenario;

#[derive(Debug, Clone)]
struct ScriptedEvent {
    offset_ms: i64,
    event: AgentEvent,
}

/// Synthetic event stream generator for demo/preview mode.
#[derive(Debug, Clone)]
pub struct Simulator {
    scenario: DemoScenario,
    start_time_ms: i64,
    script: Vec<ScriptedEvent>,
    cursor: usize,
    finished: bool,
}

impl Simulator {
    /// Starts a new simulator for `scenario` anchored at `start_time_ms`.
    pub fn new(scenario: DemoScenario, start_time_ms: i64) -> Self {
        let script = build_scenario_script(scenario, start_time_ms);
        let finished = script.is_empty();
        Self {
            scenario,
            start_time_ms,
            script,
            cursor: 0,
            finished,
        }
    }

    /// Resets the simulator to a new `scenario` and `start_time_ms`.
    pub fn reset(&mut self, scenario: DemoScenario, start_time_ms: i64) {
        *self = Self::new(scenario, start_time_ms);
    }

    /// Returns all 5 built-in preset scenarios in DESIGN.md Section 9.3 order.
    pub fn all_scenarios() -> [DemoScenario; 5] {
        [
            DemoScenario::SingleSmooth,
            DemoScenario::OrcaParallel,
            DemoScenario::ApprovalPreempt,
            DemoScenario::RetryOverrun,
            DemoScenario::StalledRecovery,
        ]
    }

    /// Returns the active demo scenario.
    pub fn scenario(&self) -> DemoScenario {
        self.scenario
    }

    /// Returns the anchor timestamp used when this simulator started.
    pub fn start_time_ms(&self) -> i64 {
        self.start_time_ms
    }

    /// Returns the total timeline duration in milliseconds for the active scenario.
    pub fn total_duration_ms(&self) -> i64 {
        self.script.last().map(|s| s.offset_ms).unwrap_or(0)
    }

    /// Advances virtual/wall time to `now_ms`, draining all synthetic [`AgentEvent`]s scheduled
    /// up to and including `now_ms`.
    pub fn advance(&mut self, now_ms: i64) -> Vec<AgentEvent> {
        let mut emitted = Vec::new();
        while self.cursor < self.script.len() {
            let scheduled_at = self.start_time_ms.saturating_add(self.script[self.cursor].offset_ms);
            if scheduled_at > now_ms {
                break;
            }
            emitted.push(self.script[self.cursor].event.clone());
            self.cursor += 1;
        }
        if self.cursor >= self.script.len() {
            self.finished = true;
        }
        emitted
    }

    /// Alias for [`Self::advance`], draining any synthetic events scheduled up to `now_ms`.
    pub fn next_events(&mut self, now_ms: i64) -> Vec<AgentEvent> {
        self.advance(now_ms)
    }

    /// Returns `true` once all scripted events in the current scenario have been emitted.
    pub fn is_finished(&self) -> bool {
        self.finished
    }
}

struct EventTemplate<'a> {
    agent: AgentKind,
    host_app: HostApp,
    model: Option<&'a str>,
    session_id: &'a str,
    turn_id: &'a str,
    cwd: &'a str,
    repo_id: &'a str,
    branch: &'a str,
}

impl<'a> EventTemplate<'a> {
    #[allow(clippy::too_many_arguments)]
    fn build(
        &self,
        seq: u32,
        base_ms: i64,
        offset_ms: i64,
        event_type: EventType,
        raw_tool: Option<&str>,
        command_sig: Option<&str>,
        duration_ms: Option<u64>,
        summary: &str,
        plan_items: Option<Vec<PlanItem>>,
        payload_json: serde_json::Value,
    ) -> ScriptedEvent {
        ScriptedEvent {
            offset_ms,
            event: AgentEvent {
                event_id: format!("sim_{}_{}", self.session_id, seq),
                schema_version: CURRENT_SCHEMA_VERSION,
                agent: self.agent.clone(),
                host_app: self.host_app,
                model: self.model.map(str::to_string),
                session_id: self.session_id.to_string(),
                parent_session_id: None,
                turn_id: Some(self.turn_id.to_string()),
                cwd: Some(self.cwd.to_string()),
                repo_id: Some(self.repo_id.to_string()),
                branch: Some(self.branch.to_string()),
                source_pid: Some(42_000 + seq % 100),
                event_type,
                timestamp_ms: base_ms.saturating_add(offset_ms),
                duration_ms,
                summary: summary.to_string(),
                raw_tool: raw_tool.map(str::to_string),
                command_sig: command_sig.map(str::to_string),
                plan_items,
                payload_json,
                ingest_channel: IngestChannel::Simulator,
            },
        }
    }
}

fn step(id: &str, label: &str, status: PlanItemStatus, est_ms: u64) -> PlanItem {
    PlanItem {
        id: id.into(),
        label: label.into(),
        status,
        started_at_ms: None,
        ended_at_ms: None,
        elapsed_ms: None,
        estimated_ms: Some(est_ms),
        is_added_dynamically: false,
    }
}

fn build_scenario_script(scenario: DemoScenario, base_ms: i64) -> Vec<ScriptedEvent> {
    let mut script = match scenario {
        DemoScenario::SingleSmooth => build_single_smooth(base_ms),
        DemoScenario::OrcaParallel => build_orca_parallel(base_ms),
        DemoScenario::ApprovalPreempt => build_approval_preempt(base_ms),
        DemoScenario::RetryOverrun => build_retry_overrun(base_ms),
        DemoScenario::StalledRecovery => build_stalled_recovery(base_ms),
    };
    script.sort_by_key(|item| item.offset_ms);
    script
}

/// Scenario 1: Single smooth explicit 5-step plan covering Exploring -> Planning -> Coding ->
/// Verifying -> Summarizing -> Celebrating.
fn build_single_smooth(base_ms: i64) -> Vec<ScriptedEvent> {
    let tpl = EventTemplate {
        agent: AgentKind::ClaudeCode,
        host_app: HostApp::Terminal,
        model: Some("claude-sonnet"),
        session_id: "sim_single_smooth",
        turn_id: "sim_turn_smooth_1",
        cwd: "/workspace/deepdeep",
        repo_id: "bernardleex526/deepdeep",
        branch: "feat/hud-capsule",
    };

    let plan_at = |active_step: usize| {
        let labels = [
            ("step_1", "调研 HUD 布局与 IPC 契约", 12_000),
            ("step_2", "规划双层状态机与动画流转", 10_000),
            ("step_3", "编写悬浮胶囊与鲸鱼娘动画", 16_000),
            ("step_4", "运行核心单元测试与检查", 14_000),
            ("step_5", "整理改动摘要并交付验收", 8_000),
        ];
        labels
            .iter()
            .enumerate()
            .map(|(idx, &(id, label, est))| {
                let status = if idx < active_step {
                    PlanItemStatus::Completed
                } else if idx == active_step {
                    PlanItemStatus::InProgress
                } else {
                    PlanItemStatus::Pending
                };
                step(id, label, status, est)
            })
            .collect()
    };

    vec![
        tpl.build(
            1,
            base_ms,
            0,
            EventType::SessionStart,
            None,
            None,
            None,
            "启动 Claude Code 会话",
            None,
            json!({"scenario": "single_smooth"}),
        ),
        tpl.build(
            2,
            base_ms,
            500,
            EventType::PromptSubmit,
            None,
            None,
            None,
            "实现悬浮胶囊双进度条与 Q 版鲸鱼娘状态联动",
            None,
            json!({}),
        ),
        // Step 1: Exploring
        tpl.build(
            3,
            base_ms,
            1_500,
            EventType::PlanUpdate,
            Some("TodoWrite"),
            None,
            None,
            "创建 5 步执行计划",
            Some(plan_at(0)),
            json!({}),
        ),
        tpl.build(
            4,
            base_ms,
            2_500,
            EventType::ToolStart,
            Some("Read"),
            None,
            None,
            "阅读 crates/deepdeep-core/src/types.rs",
            None,
            json!({"path": "crates/deepdeep-core/src/types.rs"}),
        ),
        tpl.build(
            5,
            base_ms,
            5_500,
            EventType::ToolEnd,
            Some("Read"),
            None,
            Some(3_000),
            "已读取 IPC 类型契约",
            None,
            json!({}),
        ),
        // Step 2: Planning
        tpl.build(
            6,
            base_ms,
            8_000,
            EventType::PlanUpdate,
            Some("TodoWrite"),
            None,
            None,
            "进入方案规划步骤",
            Some(plan_at(1)),
            json!({}),
        ),
        // Step 3: Coding
        tpl.build(
            7,
            base_ms,
            14_000,
            EventType::PlanUpdate,
            Some("TodoWrite"),
            None,
            None,
            "开始编写胶囊组件与状态逻辑",
            Some(plan_at(2)),
            json!({}),
        ),
        tpl.build(
            8,
            base_ms,
            15_000,
            EventType::ToolStart,
            Some("replace_file_content"),
            None,
            None,
            "更新 FocusCapsule.tsx 双进度条渲染",
            None,
            json!({"path": "src/hud/FocusCapsule.tsx"}),
        ),
        tpl.build(
            9,
            base_ms,
            22_000,
            EventType::ToolEnd,
            Some("replace_file_content"),
            None,
            Some(7_000),
            "完成 FocusCapsule.tsx 修改",
            None,
            json!({}),
        ),
        // Step 4: Verifying
        tpl.build(
            10,
            base_ms,
            25_000,
            EventType::PlanUpdate,
            Some("TodoWrite"),
            None,
            None,
            "进入测试验证阶段",
            Some(plan_at(3)),
            json!({}),
        ),
        tpl.build(
            11,
            base_ms,
            26_000,
            EventType::ToolStart,
            Some("Bash"),
            Some("cargo test"),
            None,
            "运行 cargo test -p deepdeep-core",
            None,
            json!({"command": "cargo test -p deepdeep-core"}),
        ),
        tpl.build(
            12,
            base_ms,
            35_000,
            EventType::ToolEnd,
            Some("Bash"),
            Some("cargo test"),
            Some(9_000),
            "所有单元测试全部通过",
            None,
            json!({"exit_code": 0}),
        ),
        // Step 5: Summarizing
        tpl.build(
            13,
            base_ms,
            37_000,
            EventType::PlanUpdate,
            Some("TodoWrite"),
            None,
            None,
            "整理改动摘要",
            Some(plan_at(4)),
            json!({}),
        ),
        tpl.build(
            14,
            base_ms,
            38_500,
            EventType::AssistantText,
            None,
            None,
            None,
            "已完成悬浮胶囊双进度条与动画状态机，单测全绿。",
            None,
            json!({}),
        ),
        // Complete -> Celebrating
        tpl.build(
            15,
            base_ms,
            42_000,
            EventType::PlanUpdate,
            Some("TodoWrite"),
            None,
            None,
            "5 步计划全部完成",
            Some(plan_at(5)),
            json!({}),
        ),
        tpl.build(
            16,
            base_ms,
            42_500,
            EventType::TurnStop,
            None,
            None,
            None,
            "本轮任务顺利完成",
            None,
            json!({}),
        ),
    ]
}

/// Scenario 2: 4 parallel Orca git-worktree sessions sharing one normalized `repo_id`.
fn build_orca_parallel(base_ms: i64) -> Vec<ScriptedEvent> {
    let w1 = EventTemplate {
        agent: AgentKind::ClaudeCode,
        host_app: HostApp::Orca,
        model: Some("claude-sonnet"),
        session_id: "sim_orca_eta",
        turn_id: "sim_orca_t1",
        cwd: "/worktrees/deepdeep-eta",
        repo_id: "bernardleex526/deepdeep",
        branch: "feat/eta-survival",
    };
    let w2 = EventTemplate {
        agent: AgentKind::Codex,
        host_app: HostApp::Orca,
        model: Some("gpt-codex"),
        session_id: "sim_orca_watcher",
        turn_id: "sim_orca_t2",
        cwd: "/worktrees/deepdeep-watcher",
        repo_id: "bernardleex526/deepdeep",
        branch: "fix/watcher-tail",
    };
    let w3 = EventTemplate {
        agent: AgentKind::ClaudeCode,
        host_app: HostApp::Orca,
        model: Some("claude-sonnet"),
        session_id: "sim_orca_whale",
        turn_id: "sim_orca_t3",
        cwd: "/worktrees/deepdeep-whale",
        repo_id: "bernardleex526/deepdeep",
        branch: "feat/whale-svg",
    };
    let w4 = EventTemplate {
        agent: AgentKind::Antigravity,
        host_app: HostApp::Orca,
        model: Some("gemini-pro"),
        session_id: "sim_orca_storage",
        turn_id: "sim_orca_t4",
        cwd: "/worktrees/deepdeep-sql",
        repo_id: "bernardleex526/deepdeep",
        branch: "chore/sqlite-wal",
    };

    vec![
        // Launch all 4 worktrees
        w1.build(1, base_ms, 0, EventType::PromptSubmit, None, None, None, "实现条件生存 ETA 预测引擎", None, json!({})),
        w2.build(1, base_ms, 1_000, EventType::PromptSubmit, None, None, None, "修复 JSONL 增量 tail 偏移漂移", None, json!({})),
        w3.build(1, base_ms, 2_000, EventType::PromptSubmit, None, None, None, "绘制 Q 版鲸鱼娘分层 SVG 动画", None, json!({})),
        w4.build(1, base_ms, 3_000, EventType::PromptSubmit, None, None, None, "优化 SQLite WAL 批量写事务", None, json!({})),

        // Interleaved progress across worktrees
        w1.build(2, base_ms, 5_000, EventType::ToolStart, Some("write_to_file"), None, None, "编写 survival.rs", None, json!({})),
        w2.build(2, base_ms, 7_000, EventType::ToolStart, Some("Edit"), None, None, "修复 watcher.rs 字节偏移", None, json!({})),
        w3.build(2, base_ms, 9_000, EventType::ToolStart, Some("Read"), None, None, "查看皮肤规范 skin.json", None, json!({})),
        w4.build(2, base_ms, 11_000, EventType::ToolStart, Some("replace_file_content"), None, None, "更新 migrations.rs 索引", None, json!({})),

        w2.build(3, base_ms, 14_000, EventType::ToolEnd, Some("Edit"), None, Some(7_000), "完成 watcher.rs 修改", None, json!({})),
        w2.build(4, base_ms, 15_000, EventType::ToolStart, Some("Bash"), Some("cargo test"), None, "运行 watcher 回归测试", None, json!({"command": "cargo test -p deepdeep-core watcher"})),
        w1.build(3, base_ms, 17_000, EventType::ToolEnd, Some("write_to_file"), None, Some(12_000), "完成 survival.rs", None, json!({})),
        w1.build(4, base_ms, 18_000, EventType::ToolStart, Some("Bash"), Some("cargo test"), None, "运行 survival 单元测试", None, json!({"command": "cargo test -p deepdeep-core survival"})),
        w3.build(3, base_ms, 21_000, EventType::ToolStart, Some("write_to_file"), None, None, "编写 DefaultWhaleSvg.tsx", None, json!({})),

        // w2 finishes while w1/w3/w4 continue running in parallel
        w2.build(5, base_ms, 24_000, EventType::ToolEnd, Some("Bash"), Some("cargo test"), Some(9_000), "watcher 测试通过", None, json!({"exit_code": 0})),
        w2.build(6, base_ms, 26_000, EventType::AssistantText, None, None, None, "已修复 watcher 偏移问题并补齐测试", None, json!({})),
        w2.build(7, base_ms, 28_000, EventType::TurnStop, None, None, None, "fix/watcher-tail 任务完成", None, json!({})),

        w4.build(3, base_ms, 31_000, EventType::ToolEnd, Some("replace_file_content"), None, Some(20_000), "SQLite 迁移完成", None, json!({})),
        w4.build(4, base_ms, 32_000, EventType::ToolStart, Some("Bash"), Some("cargo test"), None, "运行 storage 测试", None, json!({"command": "cargo test -p deepdeep-core storage"})),
        w1.build(5, base_ms, 36_000, EventType::ToolEnd, Some("Bash"), Some("cargo test"), Some(18_000), "survival 测试全绿", None, json!({"exit_code": 0})),
        w1.build(6, base_ms, 38_000, EventType::TurnStop, None, None, None, "feat/eta-survival 任务完成", None, json!({})),
        w3.build(4, base_ms, 41_000, EventType::ToolEnd, Some("write_to_file"), None, Some(20_000), "完成鲸鱼娘 SVG 组件", None, json!({})),
        w4.build(5, base_ms, 43_000, EventType::ToolEnd, Some("Bash"), Some("cargo test"), Some(11_000), "storage 测试通过", None, json!({"exit_code": 0})),
        w4.build(6, base_ms, 45_000, EventType::TurnStop, None, None, None, "chore/sqlite-wal 任务完成", None, json!({})),
    ]
}

/// Scenario 3: Urgent `WaitingApproval` preempting an active normal running session.
fn build_approval_preempt(base_ms: i64) -> Vec<ScriptedEvent> {
    let primary = EventTemplate {
        agent: AgentKind::ClaudeCode,
        host_app: HostApp::Terminal,
        model: Some("claude-sonnet"),
        session_id: "sim_approval_primary",
        turn_id: "sim_app_t1",
        cwd: "/workspace/deepdeep",
        repo_id: "bernardleex526/deepdeep",
        branch: "main",
    };
    let urgent = EventTemplate {
        agent: AgentKind::Codex,
        host_app: HostApp::Orca,
        model: Some("gpt-codex"),
        session_id: "sim_approval_urgent",
        turn_id: "sim_app_t2",
        cwd: "/worktrees/deepdeep-hooks",
        repo_id: "bernardleex526/deepdeep",
        branch: "feat/hooks-installer",
    };

    vec![
        primary.build(1, base_ms, 0, EventType::PromptSubmit, None, None, None, "优化分析看板图表组件", None, json!({})),
        primary.build(2, base_ms, 2_000, EventType::ToolStart, Some("Edit"), None, None, "编辑 AnalyticsView.tsx", None, json!({})),
        urgent.build(1, base_ms, 4_000, EventType::PromptSubmit, None, None, None, "安装 Claude Code Hooks 并验证备份脚本", None, json!({})),
        urgent.build(2, base_ms, 6_000, EventType::ToolStart, Some("Read"), None, None, "检查 ~/.claude/settings.json", None, json!({})),
        urgent.build(3, base_ms, 7_500, EventType::ToolEnd, Some("Read"), None, Some(1_500), "已读取配置结构", None, json!({})),
        // Primary stays active at t=8s; urgent interrupts with PermissionRequest at t=10s!
        primary.build(3, base_ms, 8_000, EventType::ToolEnd, Some("Edit"), None, Some(6_000), "更新图表配色", None, json!({})),
        primary.build(4, base_ms, 8_500, EventType::ToolStart, Some("Edit"), None, None, "添加 P80 覆盖率曲线", None, json!({})),
        urgent.build(
            4,
            base_ms,
            10_000,
            EventType::PermissionRequest,
            Some("Bash"),
            None,
            None,
            "请求授权修改 ~/.claude/settings.json 并注册 DeepDeep Hooks",
            None,
            json!({"notification_type": "permission_prompt"}),
        ),
        // User approves at t=22s -> WaitingApproval clears immediately
        urgent.build(5, base_ms, 22_000, EventType::ToolStart, Some("Bash"), Some("cargo test"), None, "已授权，正在执行 hooks 校验测试", None, json!({"command": "cargo test hooks_installer"})),
        urgent.build(6, base_ms, 29_000, EventType::ToolEnd, Some("Bash"), Some("cargo test"), Some(7_000), "hooks 安装与回滚测试通过", None, json!({"exit_code": 0})),
        urgent.build(7, base_ms, 31_000, EventType::TurnStop, None, None, None, "Hooks 安装验证完成", None, json!({})),
        primary.build(5, base_ms, 34_000, EventType::ToolEnd, Some("Edit"), None, Some(25_500), "图表组件修改完成", None, json!({})),
        primary.build(6, base_ms, 36_000, EventType::TurnStop, None, None, None, "分析看板优化完成", None, json!({})),
    ]
}

/// Scenario 4: `pytest` repeated failures (`retry_round = 2`) followed by a long overrun
/// verifying conditional survival recalibration never freezes at 99% / 0s.
fn build_retry_overrun(base_ms: i64) -> Vec<ScriptedEvent> {
    let tpl = EventTemplate {
        agent: AgentKind::ClaudeCode,
        host_app: HostApp::Terminal,
        model: Some("claude-sonnet"),
        session_id: "sim_retry_overrun",
        turn_id: "sim_retry_t1",
        cwd: "/workspace/auth-service",
        repo_id: "acme/auth-service",
        branch: "fix/jwt-refresh",
    };

    vec![
        tpl.build(1, base_ms, 0, EventType::PromptSubmit, None, None, None, "修复 auth-service 中 pytest 登录刷新令牌失败", None, json!({})),
        tpl.build(2, base_ms, 2_000, EventType::ToolStart, Some("Read"), None, None, "阅读 tests/api/test_auth.py", None, json!({})),
        tpl.build(3, base_ms, 4_000, EventType::ToolEnd, Some("Read"), None, Some(2_000), "定位断言失败位置", None, json!({})),
        tpl.build(4, base_ms, 5_000, EventType::ToolStart, Some("Edit"), None, None, "修改 auth/jwt.py", None, json!({})),
        tpl.build(5, base_ms, 7_000, EventType::ToolEnd, Some("Edit"), None, Some(2_000), "保存首轮修复", None, json!({})),

        // Verify failure #1
        tpl.build(6, base_ms, 8_000, EventType::ToolStart, Some("Bash"), Some("pytest"), None, "运行 pytest tests/api/test_auth.py -k login", None, json!({"command": "pytest tests/api/test_auth.py -k login"})),
        tpl.build(7, base_ms, 13_000, EventType::ToolFail, Some("Bash"), Some("pytest"), Some(5_000), "pytest 失败: AssertionError token expired", None, json!({"exit_code": 1})),

        // Repair cycle -> Verify failure #2 (enters Retrying, retry_round = 1)
        tpl.build(8, base_ms, 15_000, EventType::ToolStart, Some("Edit"), None, None, "修复时钟偏移处理逻辑", None, json!({})),
        tpl.build(9, base_ms, 18_000, EventType::ToolEnd, Some("Edit"), None, Some(3_000), "更新 auth/jwt.py", None, json!({})),
        tpl.build(10, base_ms, 19_000, EventType::ToolStart, Some("Bash"), Some("pytest"), None, "重跑 pytest 验证修复", None, json!({"command": "pytest tests/api/test_auth.py -k login"})),
        tpl.build(11, base_ms, 25_000, EventType::ToolFail, Some("Bash"), Some("pytest"), Some(6_000), "pytest 第 2 次失败: 刷新窗口竞态", None, json!({"exit_code": 1})),

        // Repair cycle -> Verify failure #3 (retry_round = 2, fires AlertKind::Retrying!)
        tpl.build(12, base_ms, 27_000, EventType::ToolStart, Some("Edit"), None, None, "为令牌刷新加乐观锁校验", None, json!({})),
        tpl.build(13, base_ms, 30_000, EventType::ToolEnd, Some("Edit"), None, Some(3_000), "保存第 2 轮修复", None, json!({})),
        tpl.build(14, base_ms, 31_000, EventType::ToolStart, Some("Bash"), Some("pytest"), None, "再次执行 pytest 回归", None, json!({"command": "pytest tests/api/test_auth.py -k login"})),
        tpl.build(15, base_ms, 37_000, EventType::ToolFail, Some("Bash"), Some("pytest"), Some(6_000), "pytest 第 3 次失败: 集成夹具超时", None, json!({"exit_code": 1})),

        // Final fix + long overrun test execution (55s > 40s verifying prior)
        tpl.build(16, base_ms, 39_000, EventType::ToolStart, Some("Edit"), None, None, "修复测试夹具连接池回收", None, json!({})),
        tpl.build(17, base_ms, 42_000, EventType::ToolEnd, Some("Edit"), None, Some(3_000), "完成夹具修复", None, json!({})),
        tpl.build(18, base_ms, 43_000, EventType::ToolStart, Some("Bash"), Some("pytest"), None, "运行全量 pytest 鉴权集成套件（预计耗时较长）", None, json!({"command": "pytest tests/api/test_auth.py"})),
        // Runs 55s -> ticks around t=88s..96s exhibit smooth overrun recalibration!
        tpl.build(19, base_ms, 98_000, EventType::ToolEnd, Some("Bash"), Some("pytest"), Some(55_000), "全量 pytest 用例终于全绿！", None, json!({"exit_code": 0})),
        tpl.build(20, base_ms, 100_000, EventType::AssistantText, None, None, None, "已定位并修复令牌刷新竞态与夹具回收问题。", None, json!({})),
        tpl.build(21, base_ms, 102_000, EventType::TurnStop, None, None, None, "重试修复完成", None, json!({})),
    ]
}

/// Scenario 5: Silence exceeds dynamic stall threshold -> `Stalled` alert -> smooth recovery on new event.
fn build_stalled_recovery(base_ms: i64) -> Vec<ScriptedEvent> {
    let tpl = EventTemplate {
        agent: AgentKind::Antigravity,
        host_app: HostApp::AntigravityIde,
        model: Some("gemini-pro"),
        session_id: "sim_stalled_recovery",
        turn_id: "sim_stall_t1",
        cwd: "/workspace/deepdeep",
        repo_id: "bernardleex526/deepdeep",
        branch: "feat/event-bus-refactor",
    };

    vec![
        tpl.build(1, base_ms, 0, EventType::PromptSubmit, None, None, None, "重构事件总线与去重窗口逻辑", None, json!({})),
        tpl.build(2, base_ms, 2_000, EventType::ToolStart, Some("view_file"), None, None, "查看 state/mod.rs", None, json!({})),
        tpl.build(3, base_ms, 4_000, EventType::ToolEnd, Some("view_file"), None, Some(2_000), "完成上下文阅读", None, json!({})),
        tpl.build(4, base_ms, 6_000, EventType::ToolStart, Some("replace_file_content"), None, None, "重构去重缓冲结构", None, json!({})),
        tpl.build(5, base_ms, 9_000, EventType::ToolEnd, Some("replace_file_content"), None, Some(3_000), "完成初步重构，等待下一步响应", None, json!({})),
        // 69-second silence gap (9s -> 78s): tick at >= 70s crosses 60s threshold -> `Stalled`!
        tpl.build(6, base_ms, 78_000, EventType::ToolStart, Some("run_command"), Some("cargo test"), None, "恢复响应，开始执行 cargo test", None, json!({"command": "cargo test -p deepdeep-core"})),
        tpl.build(7, base_ms, 86_000, EventType::ToolEnd, Some("run_command"), Some("cargo test"), Some(8_000), "所有核心测试通过", None, json!({"exit_code": 0})),
        tpl.build(8, base_ms, 88_000, EventType::AssistantText, None, None, None, "事件总线重构完成并验证无回归。", None, json!({})),
        tpl.build(9, base_ms, 90_000, EventType::TurnStop, None, None, None, "静默恢复后顺利收工", None, json!({})),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{AnomalyKind, StageKind};
    use crate::predictor::survival::P_MAX_IMPLICIT;
    use crate::scheduler::{FocusScheduler, HudSnapshotContext};
    use crate::state::StateEngine;
    use crate::types::{AlertKind, MascotState, StageMode};

    #[test]
    fn scenario_1_single_smooth_runs_full_5_step_lifecycle() {
        let base = 1_700_000_000_000_i64;
        let mut sim = Simulator::new(DemoScenario::SingleSmooth, base);
        let mut engine = StateEngine::new();
        let mut saw_explicit = false;
        let mut saw_verifying = false;
        let mut saw_done_alert = false;

        for sec in 0..=45 {
            let now = base + sec * 1_000;
            for ev in sim.advance(now) {
                assert_eq!(ev.ingest_channel, IngestChannel::Simulator);
                for alert in engine.ingest(ev) {
                    if alert.kind == AlertKind::Done {
                        saw_done_alert = true;
                    }
                }
            }
            engine.tick(now);
            if let Some(view) = engine.get_session("sim_single_smooth") {
                if view.stage_progress.mode == StageMode::ExplicitStep
                    && view.stage_progress.total_steps == Some(5)
                {
                    saw_explicit = true;
                }
                if view.stage_progress.stage_kind == StageKind::Verifying {
                    saw_verifying = true;
                }
            }
        }

        assert!(sim.is_finished());
        assert!(saw_explicit);
        assert!(saw_verifying);
        assert!(saw_done_alert);
        let final_view = engine.get_session("sim_single_smooth").unwrap();
        assert_eq!(final_view.mascot_state, MascotState::Celebrating);
        assert_eq!(final_view.stage_progress.progress_pct, 100.0);
        // Zero baseline pollution
        assert_eq!(engine.predictor().bucket_count(), 0);
        assert!(engine.drain_persistence_batch().is_empty());
    }

    #[test]
    fn scenario_2_orca_parallel_tracks_4_worktrees_under_shared_repo() {
        let base = 1_700_000_000_000_i64;
        let mut sim = Simulator::new(DemoScenario::OrcaParallel, base);
        let mut engine = StateEngine::new();
        let mut sched = FocusScheduler::new();
        let mut max_parallel = 0u32;

        for sec in 0..=46 {
            let now = base + sec * 1_000;
            for ev in sim.advance(now) {
                assert_eq!(ev.ingest_channel, IngestChannel::Simulator);
                engine.ingest(ev);
            }
            engine.tick(now);
            let snap = sched.build_hud_snapshot(
                engine.active_sessions(),
                now,
                &HudSnapshotContext::default(),
            );
            max_parallel = max_parallel.max(snap.active_count);
        }

        assert!(sim.is_finished());
        assert_eq!(max_parallel, 4);
        assert!(engine
            .active_sessions()
            .iter()
            .all(|s| s.repo_id.as_deref() == Some("bernardleex526/deepdeep")
                && s.host_app == HostApp::Orca));
    }

    #[test]
    fn scenario_3_approval_preempt_immediately_focuses_waiting_session() {
        let base = 1_700_000_000_000_i64;
        let mut sim = Simulator::new(DemoScenario::ApprovalPreempt, base);
        let mut engine = StateEngine::new();
        let mut sched = FocusScheduler::new();
        let mut preempted = false;
        let mut saw_approval_alert = false;

        for sec in 0..=38 {
            let now = base + sec * 1_000;
            for ev in sim.advance(now) {
                for alert in engine.ingest(ev) {
                    if alert.kind == AlertKind::WaitingApproval {
                        saw_approval_alert = true;
                    }
                }
            }
            engine.tick(now);
            let snap = sched.build_hud_snapshot(
                engine.active_sessions(),
                now,
                &HudSnapshotContext::default(),
            );
            if sec == 11 {
                assert_eq!(snap.focus_session_id.as_deref(), Some("sim_approval_urgent"));
                assert_eq!(snap.mascot_state, MascotState::WaitingApproval);
                preempted = true;
            }
        }

        assert!(sim.is_finished());
        assert!(preempted);
        assert!(saw_approval_alert);
    }

    #[test]
    fn scenario_4_retry_overrun_hits_retry_round_2_and_never_freezes_at_99_percent() {
        let base = 1_700_000_000_000_i64;
        let mut sim = Simulator::new(DemoScenario::RetryOverrun, base);
        let mut engine = StateEngine::new();
        let mut saw_retry_round_2 = false;
        let mut saw_retrying_alert = false;
        let mut saw_overrun_recalibrated = false;

        for sec in 0..=104 {
            let now = base + sec * 1_000;
            for ev in sim.advance(now) {
                for alert in engine.ingest(ev) {
                    if alert.kind == AlertKind::Retrying {
                        saw_retrying_alert = true;
                    }
                }
            }
            engine.tick(now);
            if let Some(view) = engine.get_session("sim_retry_overrun") {
                if view.retry_round >= 2 && view.anomaly == Some(AnomalyKind::Retrying) {
                    saw_retry_round_2 = true;
                }
                if view.stage_progress.is_overrun && view.stage_progress.stage_kind.is_active() {
                    saw_overrun_recalibrated = true;
                    assert!(view.stage_progress.eta_p50_ms > 0);
                    assert!(view.stage_progress.progress_pct <= P_MAX_IMPLICIT);
                    assert!(view.stage_progress.progress_pct < 99.0);
                }
            }
        }

        assert!(sim.is_finished());
        assert!(saw_retry_round_2);
        assert!(saw_retrying_alert);
        assert!(saw_overrun_recalibrated);
        let end = engine.get_session("sim_retry_overrun").unwrap();
        assert_eq!(end.anomaly, None);
        assert_eq!(end.stage_progress.stage_kind, StageKind::Done);
    }

    #[test]
    fn scenario_5_stalled_recovery_detects_stall_and_auto_recovers() {
        let base = 1_700_000_000_000_i64;
        let mut sim = Simulator::new(DemoScenario::StalledRecovery, base);
        let mut engine = StateEngine::new();
        let mut saw_stalled = false;
        let mut saw_stalled_alert = false;
        let mut recovered_before_done = false;

        for sec in 0..=92 {
            let now = base + sec * 1_000;
            for ev in sim.advance(now) {
                engine.ingest(ev);
            }
            for alert in engine.tick(now) {
                if alert.kind == AlertKind::Stalled {
                    saw_stalled_alert = true;
                }
            }
            if let Some(view) = engine.get_session("sim_stalled_recovery") {
                if view.anomaly == Some(AnomalyKind::Stalled) {
                    saw_stalled = true;
                    assert_eq!(view.mascot_state, MascotState::RetryingStalled);
                    // Underlying stage is preserved during Stalled!
                    assert_eq!(view.stage_progress.stage_kind, StageKind::Coding);
                } else if saw_stalled && view.stage_progress.stage_kind == StageKind::Verifying {
                    recovered_before_done = true;
                }
            }
        }

        assert!(sim.is_finished());
        assert!(saw_stalled);
        assert!(saw_stalled_alert);
        assert!(recovered_before_done);
    }
}
