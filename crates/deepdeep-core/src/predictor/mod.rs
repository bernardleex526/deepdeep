//! Hierarchical empirical Bayes ETA predictor, command-signature baseline,
//! conditional survival recalibration, task archetype heuristic classifier,
//! and optional sparse Ollama/LLM semantic helper (DESIGN.md Section 5).

pub mod backoff;
pub mod cmd_norm;
pub mod llm_assist;
pub mod survival;

use serde::{Deserialize, Serialize};

use crate::event::{now_utc_ms, AgentKind, ConfidenceLevel, StageKind, TaskArchetype};
use crate::storage::CommandStatRecord;
use crate::types::{BucketLevel, StageSpanRecord, TurnProgressView};

pub use backoff::{
    CommandDistribution, HierarchicalBackoff, ResolvedDistribution, StageObservation,
};
pub use cmd_norm::classify_command_stage;
pub use llm_assist::{
    AnomalyDiagnosisResult, ComplexityTier, LlmAssistClient, OpeningComplexityResult,
};
pub use survival::{
    asymptotic_progress_pct, compute_pace_factor, format_duration_compact, PACE_DAMPING_LAMBDA_MS,
    PACE_FACTOR_MAX, PACE_FACTOR_MIN, P_MAX_EXPLICIT, P_MAX_IMPLICIT,
};

/// Input feature vector for predicting remaining duration of a stage or explicit step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PredictionContext {
    pub repo_id: Option<String>,
    pub agent: AgentKind,
    pub model: Option<String>,
    pub archetype: TaskArchetype,
    pub stage_kind: StageKind,
    pub elapsed_ms: u64,
    pub command_sig: Option<String>,
    pub retry_round: u32,
    pub explicit_step_mode: bool,
    pub completed_steps: u32,
    pub total_steps: u32,
    pub pace_factor: f64,
}

/// Output ETA estimate produced by [`EtaPredictor`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct EtaEstimate {
    pub p50_ms: u64,
    pub p80_ms: u64,
    pub low_ms: u64,
    pub high_ms: u64,
    pub progress_pct: f64,
    pub is_overrun: bool,
    pub overrun_ms: u64,
    pub confidence: ConfidenceLevel,
    pub bucket_level: BucketLevel,
    pub sample_count: u32,
    pub baseline_p50_ms: Option<u64>,
    pub baseline_p80_ms: Option<u64>,
    pub reason_text: String,
}

/// Local statistical ETA prediction engine combining 5-level Hierarchical Empirical Bayes
/// backoff, command-signature duration baselines, conditional survival recalibration,
/// and online P80 coverage calibration.
#[derive(Debug, Clone)]
pub struct EtaPredictor {
    backoff: HierarchicalBackoff,
    /// Online interval inflation multiplier adjusted if P80 coverage drifts outside `[0.75, 0.85]`.
    calibration_mult: f64,
}

impl Default for EtaPredictor {
    fn default() -> Self {
        Self::new()
    }
}

impl EtaPredictor {
    /// Creates a predictor initialized with Day-0 L5 static priors.
    pub fn new() -> Self {
        Self {
            backoff: HierarchicalBackoff::new(),
            calibration_mult: 1.0,
        }
    }

    /// Normalizes a raw shell command into a stable command signature (e.g. `"cargo test"`).
    pub fn normalize_command(raw_cmd: &str) -> Option<String> {
        cmd_norm::normalize_command(raw_cmd)
    }

    /// Classifies a turn's coarse [`TaskArchetype`] (`qa`, `bugfix`, `feature`, `refactor`,
    /// `unknown`) from the prompt summary and initial tools/commands.
    pub fn classify_archetype(
        prompt_summary: Option<&str>,
        initial_tools: &[String],
        initial_commands: &[String],
    ) -> TaskArchetype {
        classify_archetype(prompt_summary, initial_tools, initial_commands)
    }

    /// Observes a bare [`StageSpanRecord`] into the backoff store.
    pub fn observe_stage_span(&mut self, span: &StageSpanRecord) {
        self.backoff.observe_stage_span(span);
    }

    /// Observes a [`StageSpanRecord`] together with full hierarchy metadata (L1-L4).
    pub fn observe_stage_span_with_context(
        &mut self,
        span: &StageSpanRecord,
        repo_id: Option<&str>,
        agent: &AgentKind,
        model: Option<&str>,
        archetype: TaskArchetype,
    ) {
        self.backoff
            .observe_stage_span_with_context(span, repo_id, agent, model, archetype);
    }

    /// Observes an enriched [`StageObservation`] across all applicable hierarchy levels.
    pub fn observe_stage_sample(&mut self, obs: &StageObservation) {
        self.backoff.observe_stage_sample(obs);
    }

    /// Hydrates a persisted [`CommandStatRecord`] into the command baseline store.
    pub fn observe_command_stat(&mut self, stat: &CommandStatRecord) {
        self.backoff.observe_command_stat(stat);
    }

    /// Records a single completed shell command run into repo-specific and global baselines.
    pub fn observe_command_execution(
        &mut self,
        repo_id: Option<&str>,
        command_sig: &str,
        duration_ms: u64,
        succeeded: bool,
        now_ms: i64,
    ) {
        self.backoff
            .observe_command_execution(repo_id, command_sig, duration_ms, succeeded, now_ms);
    }

    /// Bulk-hydrates the predictor from stored [`StageSpanRecord`] and [`CommandStatRecord`] rows.
    pub fn load_from_records(
        &mut self,
        spans: &[StageSpanRecord],
        command_stats: &[CommandStatRecord],
    ) {
        self.backoff.load_from_records(spans, command_stats);
    }

    /// Bulk-hydrates the predictor from enriched [`StageObservation`] and [`CommandStatRecord`] rows.
    pub fn load_from_enriched_records(
        &mut self,
        spans: &[StageObservation],
        command_stats: &[CommandStatRecord],
    ) {
        self.backoff
            .load_from_enriched_records(spans, command_stats);
    }

    /// Returns the historical P50 duration for `(repo_id, command_sig)` at `now_ms`, if known.
    pub fn command_p50_ms(
        &self,
        repo_id: Option<&str>,
        command_sig: &str,
        now_ms: i64,
    ) -> Option<u64> {
        self.backoff
            .resolve_command(repo_id, command_sig, now_ms)
            .map(|c| c.p50_ms)
    }

    /// Returns the historical P80 duration for `(repo_id, command_sig)` at `now_ms`, if known.
    pub fn command_p80_ms(
        &self,
        repo_id: Option<&str>,
        command_sig: &str,
        now_ms: i64,
    ) -> Option<u64> {
        self.backoff
            .resolve_command(repo_id, command_sig, now_ms)
            .map(|c| c.p80_ms)
    }

    /// Returns the baseline unconditional median duration for a given stage/step context.
    pub fn stage_baseline_p50_ms(
        &self,
        repo_id: Option<&str>,
        agent: &AgentKind,
        model: Option<&str>,
        archetype: TaskArchetype,
        stage_kind: StageKind,
        now_ms: i64,
    ) -> u64 {
        if matches!(stage_kind, StageKind::Idle | StageKind::Done) {
            return 0;
        }
        self.backoff
            .resolve_stage(repo_id, agent, model, archetype, stage_kind, now_ms)
            .baseline_p50_ms()
    }

    /// Adjusts the interval calibration multiplier based on observed P80 coverage
    /// (target window `75%..=85%`, DESIGN.md Section 5.6).
    pub fn recalibrate_from_p80_coverage(&mut self, observed_coverage: f64) {
        if !observed_coverage.is_finite() {
            return;
        }
        if observed_coverage < 0.75 {
            let deficit = (0.80 - observed_coverage).clamp(0.0, 0.5);
            self.calibration_mult = (self.calibration_mult * (1.0 + deficit * 0.8)).clamp(0.80, 1.80);
        } else if observed_coverage > 0.88 {
            let excess = (observed_coverage - 0.82).clamp(0.0, 0.2);
            self.calibration_mult = (self.calibration_mult * (1.0 - excess * 0.5)).clamp(0.80, 1.80);
        }
    }

    /// Accessor for the current online calibration multiplier.
    pub fn calibration_multiplier(&self) -> f64 {
        self.calibration_mult
    }

    /// Total number of populated stage buckets across L1-L4.
    pub fn bucket_count(&self) -> usize {
        self.backoff.bucket_count()
    }

    /// Total number of tracked command baseline entries.
    pub fn command_stat_count(&self) -> usize {
        self.backoff.command_stat_count()
    }

    /// Predicts remaining time and asymptotic progress for the current stage/step at current UTC time.
    pub fn predict_stage(&self, ctx: &PredictionContext) -> EtaEstimate {
        self.predict_stage_at(ctx, now_utc_ms(), 1.0, None)
    }

    /// Predicts remaining time and asymptotic progress for the current stage/step at an explicit
    /// timestamp `now_ms`, optional LLM `complexity_factor`, and optional active `command_elapsed_ms`.
    pub fn predict_stage_at(
        &self,
        ctx: &PredictionContext,
        now_ms: i64,
        complexity_factor: f64,
        command_elapsed_ms: Option<u64>,
    ) -> EtaEstimate {
        if matches!(ctx.stage_kind, StageKind::Idle | StageKind::Done) {
            let progress_pct = if ctx.stage_kind == StageKind::Done {
                100.0
            } else {
                0.0
            };
            let reason_text = if ctx.stage_kind == StageKind::Done {
                "本轮任务已完成".to_string()
            } else {
                "当前空闲待命中".to_string()
            };
            return EtaEstimate {
                p50_ms: 0,
                p80_ms: 0,
                low_ms: 0,
                high_ms: 0,
                progress_pct,
                is_overrun: false,
                overrun_ms: 0,
                confidence: ConfidenceLevel::High,
                bucket_level: BucketLevel::L5,
                sample_count: 0,
                baseline_p50_ms: None,
                baseline_p80_ms: None,
                reason_text,
            };
        }

        let resolved = self.backoff.resolve_stage(
            ctx.repo_id.as_deref(),
            &ctx.agent,
            ctx.model.as_deref(),
            ctx.archetype,
            ctx.stage_kind,
            now_ms,
        );

        let complexity = survival::sanitize_finite(complexity_factor, 1.0).clamp(0.6, 2.2);
        let pace = if ctx.explicit_step_mode {
            survival::sanitize_finite(ctx.pace_factor, 1.0).clamp(PACE_FACTOR_MIN, PACE_FACTOR_MAX)
        } else {
            1.0
        };
        let stage_scale = survival::sanitize_finite(pace * complexity, 1.0).clamp(0.4, 3.5);

        let stage_model = survival::model_from_resolved(&resolved, stage_scale);
        let mut out = survival::evaluate_survival(
            &stage_model,
            ctx.elapsed_ms,
            ctx.explicit_step_mode,
            self.calibration_mult,
        );

        let mut baseline_p50_ms = Some(out.baseline_p50_ms);
        let mut baseline_p80_ms = Some(out.baseline_p80_ms);

        // Incorporate active shell command baseline immediately when present (DESIGN.md Section 5.2).
        let cmd_dist = ctx
            .command_sig
            .as_deref()
            .and_then(|sig| self.backoff.resolve_command(ctx.repo_id.as_deref(), sig, now_ms));

        if let Some(ref cmd) = cmd_dist {
            let cmd_model =
                survival::SurvivalModel::new(cmd.mean_log, cmd.std_log, &cmd.empirical_samples);
            let cmd_elapsed = command_elapsed_ms.unwrap_or(ctx.elapsed_ms);
            let cmd_out = survival::evaluate_survival(
                &cmd_model,
                cmd_elapsed,
                ctx.explicit_step_mode,
                self.calibration_mult,
            );

            if ctx.stage_kind == StageKind::Verifying {
                // During Verifying, the running test/build command dominates the stage ETA.
                out.p50_ms = cmd_out.p50_ms;
                out.p80_ms = cmd_out.p80_ms;
                out.low_ms = cmd_out.low_ms;
                out.high_ms = cmd_out.high_ms;
                out.is_overrun = cmd_out.is_overrun;
                out.overrun_ms = cmd_out.overrun_ms;
                baseline_p50_ms = Some(cmd.p50_ms);
                baseline_p80_ms = Some(cmd.p80_ms);
            } else {
                // In other stages, ensure stage ETA is at least the running command's remaining ETA.
                out.p50_ms = out.p50_ms.max(cmd_out.p50_ms);
                out.p80_ms = out.p80_ms.max(cmd_out.p80_ms).max(out.p50_ms);
                out.low_ms = out.low_ms.max(cmd_out.low_ms).min(out.p50_ms);
                out.high_ms = out.high_ms.max(cmd_out.high_ms).max(out.p80_ms);
                if cmd_out.is_overrun {
                    out.is_overrun = true;
                    out.overrun_ms = out.overrun_ms.max(cmd_out.overrun_ms);
                }
            }
            out.progress_pct =
                asymptotic_progress_pct(ctx.elapsed_ms, out.p50_ms, ctx.explicit_step_mode);
        }

        // Apply retry loop penalty when `retry_round >= 1` (DESIGN.md Section 5.3).
        let (base_retry_p50, base_retry_p80) = self
            .backoff
            .resolve_retry_penalty(ctx.repo_id.as_deref(), now_ms);
        let mut applied_retry_p50 = base_retry_p50;
        if ctx.retry_round >= 1 {
            let rounds = ctx.retry_round.min(5) as f64;
            let scale = 1.0 + 0.65 * (rounds - 1.0);
            let add_p50 = (base_retry_p50 as f64 * scale).round() as u64;
            let add_p80 = (base_retry_p80 as f64 * scale).round() as u64;
            applied_retry_p50 = add_p50;

            out.p50_ms = out.p50_ms.saturating_add(add_p50);
            out.p80_ms = out.p80_ms.saturating_add(add_p80).max(out.p50_ms);
            out.low_ms = out
                .low_ms
                .saturating_add((add_p50 as f64 * 0.65).round() as u64)
                .min(out.p50_ms);
            out.high_ms = out
                .high_ms
                .saturating_add((add_p80 as f64 * 1.15).round() as u64)
                .max(out.p80_ms);
            out.progress_pct =
                asymptotic_progress_pct(ctx.elapsed_ms, out.p50_ms, ctx.explicit_step_mode);
        }

        // Widen honest high bound modestly when overrunning to reflect elevated tail uncertainty.
        if out.is_overrun {
            out.high_ms = ((out.high_ms as f64) * 1.15).round().max(out.p80_ms as f64) as u64;
        }

        let confidence = survival::rate_confidence(
            resolved.bucket_level,
            resolved.effective_n,
            out.p50_ms,
            out.low_ms,
            out.high_ms,
            out.is_overrun,
            ctx.retry_round,
            ctx.explicit_step_mode,
            ctx.completed_steps,
            cmd_dist.as_ref(),
        );

        let effective_sample_count = cmd_dist
            .as_ref()
            .filter(|c| c.is_repo_specific && c.sample_count > resolved.sample_count)
            .map(|c| c.sample_count)
            .unwrap_or(resolved.sample_count);

        let reason_text = survival::build_reason_text(&survival::ReasonInput {
            stage_kind: ctx.stage_kind,
            bucket_level: resolved.bucket_level,
            sample_count: effective_sample_count,
            is_overrun: out.is_overrun,
            overrun_ms: out.overrun_ms,
            retry_round: ctx.retry_round,
            retry_penalty_p50_ms: applied_retry_p50,
            command_sig: ctx.command_sig.as_deref(),
            command_dist: cmd_dist.as_ref(),
            explicit_step_mode: ctx.explicit_step_mode,
            completed_steps: ctx.completed_steps,
            total_steps: ctx.total_steps,
            pace_factor: pace,
        });

        EtaEstimate {
            p50_ms: out.p50_ms,
            p80_ms: out.p80_ms,
            low_ms: out.low_ms,
            high_ms: out.high_ms,
            progress_pct: out.progress_pct,
            is_overrun: out.is_overrun,
            overrun_ms: out.overrun_ms,
            confidence,
            bucket_level: resolved.bucket_level,
            sample_count: effective_sample_count,
            baseline_p50_ms,
            baseline_p80_ms,
            reason_text,
        }
    }

    /// Computes the aggregate full-turn [`TurnProgressView`] by summing the current stage's
    /// conditional remaining ETA with scaled priors for all remaining explicit steps or implicit phases.
    #[allow(clippy::too_many_arguments)]
    pub fn predict_turn_at(
        &self,
        ctx: &PredictionContext,
        stage_eta: &EtaEstimate,
        turn_elapsed_ms: u64,
        complexity_factor: f64,
        pace_factor_opt: Option<f64>,
        remaining_step_estimates_ms: Option<&[u64]>,
        now_ms: i64,
    ) -> TurnProgressView {
        if ctx.stage_kind == StageKind::Done {
            let units = if ctx.explicit_step_mode && ctx.total_steps > 0 {
                ctx.total_steps
            } else {
                implicit_pipeline(ctx.archetype).len() as u32
            };
            return TurnProgressView {
                completed_units: units,
                estimated_total_units: units.max(1),
                elapsed_ms: turn_elapsed_ms,
                progress_pct: 100.0,
                eta_p50_ms: 0,
                eta_p80_ms: 0,
                eta_low_ms: 0,
                eta_high_ms: 0,
                pace_factor: pace_factor_opt,
            };
        }

        if ctx.stage_kind == StageKind::Idle {
            return TurnProgressView {
                completed_units: 0,
                estimated_total_units: 1,
                elapsed_ms: 0,
                progress_pct: 0.0,
                eta_p50_ms: 0,
                eta_p80_ms: 0,
                eta_low_ms: 0,
                eta_high_ms: 0,
                pace_factor: None,
            };
        }

        let complexity = survival::sanitize_finite(complexity_factor, 1.0).clamp(0.6, 2.2);

        let (completed_units, estimated_total_units, future_p50, future_p80, future_low, future_high) =
            if ctx.explicit_step_mode && ctx.total_steps > 0 {
                let raw_pace = pace_factor_opt
                    .filter(|v| v.is_finite())
                    .unwrap_or_else(|| survival::sanitize_finite(ctx.pace_factor, 1.0));
                let pace = raw_pace.clamp(PACE_FACTOR_MIN, PACE_FACTOR_MAX);
                let step_scale = survival::sanitize_finite(pace * complexity, 1.0).clamp(0.4, 3.5);

                let step_prior = self.backoff.resolve_stage(
                    ctx.repo_id.as_deref(),
                    &ctx.agent,
                    ctx.model.as_deref(),
                    ctx.archetype,
                    StageKind::ExplicitStep,
                    now_ms,
                );
                let default_step_p50 = (step_prior.baseline_p50_ms() as f64 * step_scale) as u64;
                let default_step_p80 = (step_prior.baseline_p80_ms() as f64 * step_scale) as u64;

                let mut f_p50 = 0u64;
                let mut f_p80 = 0u64;
                if let Some(rem_estimates) = remaining_step_estimates_ms {
                    for &est in rem_estimates {
                        let base = if est > 0 {
                            (est as f64 * step_scale) as u64
                        } else {
                            default_step_p50
                        };
                        f_p50 = f_p50.saturating_add(base);
                        let p80_ratio = if default_step_p50 > 0 {
                            (default_step_p80 as f64 / default_step_p50 as f64).clamp(1.2, 2.2)
                        } else {
                            1.6
                        };
                        f_p80 = f_p80.saturating_add((base as f64 * p80_ratio) as u64);
                    }
                } else {
                    let rem_steps = ctx
                        .total_steps
                        .saturating_sub(ctx.completed_steps.saturating_add(1))
                        as u64;
                    f_p50 = default_step_p50.saturating_mul(rem_steps);
                    f_p80 = default_step_p80.saturating_mul(rem_steps);
                }

                let f_low = (f_p50 as f64 * 0.70).round() as u64;
                let f_high = (f_p80 as f64 * 1.15).round() as u64;
                (
                    ctx.completed_steps.min(ctx.total_steps),
                    ctx.total_steps,
                    f_p50,
                    f_p80,
                    f_low,
                    f_high,
                )
            } else {
                let pipeline = implicit_pipeline(ctx.archetype);
                let current_pos = pipeline
                    .iter()
                    .position(|&s| s == ctx.stage_kind)
                    .unwrap_or(0);
                let mut f_p50 = 0u64;
                let mut f_p80 = 0u64;
                for &future_stage in pipeline.iter().skip(current_pos + 1) {
                    let dist = self.backoff.resolve_stage(
                        ctx.repo_id.as_deref(),
                        &ctx.agent,
                        ctx.model.as_deref(),
                        ctx.archetype,
                        future_stage,
                        now_ms,
                    );
                    f_p50 = f_p50.saturating_add(
                        (dist.baseline_p50_ms() as f64 * complexity * self.calibration_mult) as u64,
                    );
                    f_p80 = f_p80.saturating_add(
                        (dist.baseline_p80_ms() as f64 * complexity * self.calibration_mult) as u64,
                    );
                }
                let f_low = (f_p50 as f64 * 0.65).round() as u64;
                let f_high = (f_p80 as f64 * 1.20).round() as u64;
                (
                    current_pos as u32,
                    pipeline.len() as u32,
                    f_p50,
                    f_p80,
                    f_low,
                    f_high,
                )
            };

        let eta_p50_ms = stage_eta.p50_ms.saturating_add(future_p50);
        let eta_p80_ms = stage_eta.p80_ms.saturating_add(future_p80).max(eta_p50_ms);
        let eta_low_ms = stage_eta.low_ms.saturating_add(future_low).min(eta_p50_ms);
        let eta_high_ms = stage_eta.high_ms.saturating_add(future_high).max(eta_p80_ms);

        let progress_pct =
            asymptotic_progress_pct(turn_elapsed_ms, eta_p50_ms, ctx.explicit_step_mode);

        TurnProgressView {
            completed_units,
            estimated_total_units: estimated_total_units.max(1),
            elapsed_ms: turn_elapsed_ms,
            progress_pct,
            eta_p50_ms,
            eta_p80_ms,
            eta_low_ms,
            eta_high_ms,
            pace_factor: pace_factor_opt,
        }
    }
}

/// Returns the expected ordered implicit phase pipeline for a given [`TaskArchetype`].
pub fn implicit_pipeline(archetype: TaskArchetype) -> &'static [StageKind] {
    match archetype {
        TaskArchetype::Qa => &[StageKind::Exploring, StageKind::Summarizing],
        TaskArchetype::Bugfix => &[
            StageKind::Exploring,
            StageKind::Coding,
            StageKind::Verifying,
            StageKind::Summarizing,
        ],
        TaskArchetype::Feature | TaskArchetype::Refactor | TaskArchetype::Unknown => &[
            StageKind::Exploring,
            StageKind::Planning,
            StageKind::Coding,
            StageKind::Verifying,
            StageKind::Summarizing,
        ],
    }
}

/// Lightweight heuristic classifier inferring [`TaskArchetype`] from the prompt summary
/// and early tool/command signals (DESIGN.md Section 5.1).
pub fn classify_archetype(
    prompt_summary: Option<&str>,
    initial_tools: &[String],
    initial_commands: &[String],
) -> TaskArchetype {
    let mut from_prompt = TaskArchetype::Unknown;

    if let Some(prompt) = prompt_summary.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = prompt.to_ascii_lowercase();

        let is_refactor = contains_any(
            &lower,
            &[
                "refactor",
                "migrate",
                "migration",
                "rename",
                "cleanup",
                "clean up",
                "reorganize",
                "decouple",
                "extract",
                "simplify",
                "重构",
                "迁移",
                "整理",
                "解耦",
            ],
        );

        let is_bugfix = contains_any(
            &lower,
            &[
                "fix",
                "bug",
                "error",
                "fail",
                "failing",
                "crash",
                "panic",
                "broken",
                "issue",
                "debug",
                "regress",
                "hotfix",
                "修复",
                "排查",
                "报错",
                "崩溃",
                "异常",
                "修一下",
            ],
        );

        let is_feature = contains_any(
            &lower,
            &[
                "implement",
                "feature",
                "feat:",
                "add ",
                "create ",
                "build ",
                "support ",
                "introduce",
                "new ",
                "design ",
                "新增",
                "实现",
                "添加",
                "开发",
                "支持",
                "功能",
            ],
        );

        let is_qa = contains_any(
            &lower,
            &[
                "explain",
                "why ",
                "how does",
                "how do",
                "what is",
                "where is",
                "summarize",
                "summary",
                "review",
                "analyze",
                "question",
                "解释",
                "为什么",
                "怎么",
                "是什么",
                "在哪",
                "分析一下",
                "帮我看",
            ],
        ) || lower.ends_with('?')
            || prompt.ends_with('？');

        if is_bugfix {
            from_prompt = TaskArchetype::Bugfix;
        } else if is_refactor {
            from_prompt = TaskArchetype::Refactor;
        } else if is_feature {
            from_prompt = TaskArchetype::Feature;
        } else if is_qa {
            from_prompt = TaskArchetype::Qa;
        }
    }

    // Refine with early tool/command signals.
    let has_edit = initial_tools.iter().any(|t| {
        let l = t.to_ascii_lowercase();
        matches!(
            l.as_str(),
            "write"
                | "write_file"
                | "write_to_file"
                | "edit"
                | "edit_file"
                | "multiedit"
                | "replace_file_content"
                | "multi_replace_file_content"
                | "apply_patch"
                | "apply_diff"
                | "str_replace_editor"
        )
    });
    let has_verify_cmd = initial_commands
        .iter()
        .any(|c| cmd_norm::classify_command_stage(c) == Some(StageKind::Verifying));

    match from_prompt {
        TaskArchetype::Qa if has_edit => {
            if has_verify_cmd {
                TaskArchetype::Bugfix
            } else {
                TaskArchetype::Feature
            }
        }
        TaskArchetype::Unknown => {
            if has_edit && has_verify_cmd {
                TaskArchetype::Bugfix
            } else if has_edit {
                TaskArchetype::Feature
            } else if initial_tools.len() >= 3 && !has_edit && !has_verify_cmd {
                TaskArchetype::Qa
            } else {
                TaskArchetype::Unknown
            }
        }
        other => other,
    }
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archetype_classifier_covers_all_categories() {
        assert_eq!(
            EtaPredictor::classify_archetype(Some("Fix auth token crash on empty header"), &[], &[]),
            TaskArchetype::Bugfix
        );
        assert_eq!(
            EtaPredictor::classify_archetype(Some("Refactor storage migrations into module"), &[], &[]),
            TaskArchetype::Refactor
        );
        assert_eq!(
            EtaPredictor::classify_archetype(Some("Implement floating HUD progress capsule"), &[], &[]),
            TaskArchetype::Feature
        );
        assert_eq!(
            EtaPredictor::classify_archetype(Some("How does the backoff shrinkage work?"), &[], &[]),
            TaskArchetype::Qa
        );
        // Chinese prompt support
        assert_eq!(
            EtaPredictor::classify_archetype(Some("排查 pytest 测试失败报错"), &[], &[]),
            TaskArchetype::Bugfix
        );
        // Tool upgrade: QA prompt that starts editing becomes Feature
        assert_eq!(
            EtaPredictor::classify_archetype(
                Some("Can you update the button color?"),
                &["replace_file_content".into()],
                &[]
            ),
            TaskArchetype::Feature
        );
    }

    #[test]
    fn predictor_uses_command_baseline_and_retry_penalty() {
        let now = 1_800_000_000_000_i64;
        let mut predictor = EtaPredictor::new();

        for i in 0..20 {
            predictor.observe_command_execution(
                Some("repo/deepdeep"),
                "cargo test",
                38_000 + (i % 3) * 1_000,
                true,
                now - i as i64 * 1_000,
            );
        }

        let ctx = PredictionContext {
            repo_id: Some("repo/deepdeep".into()),
            agent: AgentKind::ClaudeCode,
            model: Some("claude-sonnet".into()),
            archetype: TaskArchetype::Feature,
            stage_kind: StageKind::Verifying,
            elapsed_ms: 10_000,
            command_sig: Some("cargo test".into()),
            retry_round: 0,
            explicit_step_mode: true,
            completed_steps: 2,
            total_steps: 5,
            pace_factor: 1.0,
        };

        let est = predictor.predict_stage_at(&ctx, now, 1.0, Some(10_000));
        assert!(!est.is_overrun);
        assert!(est.p50_ms >= 20_000 && est.p50_ms <= 35_000, "got {}", est.p50_ms);
        assert!(est.reason_text.contains("cargo test"));
        assert!(est.reason_text.contains("还剩 2 步计划"));

        // Now simulate retry_round = 2
        let mut retry_ctx = ctx.clone();
        retry_ctx.retry_round = 2;
        let retry_est = predictor.predict_stage_at(&retry_ctx, now, 1.0, Some(10_000));
        assert!(retry_est.p50_ms > est.p50_ms + 50_000);
        assert_eq!(retry_est.confidence, ConfidenceLevel::Low);
        assert!(retry_est.reason_text.contains("第 2 轮修复"));
    }

    #[test]
    fn predictor_recalibrates_on_low_p80_coverage() {
        let mut predictor = EtaPredictor::new();
        assert!((predictor.calibration_multiplier() - 1.0).abs() < 1e-9);
        predictor.recalibrate_from_p80_coverage(0.55);
        assert!(predictor.calibration_multiplier() > 1.05);
    }

    #[test]
    fn predictor_handles_nan_and_inf_factors_safely() {
        let predictor = EtaPredictor::new();
        let ctx = PredictionContext {
            repo_id: Some("repo/nan".into()),
            agent: AgentKind::ClaudeCode,
            model: Some("claude-sonnet".into()),
            archetype: TaskArchetype::Feature,
            stage_kind: StageKind::Coding,
            elapsed_ms: 15_000,
            command_sig: None,
            retry_round: 0,
            explicit_step_mode: true,
            completed_steps: 1,
            total_steps: 3,
            pace_factor: f64::NAN,
        };
        let stage = predictor.predict_stage_at(&ctx, 1_800_000_000_000, f64::INFINITY, None);
        assert!(stage.progress_pct.is_finite());
        assert!(stage.low_ms >= 1_000);
        assert!(stage.low_ms <= stage.p50_ms && stage.p50_ms <= stage.p80_ms && stage.p80_ms <= stage.high_ms);

        let turn = predictor.predict_turn_at(
            &ctx,
            &stage,
            25_000,
            f64::NAN,
            Some(f64::NAN),
            Some(&[30_000]),
            1_800_000_000_000,
        );
        assert!(turn.progress_pct.is_finite());
        assert!(turn.eta_p50_ms >= stage.p50_ms);
        assert!(turn.eta_low_ms >= 1_000);
    }
}
