//! Conditional survival analysis `R(t) = (T - t | T > t)`, empirical + log-normal tail
//! blending, asymptotic progress mapping (never frozen at 99% / 0s), damped pace factor,
//! confidence tiering, and Chinese explainable reason templates (DESIGN.md Sections 5.3 & 5.4).

use crate::event::{ConfidenceLevel, StageKind};
use crate::predictor::backoff::{
    weighted_quantile, CommandDistribution, ResolvedDistribution, MAX_LOG_STD, MIN_LOG_STD,
};
use crate::types::BucketLevel;

/// Maximum asymptotic progress percentage for explicit plan steps before actual completion.
pub const P_MAX_EXPLICIT: f64 = 98.0;

/// Maximum asymptotic progress percentage for implicit phases before actual completion.
pub const P_MAX_IMPLICIT: f64 = 96.0;

/// Minimum damped explicit-plan pace factor (`DESIGN.md` Section 5.3).
pub const PACE_FACTOR_MIN: f64 = 0.4;

/// Maximum damped explicit-plan pace factor (`DESIGN.md` Section 5.3).
pub const PACE_FACTOR_MAX: f64 = 2.5;

/// Default damping constant `lambda` (30s) preventing early single-step pace whiplash.
pub const PACE_DAMPING_LAMBDA_MS: f64 = 30_000.0;

/// Minimum effective sample count required before blending empirical quantiles with the log-normal tail.
pub const EMPIRICAL_BLEND_MIN_N: f64 = 20.0;

/// Minimum non-zero conditional remaining ETA (1s) while a stage/step is actively running.
const MIN_ACTIVE_REMAINING_MS: u64 = 1_000;

/// Safe lower/upper bounds on `mean_log` (`ln(500ms)..=ln(2h)`).
const MIN_MEAN_LOG: f64 = 6.214_608_098_422_191; // 500.0_f64.ln()
const MAX_MEAN_LOG: f64 = 15.789_591_619_127_07; // 7_200_000.0_f64.ln()

/// Sanitizes non-finite floating-point inputs (`NaN` / `±Inf`) to a safe finite fallback before clamping.
#[inline]
pub fn sanitize_finite(val: f64, fallback: f64) -> f64 {
    if val.is_finite() {
        val
    } else {
        fallback
    }
}

/// Blended empirical-body + regularized log-normal tail survival distribution `S(t) = P(T > t)`.
#[derive(Debug, Clone)]
pub struct SurvivalModel {
    mean_log: f64,
    std_log: f64,
    empirical_samples: Vec<(f64, f64)>,
    total_emp_weight: f64,
    emp_blend: f64,
    tail_anchor_ms: f64,
    tail_anchor_survival: f64,
    tail_anchor_ln_survival: f64,
}

impl SurvivalModel {
    /// Builds a regularized log-normal survival model, optionally blending empirical quantiles
    /// in the body (`<= Q85`) when effective sample count `>= 20`.
    ///
    /// Non-finite (`NaN`/`Inf`) `mean_log` or `std_log` inputs safely fall back to finite defaults.
    pub fn new(mean_log: f64, std_log: f64, empirical_samples: &[(f64, f64)]) -> Self {
        let mean_log = sanitize_finite(mean_log, 30_000.0_f64.ln()).clamp(MIN_MEAN_LOG, MAX_MEAN_LOG);
        let std_log = sanitize_finite(std_log, 0.70).clamp(MIN_LOG_STD, MAX_LOG_STD);
        let mut sorted: Vec<(f64, f64)> = empirical_samples
            .iter()
            .copied()
            .filter(|&(v, w)| v.is_finite() && v > 0.0 && w.is_finite() && w > 0.0)
            .collect();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0));

        let total_emp_weight: f64 = sorted.iter().map(|&(_, w)| w).sum();
        if total_emp_weight >= EMPIRICAL_BLEND_MIN_N {
            let emp_blend = 0.70;
            let tail_anchor_ms = weighted_quantile(&sorted, 0.85)
                .unwrap_or_else(|| (mean_log + 1.036_433 * std_log).exp())
                .max(500.0);
            let s_emp_anchor = empirical_survival_sorted(&sorted, total_emp_weight, tail_anchor_ms);
            let s_ln_anchor = lognormal_survival(tail_anchor_ms, mean_log, std_log).max(1e-12);
            let tail_anchor_survival =
                (emp_blend * s_emp_anchor + (1.0 - emp_blend) * s_ln_anchor).max(1e-12);

            Self {
                mean_log,
                std_log,
                empirical_samples: sorted,
                total_emp_weight,
                emp_blend,
                tail_anchor_ms,
                tail_anchor_survival,
                tail_anchor_ln_survival: s_ln_anchor,
            }
        } else {
            Self {
                mean_log,
                std_log,
                empirical_samples: Vec::new(),
                total_emp_weight: 0.0,
                emp_blend: 0.0,
                tail_anchor_ms: 0.0,
                tail_anchor_survival: 1.0,
                tail_anchor_ln_survival: 1.0,
            }
        }
    }

    /// Evaluates the strictly monotone survival function `S(t) = P(T > t)`.
    pub fn survival(&self, t_ms: f64) -> f64 {
        if t_ms.is_nan() || t_ms <= 0.0 {
            return 1.0;
        }
        if !t_ms.is_finite() {
            return 0.0;
        }
        let s_ln = lognormal_survival(t_ms, self.mean_log, self.std_log);
        if self.emp_blend <= 0.0 {
            return s_ln;
        }
        if t_ms <= self.tail_anchor_ms {
            let s_emp =
                empirical_survival_sorted(&self.empirical_samples, self.total_emp_weight, t_ms);
            (self.emp_blend * s_emp + (1.0 - self.emp_blend) * s_ln).clamp(0.0, 1.0)
        } else {
            (self.tail_anchor_survival * (s_ln / self.tail_anchor_ln_survival)).clamp(0.0, 1.0)
        }
    }

    /// Computes the unconditional quantile `Q(q)` (e.g. `q = 0.50` for P50, `q = 0.80` for P80).
    pub fn unconditional_quantile_ms(&self, q: f64) -> u64 {
        self.conditional_remaining_ms(0, q)
    }

    /// Computes the `q`-th quantile of the conditional remaining lifetime `R(t) = (T - t | T > t)`
    /// by solving `S(t + delta) / S(t) = 1 - q`.
    ///
    /// Guaranteed strictly positive (`>= 1000ms`), finite, and smooth across extreme overruns
    /// so progress bars never stall at `99% / 0s`.
    pub fn conditional_remaining_ms(&self, elapsed_ms: u64, q: f64) -> u64 {
        let q = sanitize_finite(q, 0.50).clamp(0.05, 0.95);
        let t = elapsed_ms as f64;

        // Pure log-normal or already past the empirical tail anchor: exact analytic tail formula.
        if self.emp_blend <= 0.0 || t >= self.tail_anchor_ms {
            let delta = lognormal_conditional_remaining(t, self.mean_log, self.std_log, q);
            return sanitize_finite(delta, MIN_ACTIVE_REMAINING_MS as f64)
                .round()
                .max(MIN_ACTIVE_REMAINING_MS as f64) as u64;
        }

        // In the empirical-blended body: monotone binary search for `S(t + delta) = (1 - q) * S(t)`.
        let s_t = self.survival(t);
        if s_t <= 1e-12 {
            let delta = lognormal_conditional_remaining(t, self.mean_log, self.std_log, q);
            return sanitize_finite(delta, MIN_ACTIVE_REMAINING_MS as f64)
                .round()
                .max(MIN_ACTIVE_REMAINING_MS as f64) as u64;
        }
        let target = (1.0 - q) * s_t;

        // Bracket upper bound exponentially.
        let mut lo = 0.0_f64;
        let mut hi = (self.mean_log.exp() * 0.5).max(5_000.0);
        for _ in 0..32 {
            if self.survival(t + hi) <= target {
                break;
            }
            hi *= 2.0;
        }

        // Binary search refinement (40 steps -> precision well below 1ms).
        for _ in 0..40 {
            let mid = 0.5 * (lo + hi);
            if self.survival(t + mid) > target {
                lo = mid;
            } else {
                hi = mid;
            }
        }

        sanitize_finite(hi, MIN_ACTIVE_REMAINING_MS as f64)
            .round()
            .max(MIN_ACTIVE_REMAINING_MS as f64) as u64
    }
}

/// Conditional survival summary returned for a stage, step, or command.
#[derive(Debug, Clone, PartialEq)]
pub struct SurvivalOutput {
    pub p50_ms: u64,
    pub p80_ms: u64,
    pub low_ms: u64,
    pub high_ms: u64,
    pub baseline_p50_ms: u64,
    pub baseline_p80_ms: u64,
    pub progress_pct: f64,
    pub is_overrun: bool,
    pub overrun_ms: u64,
}

/// Evaluates conditional survival quantiles, honest interval `[low_ms, high_ms]`,
/// and asymptotic progress `p(t) = min(p_max, t / (t + R_p50(t))) * 100`.
pub fn evaluate_survival(
    model: &SurvivalModel,
    elapsed_ms: u64,
    explicit_step_mode: bool,
    calibration_mult: f64,
) -> SurvivalOutput {
    let baseline_p50_ms = model.unconditional_quantile_ms(0.50);
    let baseline_p80_ms = model.unconditional_quantile_ms(0.80).max(baseline_p50_ms);

    let raw_low = model.conditional_remaining_ms(elapsed_ms, 0.25);
    let raw_p50 = model.conditional_remaining_ms(elapsed_ms, 0.50);
    let raw_p80 = model.conditional_remaining_ms(elapsed_ms, 0.80);
    let raw_high = model.conditional_remaining_ms(elapsed_ms, 0.85);

    let mult = sanitize_finite(calibration_mult, 1.0).clamp(0.75, 1.80);
    let p50_ms = ((raw_p50 as f64) * mult)
        .round()
        .max(MIN_ACTIVE_REMAINING_MS as f64) as u64;
    let p80_ms = ((raw_p80 as f64) * mult).round().max(p50_ms as f64) as u64;
    let low_ms = ((raw_low as f64) * mult)
        .round()
        .clamp(MIN_ACTIVE_REMAINING_MS as f64, p50_ms as f64) as u64;
    let high_ms = ((raw_high as f64) * mult).round().max(p80_ms as f64) as u64;

    let is_overrun = baseline_p50_ms > 0 && elapsed_ms > baseline_p50_ms;
    let overrun_ms = elapsed_ms.saturating_sub(baseline_p50_ms);

    let progress_pct = asymptotic_progress_pct(elapsed_ms, p50_ms, explicit_step_mode);

    SurvivalOutput {
        p50_ms,
        p80_ms,
        low_ms,
        high_ms,
        baseline_p50_ms,
        baseline_p80_ms,
        progress_pct,
        is_overrun,
        overrun_ms,
    }
}

/// Asymptotic progress mapping `p(t) = min(p_max, t / (t + R_p50(t))) * 100`.
///
/// Never exceeds `98.0%` in explicit step mode or `96.0%` in implicit phase mode.
pub fn asymptotic_progress_pct(
    elapsed_ms: u64,
    remaining_p50_ms: u64,
    explicit_step_mode: bool,
) -> f64 {
    if elapsed_ms == 0 {
        return 0.0;
    }
    let p_max = if explicit_step_mode {
        P_MAX_EXPLICIT
    } else {
        P_MAX_IMPLICIT
    };
    let denom = (elapsed_ms as f64) + (remaining_p50_ms.max(MIN_ACTIVE_REMAINING_MS) as f64);
    ((elapsed_ms as f64 / denom) * 100.0).clamp(0.0, p_max)
}

/// Computes the damped explicit-plan pace factor `alpha in [0.4, 2.5]` (DESIGN.md Section 5.3):
///
/// `alpha = clamp((sum_actual + lambda) / (sum_expected + lambda), 0.4, 2.5)`
pub fn compute_pace_factor(actual_sum_ms: u64, expected_sum_ms: u64, lambda_ms: f64) -> f64 {
    let lambda = sanitize_finite(lambda_ms, PACE_DAMPING_LAMBDA_MS).max(1_000.0);
    let num = (actual_sum_ms as f64) + lambda;
    let den = (expected_sum_ms as f64) + lambda;
    sanitize_finite(num / den, 1.0).clamp(PACE_FACTOR_MIN, PACE_FACTOR_MAX)
}

/// Assigns the honest confidence tier (`high` / `medium` / `low`) matching DESIGN.md Section 5.4.
#[allow(clippy::too_many_arguments)]
pub fn rate_confidence(
    bucket_level: BucketLevel,
    effective_n: f64,
    p50_ms: u64,
    low_ms: u64,
    high_ms: u64,
    is_overrun: bool,
    retry_round: u32,
    explicit_step_mode: bool,
    completed_steps: u32,
    command_dist: Option<&CommandDistribution>,
) -> ConfidenceLevel {
    // Retrying loops or active overrun recalibration always downgrade confidence to Low.
    if retry_round >= 1 || is_overrun {
        return ConfidenceLevel::Low;
    }

    let effective_n = sanitize_finite(effective_n, 0.0).max(0.0);
    let rel_width = if p50_ms > 0 {
        (high_ms.saturating_sub(low_ms) as f64) / (p50_ms as f64)
    } else {
        0.0
    };

    // High: hit L1/L2 (or strong repo-specific command baseline) with n >= 15 and narrow interval.
    let strong_stage =
        matches!(bucket_level, BucketLevel::L1 | BucketLevel::L2) && effective_n >= 15.0;
    let strong_cmd = command_dist.is_some_and(|c| c.is_repo_specific && c.effective_n >= 15.0);
    if (strong_stage || strong_cmd) && rel_width <= 0.6 {
        return ConfidenceLevel::High;
    }

    // Medium: hit L1-L3 with n >= 5, repo command baseline with n >= 5, or explicit plan after steps started.
    let med_stage =
        matches!(bucket_level, BucketLevel::L1 | BucketLevel::L2 | BucketLevel::L3)
            && effective_n >= 5.0;
    let med_cmd = command_dist.is_some_and(|c| c.effective_n >= 5.0);
    let med_explicit = explicit_step_mode && (1..=2).contains(&completed_steps)
        || (explicit_step_mode && completed_steps > 2 && rel_width <= 1.2);
    if med_stage || med_cmd || med_explicit {
        return ConfidenceLevel::Medium;
    }

    ConfidenceLevel::Low
}

/// Inputs for rendering rule-based explainable Chinese `reason_text` (DESIGN.md Section 5.4).
pub struct ReasonInput<'a> {
    pub stage_kind: StageKind,
    pub bucket_level: BucketLevel,
    pub sample_count: u32,
    pub is_overrun: bool,
    pub overrun_ms: u64,
    pub retry_round: u32,
    pub retry_penalty_p50_ms: u64,
    pub command_sig: Option<&'a str>,
    pub command_dist: Option<&'a CommandDistribution>,
    pub explicit_step_mode: bool,
    pub completed_steps: u32,
    pub total_steps: u32,
    pub pace_factor: f64,
}

/// Generates a concise, human-readable Chinese explanation matching DESIGN.md Section 5.4 templates.
pub fn build_reason_text(input: &ReasonInput<'_>) -> String {
    match input.stage_kind {
        StageKind::Done => return "本轮任务已完成".to_string(),
        StageKind::Idle => return "当前空闲待命中".to_string(),
        _ => {}
    }

    let remaining_after_current = if input.explicit_step_mode && input.total_steps > 0 {
        input
            .total_steps
            .saturating_sub(input.completed_steps.saturating_add(1))
    } else {
        0
    };

    // 1. Retry loop active
    if input.retry_round >= 1 {
        return format!(
            "连续失败进入第 {} 轮修复，已叠加历史修复均值 +{}",
            input.retry_round,
            format_duration_compact(input.retry_penalty_p50_ms)
        );
    }

    // 2. Overrun recalibration
    if input.is_overrun {
        return format!(
            "已超出原预计 +{}，按历史长尾分布重估，可能包含复杂排查",
            format_duration_compact(input.overrun_ms.max(1_000))
        );
    }

    // 3. Active command with known historical baseline
    if let (Some(cmd), Some(cmd_dist)) = (input.command_sig, input.command_dist) {
        let scope = if cmd_dist.is_repo_specific {
            "本项目历史"
        } else {
            "全局历史"
        };
        if remaining_after_current > 0 {
            return format!(
                "正在运行 {cmd}（{scope} P50 {}），之后还剩 {remaining_after_current} 步计划",
                format_duration_compact(cmd_dist.p50_ms)
            );
        }
        return format!(
            "正在运行 {cmd}（{scope} P50 {}）",
            format_duration_compact(cmd_dist.p50_ms)
        );
    }

    // 4. Explicit plan pace acceleration / deceleration
    if input.explicit_step_mode && input.completed_steps >= 1 {
        let pace = sanitize_finite(input.pace_factor, 1.0);
        let delta = pace - 1.0;
        if delta.abs() >= 0.12 {
            let pct = (delta.abs() * 100.0).round() as u32;
            let rem = input.total_steps.saturating_sub(input.completed_steps).max(1);
            if delta < 0.0 {
                return format!(
                    "前 {} 步比平时快 {}%，剩余 {} 步按新节奏预估",
                    input.completed_steps, pct, rem
                );
            } else {
                return format!(
                    "前 {} 步比平时慢 {}%，剩余 {} 步按新节奏预估",
                    input.completed_steps, pct, rem
                );
            }
        }
    }

    // 5. Bucket level explanation
    match input.bucket_level {
        BucketLevel::L1 | BucketLevel::L2 => format!(
            "基于本仓库 {} 历史（{} 次样本）动态估算",
            input.bucket_level.as_str(),
            input.sample_count
        ),
        BucketLevel::L3 => format!(
            "参考同模型跨仓库历史节奏（{} 次样本）估算",
            input.sample_count
        ),
        BucketLevel::L4 => "当前仓库暂无足够样本，参考同原型历史中位数估算".to_string(),
        BucketLevel::L5 => "当前仓库暂无足够样本，参考内置先验区间估算".to_string(),
    }
}

/// Formats a millisecond duration into compact human-readable form (e.g. `"38s"`, `"1m 10s"`, `"2m"`).
pub fn format_duration_compact(ms: u64) -> String {
    let total_secs = (ms + 500) / 1_000;
    if total_secs < 60 {
        return format!("{total_secs}s");
    }
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    if mins >= 60 {
        let hours = mins / 60;
        let rem_mins = mins % 60;
        if rem_mins == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {rem_mins}m")
        }
    } else if secs == 0 {
        format!("{mins}m")
    } else {
        format!("{mins}m {secs}s")
    }
}

/// Helper to build a [`SurvivalModel`] from a [`ResolvedDistribution`] scaled by a factor
/// (such as pace factor × LLM complexity factor).
pub fn model_from_resolved(dist: &ResolvedDistribution, scale_factor: f64) -> SurvivalModel {
    let factor = sanitize_finite(scale_factor, 1.0).clamp(0.3, 4.0);
    let shifted_mean_log = sanitize_finite(dist.mean_log, 30_000.0_f64.ln()) + factor.ln();
    let scaled_samples: Vec<(f64, f64)> = dist
        .empirical_samples
        .iter()
        .map(|&(ms, w)| (ms * factor, w))
        .collect();
    SurvivalModel::new(shifted_mean_log, dist.std_log, &scaled_samples)
}

fn empirical_survival_sorted(sorted: &[(f64, f64)], total_w: f64, t_ms: f64) -> f64 {
    if total_w <= 0.0 || sorted.is_empty() {
        return 0.0;
    }
    let idx = sorted.partition_point(|&(v, _)| v <= t_ms);
    let above: f64 = sorted[idx..].iter().map(|&(_, w)| w).sum();
    (above / total_w).clamp(0.0, 1.0)
}

fn lognormal_survival(t_ms: f64, mean_log: f64, std_log: f64) -> f64 {
    if t_ms <= 0.0 {
        return 1.0;
    }
    let z = (t_ms.ln() - mean_log) / std_log;
    norm_cdf(-z)
}

fn lognormal_conditional_remaining(t_ms: f64, mean_log: f64, std_log: f64, q: f64) -> f64 {
    if t_ms <= 0.0 {
        let z_q = norm_ppf(q);
        return (mean_log + std_log * z_q)
            .exp()
            .max(MIN_ACTIVE_REMAINING_MS as f64);
    }

    let z_t = (t_ms.ln() - mean_log) / std_log;
    if z_t <= 4.8 {
        let u_t = norm_cdf(z_t);
        let p_target = (u_t + q * (1.0 - u_t)).clamp(1e-12, 1.0 - 1e-12);
        let z_target = norm_ppf(p_target);
        let total_t = (mean_log + std_log * z_target).exp();
        (total_t - t_ms).max(MIN_ACTIVE_REMAINING_MS as f64)
    } else {
        // Quadratic Gaussian tail exponent: `0.5 * delta_z^2 + z_t * delta_z + ln(1 - q) = 0`
        // Smooth across the z_t = 4.8 seam and preserves strict quantile ordering `low < p50 < p80 < high`.
        let delta_z = (z_t * z_t - 2.0 * (1.0 - q).ln()).sqrt() - z_t;
        let factor = (std_log * delta_z).exp() - 1.0;
        (t_ms * factor).max(MIN_ACTIVE_REMAINING_MS as f64)
    }
}

/// Standard normal CDF `Phi(x)` via Abramowitz & Stegun 7.1.26 (`max error < 1.5e-7`).
pub fn norm_cdf(x: f64) -> f64 {
    if x.is_nan() {
        return 0.5;
    }
    if x < -10.0 {
        return 0.0;
    }
    if x > 10.0 {
        return 1.0;
    }
    0.5 * (1.0 + erf_approx(x / std::f64::consts::SQRT_2))
}

fn erf_approx(x: f64) -> f64 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let ax = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * ax);
    let y = 1.0
        - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t
            + 0.254_829_592)
            * t
            * (-ax * ax).exp();
    sign * y
}

/// Inverse standard normal CDF `Phi^{-1}(p)` using Peter Acklam's rational approximation
/// (`max relative error < 1.15e-9` across `(0, 1)`).
pub fn norm_ppf(p: f64) -> f64 {
    let p = sanitize_finite(p, 0.5).clamp(1e-15, 1.0 - 1e-15);

    const A: [f64; 6] = [
        -3.969_683_028_665_376e1,
        2.209_460_984_245_205e2,
        -2.759_285_104_469_687e2,
        1.383_577_518_672_69e2,
        -3.066_479_806_614_716e1,
        2.506_628_277_459_239e0,
    ];
    const B: [f64; 5] = [
        -5.447_609_879_822_406e1,
        1.615_858_368_580_409e2,
        -1.556_989_798_598_866e2,
        6.680_131_188_771_972e1,
        -1.328_068_155_288_572e1,
    ];
    const C: [f64; 6] = [
        -7.784_894_002_430_293e-3,
        -3.223_964_580_411_365e-1,
        -2.400_758_277_161_838e0,
        -2.549_732_539_343_734e0,
        4.374_664_141_464_968e0,
        2.938_163_982_698_783e0,
    ];
    const D: [f64; 4] = [
        7.784_695_709_041_462e-3,
        3.224_671_290_700_398e-1,
        2.445_134_137_142_996e0,
        3.754_408_661_907_416e0,
    ];

    const P_LOW: f64 = 0.02425;
    const P_HIGH: f64 = 1.0 - P_LOW;

    if p < P_LOW {
        let q = (-2.0 * p.ln()).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p <= P_HIGH {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        let q = (-2.0 * (1.0 - p).ln()).sqrt();
        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_cdf_and_ppf_are_inverses() {
        for &p in &[0.01, 0.1, 0.25, 0.5, 0.8, 0.9, 0.99] {
            let z = norm_ppf(p);
            let roundtrip = norm_cdf(z);
            assert!(
                (roundtrip - p).abs() < 1e-5,
                "p={p}, z={z}, roundtrip={roundtrip}"
            );
        }
        assert!((norm_ppf(0.80) - 0.841_621_23).abs() < 1e-5);
    }

    #[test]
    fn overrun_never_freezes_at_99_percent_or_zero_eta() {
        // Baseline P50 = 40s, sigma = 0.70 (DESIGN.md Section 5.3 example)
        let model = SurvivalModel::new(40_000.0_f64.ln(), 0.70, &[]);

        // At 45s (5s overrun): conditional remaining should be ~24s-59s, not 0s!
        let at_45s = evaluate_survival(&model, 45_000, false, 1.0);
        assert!(at_45s.is_overrun);
        assert_eq!(at_45s.overrun_ms, 5_000);
        assert!(
            at_45s.p50_ms >= 15_000 && at_45s.p50_ms <= 40_000,
            "expected ~24s conditional remaining at 45s, got {}ms",
            at_45s.p50_ms
        );
        assert!(at_45s.p80_ms > at_45s.p50_ms);
        assert!(at_45s.low_ms <= at_45s.p50_ms && at_45s.p80_ms <= at_45s.high_ms);
        assert!(at_45s.progress_pct <= P_MAX_IMPLICIT);

        // Even at catastrophic 10x or 50x overrun, ETA stays > 0 and progress stays <= p_max
        for &elapsed in &[120_000, 400_000, 2_000_000, 10_000_000] {
            let implicit = evaluate_survival(&model, elapsed, false, 1.0);
            assert!(implicit.p50_ms >= MIN_ACTIVE_REMAINING_MS);
            assert!(implicit.progress_pct <= P_MAX_IMPLICIT);
            assert!(implicit.progress_pct < 99.0);

            let explicit = evaluate_survival(&model, elapsed, true, 1.0);
            assert!(explicit.p50_ms >= MIN_ACTIVE_REMAINING_MS);
            assert!(explicit.progress_pct <= P_MAX_EXPLICIT);
            assert!(explicit.progress_pct < 99.0);
        }
    }

    #[test]
    fn tight_baseline_tail_seam_is_smooth_and_preserves_quantile_order() {
        // Tight baseline std_log = 0.22, P50 = 40s: check seam across z_t = 4.79 .. 4.81 .. 6.0
        let mu = 40_000.0_f64.ln();
        let sigma = 0.22;
        let model = SurvivalModel::new(mu, sigma, &[]);

        let t_below = (mu + sigma * 4.79).exp().round() as u64;
        let t_above = (mu + sigma * 4.81).exp().round() as u64;
        let below = evaluate_survival(&model, t_below, false, 1.0);
        let above = evaluate_survival(&model, t_above, false, 1.0);

        // Smooth transition across z_t = 4.8 (within 15%, no 3x cliff!)
        let ratio = (above.p50_ms as f64) / (below.p50_ms as f64);
        assert!(
            (0.85..=1.15).contains(&ratio),
            "tail discontinuity across z=4.8: below={}ms, above={}ms (ratio={ratio})",
            below.p50_ms,
            above.p50_ms
        );

        // Strict ordering `low < p50 < p80 < high` preserved past z_t = 4.8!
        for &z in &[4.81, 5.5, 6.5] {
            let t = (mu + sigma * z).exp().round() as u64;
            let out = evaluate_survival(&model, t, false, 1.0);
            assert!(
                out.low_ms < out.p50_ms && out.p50_ms < out.p80_ms && out.p80_ms < out.high_ms,
                "collapsed quantiles at z={z}: low={}, p50={}, p80={}, high={}",
                out.low_ms,
                out.p50_ms,
                out.p80_ms,
                out.high_ms
            );
        }
    }

    #[test]
    fn non_finite_inputs_never_produce_nan_or_zero_low_ms() {
        let model = SurvivalModel::new(f64::NAN, f64::INFINITY, &[(f64::NAN, 1.0)]);
        let out = evaluate_survival(&model, 10_000, false, f64::NAN);
        assert!(out.progress_pct.is_finite());
        assert!(out.low_ms >= MIN_ACTIVE_REMAINING_MS);
        assert!(out.low_ms <= out.p50_ms && out.p50_ms <= out.p80_ms && out.p80_ms <= out.high_ms);
        assert_eq!(compute_pace_factor(10_000, 10_000, f64::NAN), 1.0);
        assert!(norm_cdf(f64::NAN).is_finite());
        assert!(norm_ppf(f64::NAN).is_finite());
    }

    #[test]
    fn empirical_plus_lognormal_tail_blend_is_monotone_and_accurate() {
        // 30 samples clustered tightly around 30s with a few 60s outliers
        let mut samples = Vec::new();
        for _ in 0..24 {
            samples.push((30_000.0, 1.0));
        }
        for _ in 0..6 {
            samples.push((60_000.0, 1.0));
        }
        let model = SurvivalModel::new(34_000.0_f64.ln(), 0.45, &samples);

        // Verify monotonicity across 0..200s
        let mut prev = 1.0;
        for sec in (0..=200).step_by(5) {
            let s = model.survival((sec * 1_000) as f64);
            assert!(
                s <= prev + 1e-9,
                "survival not monotone at {sec}s: {s} > {prev}"
            );
            prev = s;
        }

        // At 0s, P50 should be close to 30s
        let start = evaluate_survival(&model, 0, false, 1.0);
        assert!(start.p50_ms >= 25_000 && start.p50_ms <= 38_000);

        // Past max sample (90s), tail still yields strictly positive conditional remaining ETA
        let tail = evaluate_survival(&model, 90_000, false, 1.0);
        assert!(tail.is_overrun);
        assert!(tail.p50_ms >= 5_000);
        assert!(tail.progress_pct <= P_MAX_IMPLICIT);
    }

    #[test]
    fn pace_factor_clamps_and_dampens() {
        let faster = compute_pace_factor(55_000, 90_000, PACE_DAMPING_LAMBDA_MS);
        assert!(faster > 0.65 && faster < 0.78, "got {faster}");

        let extreme_fast = compute_pace_factor(1_000, 1_000_000, PACE_DAMPING_LAMBDA_MS);
        assert_eq!(extreme_fast, PACE_FACTOR_MIN);

        let extreme_slow = compute_pace_factor(1_000_000, 1_000, PACE_DAMPING_LAMBDA_MS);
        assert_eq!(extreme_slow, PACE_FACTOR_MAX);
    }

    #[test]
    fn chinese_reason_templates_match_design_spec() {
        let cmd_dist = CommandDistribution {
            mean_log: 38_000.0_f64.ln(),
            std_log: 0.4,
            p50_ms: 38_000,
            p80_ms: 52_000,
            effective_n: 20.0,
            sample_count: 20,
            success_rate: 0.95,
            is_repo_specific: true,
            empirical_samples: vec![],
        };

        let cmd_reason = build_reason_text(&ReasonInput {
            stage_kind: StageKind::Verifying,
            bucket_level: BucketLevel::L1,
            sample_count: 20,
            is_overrun: false,
            overrun_ms: 0,
            retry_round: 0,
            retry_penalty_p50_ms: 55_000,
            command_sig: Some("cargo test"),
            command_dist: Some(&cmd_dist),
            explicit_step_mode: true,
            completed_steps: 2,
            total_steps: 5,
            pace_factor: 1.0,
        });
        assert!(cmd_reason.contains("cargo test"));
        assert!(cmd_reason.contains("38s"));
        assert!(cmd_reason.contains("还剩 2 步计划"));

        let retry_reason = build_reason_text(&ReasonInput {
            stage_kind: StageKind::Verifying,
            bucket_level: BucketLevel::L2,
            sample_count: 10,
            is_overrun: false,
            overrun_ms: 0,
            retry_round: 2,
            retry_penalty_p50_ms: 70_000,
            command_sig: None,
            command_dist: None,
            explicit_step_mode: false,
            completed_steps: 0,
            total_steps: 0,
            pace_factor: 1.0,
        });
        assert!(retry_reason.contains("第 2 轮修复"));
        assert!(retry_reason.contains("+1m 10s"));

        let overrun_reason = build_reason_text(&ReasonInput {
            stage_kind: StageKind::Coding,
            bucket_level: BucketLevel::L2,
            sample_count: 10,
            is_overrun: true,
            overrun_ms: 18_000,
            retry_round: 0,
            retry_penalty_p50_ms: 55_000,
            command_sig: None,
            command_dist: None,
            explicit_step_mode: false,
            completed_steps: 0,
            total_steps: 0,
            pace_factor: 1.0,
        });
        assert!(overrun_reason.contains("+18s"));
        assert!(overrun_reason.contains("长尾分布重估"));
    }
}
