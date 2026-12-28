//! 5-level Hierarchical Empirical Bayes backoff with 30-day exponential time decay
//! and per-command duration baselines (DESIGN.md Sections 5.1 & 5.2).
//!
//! Backoff hierarchy:
//! - **L1**: `(repo_id, agent, model, archetype, stage)`
//! - **L2**: `(repo_id, stage)`
//! - **L3**: `(agent, model, archetype, stage)`
//! - **L4**: `(archetype, stage)`
//! - **L5**: Static global priors (Day-0 fallback)
//!
//! Observations are stored once in disjoint leaf buckets keyed by
//! `(repo_id, agent, model, archetype, stage)` and partitioned at query time into mutually
//! disjoint strata (`L1`, `L2 \ L1`, `L3 \ L1`, `L4 \ (L2 ∪ L3)`), guaranteeing zero
//! double-counting and strictly bounded log-space moments regardless of rolling-window evictions.

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::event::{AgentKind, StageKind, TaskArchetype};
use crate::storage::CommandStatRecord;
use crate::types::{BucketLevel, StageSpanRecord};

/// Empirical Bayes smoothing constant `k` in `w = n / (n + k)` (DESIGN.md Section 5.1).
pub const SHRINKAGE_K: f64 = 5.0;

/// Exponential decay half-life in milliseconds (30 days, DESIGN.md Section 5.1).
pub const DECAY_HALF_LIFE_MS: f64 = 30.0 * 24.0 * 60.0 * 60.0 * 1000.0;

/// Maximum rolling observations retained per disjoint leaf bucket.
pub const MAX_BUCKET_SAMPLES: usize = 200;

/// Maximum rolling observations retained per `(repo_id, command_sig)` entry.
pub const MAX_COMMAND_SAMPLES: usize = 200;

/// Global fallback repo identifier used in `command_stats` (DESIGN.md Section 6.2).
pub const GLOBAL_REPO_ID: &str = "__global__";

/// Lower clamp on log-space standard deviation to avoid overconfident point collapses.
pub const MIN_LOG_STD: f64 = 0.22;

/// Upper clamp on log-space standard deviation to prevent single hangs from polluting tails.
pub const MAX_LOG_STD: f64 = 1.30;

/// Minimum clamped duration observation in milliseconds (500ms) for safe log transforms.
const MIN_DURATION_MS: f64 = 500.0;

/// Maximum clamped duration observation in milliseconds (2 hours) to prevent extreme outliers.
const MAX_DURATION_MS: f64 = 2.0 * 60.0 * 60.0 * 1000.0;

/// Enriched stage-span observation carrying full hierarchy keys for L1-L4 learning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct StageObservation {
    pub repo_id: Option<String>,
    pub agent: AgentKind,
    pub model: Option<String>,
    pub archetype: TaskArchetype,
    pub stage_kind: StageKind,
    pub duration_ms: u64,
    pub observed_at_ms: i64,
    pub retry_round: u32,
}

impl StageObservation {
    /// Builds an enriched observation from a [`StageSpanRecord`] and session/turn metadata.
    pub fn from_span(
        span: &StageSpanRecord,
        repo_id: Option<String>,
        agent: AgentKind,
        model: Option<String>,
        archetype: TaskArchetype,
    ) -> Option<Self> {
        let duration_ms = resolve_span_duration(span)?;
        let observed_at_ms = span.ended_at_ms.unwrap_or(span.started_at_ms);
        Some(Self {
            repo_id,
            agent,
            model,
            archetype,
            stage_kind: span.stage_kind,
            duration_ms,
            observed_at_ms,
            retry_round: span.retry_round,
        })
    }
}

/// Time-stamped single duration observation stored inside a statistical bucket.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimedSample {
    pub duration_ms: u64,
    pub observed_at_ms: i64,
}

/// Rolling sample bucket supporting time-decayed effective sample counts and log-normal moments.
#[derive(Debug, Clone, Default)]
pub struct SampleBucket {
    samples: VecDeque<TimedSample>,
}

impl SampleBucket {
    pub fn push(&mut self, duration_ms: u64, observed_at_ms: i64) {
        if duration_ms == 0 {
            return;
        }
        let clamped = (duration_ms as f64).clamp(MIN_DURATION_MS, MAX_DURATION_MS) as u64;
        if self.samples.len() >= MAX_BUCKET_SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(TimedSample {
            duration_ms: clamped,
            observed_at_ms,
        });
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// Computes time-decayed effective sample count `n`, weighted log-mean, weighted log-variance,
    /// and weighted sample pairs `(duration_ms, weight)` evaluated at `now_ms`.
    pub fn summarize(&self, now_ms: i64) -> BucketSummary {
        let mut acc = StratumAccumulator::default();
        acc.absorb_bucket(self, now_ms);
        acc.finish()
    }
}

/// Accumulates positive time-decayed weights across one or more mutually disjoint [`SampleBucket`]s.
/// Because every contribution is purely additive, `mean_log` is guaranteed to remain strictly
/// within `[ln(MIN_DURATION_MS), ln(MAX_DURATION_MS)]` and `var_log >= 0.0`.
#[derive(Debug, Default)]
struct StratumAccumulator {
    weighted_samples: Vec<(f64, f64)>,
    sum_w: f64,
    sum_wx: f64,
}

impl StratumAccumulator {
    fn absorb_bucket(&mut self, bucket: &SampleBucket, now_ms: i64) {
        for s in &bucket.samples {
            let w = decay_weight(now_ms, s.observed_at_ms);
            if !w.is_finite() || w <= 1e-9 {
                continue;
            }
            let dur = (s.duration_ms as f64).clamp(MIN_DURATION_MS, MAX_DURATION_MS);
            let x = dur.ln();
            self.sum_w += w;
            self.sum_wx += w * x;
            self.weighted_samples.push((dur, w));
        }
    }

    fn finish(self) -> BucketSummary {
        if self.sum_w <= 1e-9 || self.weighted_samples.is_empty() {
            return BucketSummary::default();
        }
        let mean_log = (self.sum_wx / self.sum_w).clamp(MIN_DURATION_MS.ln(), MAX_DURATION_MS.ln());
        let mut sum_w_sq_diff = 0.0;
        for &(dur, w) in &self.weighted_samples {
            let diff = dur.ln() - mean_log;
            sum_w_sq_diff += w * diff * diff;
        }
        let var_log = (sum_w_sq_diff / self.sum_w).max(0.0);

        BucketSummary {
            effective_n: self.sum_w,
            raw_count: self.weighted_samples.len().min(u32::MAX as usize) as u32,
            mean_log,
            var_log,
            weighted_samples: self.weighted_samples,
        }
    }
}

/// Summary statistics extracted from a [`SampleBucket`] or disjoint stratum at a specific timestamp.
#[derive(Debug, Clone, Default)]
pub struct BucketSummary {
    pub effective_n: f64,
    pub raw_count: u32,
    pub mean_log: f64,
    pub var_log: f64,
    pub weighted_samples: Vec<(f64, f64)>,
}

/// Resolved log-normal + empirical distribution parameters produced by the 5-level backoff.
#[derive(Debug, Clone)]
pub struct ResolvedDistribution {
    pub mean_log: f64,
    pub std_log: f64,
    pub bucket_level: BucketLevel,
    pub effective_n: f64,
    pub sample_count: u32,
    /// Weighted empirical duration samples (ms, weight) from the most specific populated bucket.
    pub empirical_samples: Vec<(f64, f64)>,
}

impl ResolvedDistribution {
    /// Unconditional median `P50` in milliseconds.
    pub fn baseline_p50_ms(&self) -> u64 {
        self.mean_log.exp().round().max(0.0) as u64
    }

    /// Unconditional `P80` in milliseconds (`z_0.80 = 0.84162123`).
    pub fn baseline_p80_ms(&self) -> u64 {
        (self.mean_log + 0.841_621_23 * self.std_log)
            .exp()
            .round()
            .max(0.0) as u64
    }
}

/// Command baseline distribution resolved for `(repo_id, command_sig)`.
#[derive(Debug, Clone)]
pub struct CommandDistribution {
    pub mean_log: f64,
    pub std_log: f64,
    pub p50_ms: u64,
    pub p80_ms: u64,
    pub effective_n: f64,
    pub sample_count: u32,
    pub success_rate: f64,
    pub is_repo_specific: bool,
    pub empirical_samples: Vec<(f64, f64)>,
}

/// Disjoint leaf key storing each observation exactly once.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LeafKey {
    repo_id: Option<String>,
    agent: String,
    model: String,
    archetype: TaskArchetype,
    stage_kind: StageKind,
}

#[derive(Debug, Clone, Default)]
struct CommandBucket {
    samples: VecDeque<TimedSample>,
    sample_count: u64,
    success_count: u64,
    stored_mean_log: Option<f64>,
    stored_std_log: Option<f64>,
    stored_p50_ms: Option<u64>,
    stored_p80_ms: Option<u64>,
    updated_at_ms: i64,
}

impl CommandBucket {
    fn record(&mut self, duration_ms: u64, succeeded: bool, now_ms: i64) {
        if duration_ms == 0 {
            return;
        }
        let clamped = (duration_ms as f64).clamp(MIN_DURATION_MS, MAX_DURATION_MS) as u64;
        if self.samples.len() >= MAX_COMMAND_SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(TimedSample {
            duration_ms: clamped,
            observed_at_ms: now_ms,
        });
        self.sample_count = self.sample_count.saturating_add(1);
        if succeeded {
            self.success_count = self.success_count.saturating_add(1);
        }
        self.updated_at_ms = self.updated_at_ms.max(now_ms);
        // Clear pre-aggregated overrides so freshly observed samples drive moments.
        self.stored_mean_log = None;
        self.stored_std_log = None;
        self.stored_p50_ms = None;
        self.stored_p80_ms = None;
    }

    fn load_from_record(&mut self, rec: &CommandStatRecord) {
        self.samples.clear();
        for &ms in rec
            .recent_samples_ms
            .iter()
            .rev()
            .take(MAX_COMMAND_SAMPLES)
            .rev()
        {
            if ms > 0 {
                let clamped = (ms as f64).clamp(MIN_DURATION_MS, MAX_DURATION_MS) as u64;
                self.samples.push_back(TimedSample {
                    duration_ms: clamped,
                    observed_at_ms: rec.updated_at_ms,
                });
            }
        }
        self.sample_count = rec.sample_count.max(self.samples.len() as u64);
        self.success_count = rec.success_count.min(self.sample_count);
        self.stored_mean_log = rec
            .mean_log_ms
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(MIN_DURATION_MS.ln(), MAX_DURATION_MS.ln()));
        self.stored_std_log = rec
            .std_log_ms
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v.clamp(MIN_LOG_STD, MAX_LOG_STD));
        self.stored_p50_ms = rec.p50_ms.filter(|&v| v > 0);
        self.stored_p80_ms = rec.p80_ms.filter(|&v| v > 0);
        self.updated_at_ms = rec.updated_at_ms;
    }

    fn summarize(&self, now_ms: i64) -> Option<CommandBucketSummary> {
        if self.sample_count == 0 && self.samples.is_empty() {
            return None;
        }

        let success_rate = if self.sample_count > 0 {
            (self.success_count as f64 / self.sample_count as f64).clamp(0.0, 1.0)
        } else {
            1.0
        };

        if !self.samples.is_empty() {
            let mut sum_w = 0.0;
            let mut sum_wx = 0.0;
            let mut weighted_samples = Vec::with_capacity(self.samples.len());

            for s in &self.samples {
                let w = decay_weight(now_ms, s.observed_at_ms);
                if !w.is_finite() || w <= 1e-9 {
                    continue;
                }
                let dur = (s.duration_ms as f64).clamp(MIN_DURATION_MS, MAX_DURATION_MS);
                let x = dur.ln();
                sum_w += w;
                sum_wx += w * x;
                weighted_samples.push((dur, w));
            }

            if sum_w > 1e-9 {
                let mean_log =
                    (sum_wx / sum_w).clamp(MIN_DURATION_MS.ln(), MAX_DURATION_MS.ln());
                let mut sum_w_sq = 0.0;
                for &(dur, w) in &weighted_samples {
                    let d = dur.ln() - mean_log;
                    sum_w_sq += w * d * d;
                }
                let raw_std = (sum_w_sq / sum_w).max(0.0).sqrt();
                let std_log = if weighted_samples.len() <= 1 {
                    0.55
                } else {
                    raw_std.clamp(MIN_LOG_STD, MAX_LOG_STD)
                };
                let p50 = weighted_quantile(&weighted_samples, 0.50)
                    .unwrap_or_else(|| mean_log.exp());
                let p80 = weighted_quantile(&weighted_samples, 0.80)
                    .unwrap_or_else(|| (mean_log + 0.841_621_23 * std_log).exp());

                return Some(CommandBucketSummary {
                    effective_n: sum_w,
                    sample_count: self.sample_count.min(u32::MAX as u64) as u32,
                    mean_log,
                    std_log,
                    p50_ms: p50.round().max(MIN_DURATION_MS) as u64,
                    p80_ms: p80.round().max(p50).max(MIN_DURATION_MS) as u64,
                    success_rate,
                    weighted_samples,
                });
            }
        }

        // Fallback when hydrated from aggregate-only `CommandStatRecord` without `recent_samples_ms`.
        let mean_log = self
            .stored_mean_log
            .or_else(|| self.stored_p50_ms.map(|p| (p as f64).clamp(MIN_DURATION_MS, MAX_DURATION_MS).ln()))?;
        let std_log = self
            .stored_std_log
            .or_else(|| match (self.stored_p50_ms, self.stored_p80_ms) {
                (Some(p50), Some(p80)) if p50 > 0 && p80 > p50 => Some(
                    ((p80 as f64 / p50 as f64).ln() / 0.841_621_23)
                        .clamp(MIN_LOG_STD, MAX_LOG_STD),
                ),
                _ => None,
            })
            .unwrap_or(0.55)
            .clamp(MIN_LOG_STD, MAX_LOG_STD);
        let decay = decay_weight(now_ms, self.updated_at_ms);
        let eff_n = (self.sample_count as f64) * decay;
        let p50_ms = self
            .stored_p50_ms
            .unwrap_or_else(|| mean_log.exp().round() as u64)
            .max(MIN_DURATION_MS as u64);
        let p80_ms = self
            .stored_p80_ms
            .unwrap_or_else(|| (mean_log + 0.841_621_23 * std_log).exp().round() as u64)
            .max(p50_ms);

        Some(CommandBucketSummary {
            effective_n: eff_n.max(0.1),
            sample_count: self.sample_count.min(u32::MAX as u64) as u32,
            mean_log,
            std_log,
            p50_ms,
            p80_ms,
            success_rate,
            weighted_samples: Vec::new(),
        })
    }
}

#[derive(Debug, Clone)]
struct CommandBucketSummary {
    effective_n: f64,
    sample_count: u32,
    mean_log: f64,
    std_log: f64,
    p50_ms: u64,
    p80_ms: u64,
    success_rate: f64,
    weighted_samples: Vec<(f64, f64)>,
}

/// 5-level Hierarchical Empirical Bayes store plus command-level and retry-penalty baselines.
#[derive(Debug, Clone, Default)]
pub struct HierarchicalBackoff {
    /// Disjoint leaf stage buckets keyed by `(repo_id, agent, model, archetype, stage)`.
    leaves: HashMap<LeafKey, SampleBucket>,
    /// Per-`(repo_id, command_sig)` command duration buckets (stored once per repo, or `__global__` if no repo).
    commands: HashMap<(String, String), CommandBucket>,
    /// Per-`repo_id` retry repair span buckets (stored once per repo, or `__global__` if no repo).
    retry_penalties: HashMap<String, SampleBucket>,
}

impl HierarchicalBackoff {
    pub fn new() -> Self {
        Self::default()
    }

    /// Observes a bare [`StageSpanRecord`] (stored under unknown repo/agent/model/archetype
    /// so it participates in L4 without polluting repo-specific L1/L2 buckets).
    pub fn observe_stage_span(&mut self, span: &StageSpanRecord) {
        let Some(duration_ms) = resolve_span_duration(span) else {
            return;
        };
        if matches!(span.stage_kind, StageKind::Idle | StageKind::Done) {
            return;
        }
        let ts = span.ended_at_ms.unwrap_or(span.started_at_ms);
        let key = LeafKey {
            repo_id: None,
            agent: String::new(),
            model: "*".to_string(),
            archetype: TaskArchetype::Unknown,
            stage_kind: span.stage_kind,
        };
        self.leaves.entry(key).or_default().push(duration_ms, ts);
        if span.retry_round >= 1 {
            self.retry_penalties
                .entry(GLOBAL_REPO_ID.to_string())
                .or_default()
                .push(duration_ms, ts);
        }
    }

    /// Observes a [`StageSpanRecord`] together with full hierarchy metadata (L1 through L4).
    pub fn observe_stage_span_with_context(
        &mut self,
        span: &StageSpanRecord,
        repo_id: Option<&str>,
        agent: &AgentKind,
        model: Option<&str>,
        archetype: TaskArchetype,
    ) {
        if let Some(obs) = StageObservation::from_span(
            span,
            repo_id.map(str::to_string),
            agent.clone(),
            model.map(str::to_string),
            archetype,
        ) {
            self.observe_stage_sample(&obs);
        }
    }

    /// Observes an enriched [`StageObservation`] once in its exact disjoint leaf bucket.
    pub fn observe_stage_sample(&mut self, obs: &StageObservation) {
        if obs.duration_ms == 0 || matches!(obs.stage_kind, StageKind::Idle | StageKind::Done) {
            return;
        }
        let clean_repo = obs
            .repo_id
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(str::to_string);
        let key = LeafKey {
            repo_id: clean_repo.clone(),
            agent: obs.agent.as_str().to_string(),
            model: normalize_model_key(obs.model.as_deref()),
            archetype: obs.archetype,
            stage_kind: obs.stage_kind,
        };
        self.leaves
            .entry(key)
            .or_default()
            .push(obs.duration_ms, obs.observed_at_ms);

        if obs.retry_round >= 1 {
            let retry_key = clean_repo.unwrap_or_else(|| GLOBAL_REPO_ID.to_string());
            self.retry_penalties
                .entry(retry_key)
                .or_default()
                .push(obs.duration_ms, obs.observed_at_ms);
        }
    }

    /// Hydrates a persisted [`CommandStatRecord`] into the command baseline store.
    pub fn observe_command_stat(&mut self, stat: &CommandStatRecord) {
        if stat.command_sig.trim().is_empty() {
            return;
        }
        let repo_key = if stat.repo_id.trim().is_empty() {
            GLOBAL_REPO_ID.to_string()
        } else {
            stat.repo_id.clone()
        };
        let key = (repo_key, stat.command_sig.clone());
        self.commands
            .entry(key)
            .or_default()
            .load_from_record(stat);
    }

    /// Records a single completed shell command run into its own repository bucket (or `__global__`
    /// when `repo_id` is absent) so cross-repo shrinkage never double-counts a repo's own runs.
    pub fn observe_command_execution(
        &mut self,
        repo_id: Option<&str>,
        command_sig: &str,
        duration_ms: u64,
        succeeded: bool,
        now_ms: i64,
    ) {
        let sig = command_sig.trim();
        if sig.is_empty() || duration_ms == 0 {
            return;
        }
        let repo_key = repo_id
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .unwrap_or(GLOBAL_REPO_ID)
            .to_string();
        self.commands
            .entry((repo_key, sig.to_string()))
            .or_default()
            .record(duration_ms, succeeded, now_ms);
    }

    /// Bulk-loads bare [`StageSpanRecord`] and [`CommandStatRecord`] slices (e.g. from SQLite).
    pub fn load_from_records(
        &mut self,
        spans: &[StageSpanRecord],
        command_stats: &[CommandStatRecord],
    ) {
        for span in spans {
            self.observe_stage_span(span);
        }
        for stat in command_stats {
            self.observe_command_stat(stat);
        }
    }

    /// Bulk-loads enriched [`StageObservation`] and [`CommandStatRecord`] slices (full L1-L4).
    pub fn load_from_enriched_records(
        &mut self,
        spans: &[StageObservation],
        command_stats: &[CommandStatRecord],
    ) {
        for obs in spans {
            self.observe_stage_sample(obs);
        }
        for stat in command_stats {
            self.observe_command_stat(stat);
        }
    }

    /// Resolves the 5-level Empirical Bayes shrunk log-normal distribution at `now_ms`
    /// by partitioning all leaf buckets for `stage_kind` into 4 strictly mutually disjoint strata:
    /// - `L1`: `(repo, agent, model, archetype, stage)`
    /// - `L2 \ L1`: `(same repo, stage)` excluding `L1`
    /// - `L3 \ L1`: `(other repo, same agent, model, archetype, stage)`
    /// - `L4 \ (L2 ∪ L3)`: `(other repo, other agent/model, same archetype, stage)`
    pub fn resolve_stage(
        &self,
        repo_id: Option<&str>,
        agent: &AgentKind,
        model: Option<&str>,
        archetype: TaskArchetype,
        stage_kind: StageKind,
        now_ms: i64,
    ) -> ResolvedDistribution {
        let (mut mu, mut sigma) = static_l5_prior(archetype, stage_kind);
        let mut var = sigma * sigma;

        let clean_repo = repo_id.map(str::trim).filter(|r| !r.is_empty());
        let agent_str = agent.as_str();
        let model_str = normalize_model_key(model);

        let mut acc_l1 = StratumAccumulator::default();
        let mut acc_l2_excl = StratumAccumulator::default();
        let mut acc_l3_excl = StratumAccumulator::default();
        let mut acc_l4_excl = StratumAccumulator::default();
        let mut acc_l4_unknown_fallback = StratumAccumulator::default();

        for (key, bucket) in &self.leaves {
            if key.stage_kind != stage_kind || bucket.is_empty() {
                continue;
            }
            let match_repo = clean_repo.is_some() && key.repo_id.as_deref() == clean_repo;
            let match_agent_model =
                !key.agent.is_empty() && key.agent == agent_str && key.model == model_str;
            let match_arch = key.archetype == archetype;

            if match_repo {
                if match_agent_model && match_arch {
                    acc_l1.absorb_bucket(bucket, now_ms);
                } else {
                    acc_l2_excl.absorb_bucket(bucket, now_ms);
                }
            } else if match_agent_model && match_arch {
                acc_l3_excl.absorb_bucket(bucket, now_ms);
            } else if match_arch {
                acc_l4_excl.absorb_bucket(bucket, now_ms);
            } else if archetype != TaskArchetype::Unknown
                && key.archetype == TaskArchetype::Unknown
            {
                acc_l4_unknown_fallback.absorb_bucket(bucket, now_ms);
            }
        }

        let s_l1 = acc_l1.finish();
        let s_l2_excl = acc_l2_excl.finish();
        let s_l3_excl = acc_l3_excl.finish();
        let s_l4_exact = acc_l4_excl.finish();
        let s_l4_excl = if s_l4_exact.effective_n > 0.0 {
            s_l4_exact
        } else {
            acc_l4_unknown_fallback.finish()
        };

        // Sequential Empirical Bayes shrinkage over strictly disjoint strata (L5 -> L4 -> L3 -> L2 -> L1).
        if s_l4_excl.effective_n > 0.0 {
            apply_eb_shrinkage(&mut mu, &mut var, &s_l4_excl);
        }
        if s_l3_excl.effective_n > 0.0 {
            apply_eb_shrinkage(&mut mu, &mut var, &s_l3_excl);
        }
        if s_l2_excl.effective_n > 0.0 {
            apply_eb_shrinkage(&mut mu, &mut var, &s_l2_excl);
        }
        if s_l1.effective_n > 0.0 {
            apply_eb_shrinkage(&mut mu, &mut var, &s_l1);
        }

        // Report the most specific populated bucket level and its effective sample count.
        let (hit_level, hit_effective_n, hit_sample_count, hit_empirical) =
            if s_l1.effective_n >= 0.5 {
                (
                    BucketLevel::L1,
                    s_l1.effective_n,
                    s_l1.raw_count,
                    s_l1.weighted_samples,
                )
            } else if s_l2_excl.effective_n >= 0.5 {
                (
                    BucketLevel::L2,
                    s_l2_excl.effective_n,
                    s_l2_excl.raw_count,
                    s_l2_excl.weighted_samples,
                )
            } else if s_l3_excl.effective_n >= 0.5 {
                (
                    BucketLevel::L3,
                    s_l3_excl.effective_n,
                    s_l3_excl.raw_count,
                    s_l3_excl.weighted_samples,
                )
            } else if s_l4_excl.effective_n >= 0.5 {
                (
                    BucketLevel::L4,
                    s_l4_excl.effective_n,
                    s_l4_excl.raw_count,
                    s_l4_excl.weighted_samples,
                )
            } else {
                (BucketLevel::L5, 0.0, 0, Vec::new())
            };

        sigma = var.sqrt().clamp(MIN_LOG_STD, MAX_LOG_STD);

        ResolvedDistribution {
            mean_log: mu,
            std_log: sigma,
            bucket_level: hit_level,
            effective_n: hit_effective_n,
            sample_count: hit_sample_count,
            empirical_samples: hit_empirical,
        }
    }

    /// Resolves command-level duration statistics for `(repo_id, command_sig)`,
    /// shrinking repo-specific stats toward disjoint cross-repo/global stats with `k = 5`.
    pub fn resolve_command(
        &self,
        repo_id: Option<&str>,
        command_sig: &str,
        now_ms: i64,
    ) -> Option<CommandDistribution> {
        let sig = command_sig.trim();
        if sig.is_empty() {
            return None;
        }
        let clean_repo = repo_id.map(str::trim).filter(|r| !r.is_empty());

        let repo_summary = clean_repo
            .and_then(|repo| self.commands.get(&(repo.to_string(), sig.to_string())))
            .and_then(|b| b.summarize(now_ms));

        // Build disjoint cross-repo prior from all OTHER repositories' buckets first.
        let other_repos_summary = self.summarize_other_command_buckets(clean_repo, sig, now_ms);

        // Fall back to explicit `__global__` bucket only when no other-repo buckets exist
        // (and avoid double-counting when hydrated `__global__` has <= local count).
        let global_summary = other_repos_summary.or_else(|| {
            let g = self
                .commands
                .get(&(GLOBAL_REPO_ID.to_string(), sig.to_string()))
                .and_then(|b| b.summarize(now_ms))?;
            if let Some(ref local) = repo_summary {
                if g.sample_count <= local.sample_count {
                    return None;
                }
            }
            Some(g)
        });

        match (repo_summary, global_summary) {
            (Some(repo), Some(global)) => {
                let w = repo.effective_n / (repo.effective_n + SHRINKAGE_K);
                let mean_log = w * repo.mean_log + (1.0 - w) * global.mean_log;
                let w_var = (repo.effective_n - 1.0).max(0.0)
                    / ((repo.effective_n - 1.0).max(0.0) + SHRINKAGE_K);
                let var = w_var * repo.std_log * repo.std_log
                    + (1.0 - w_var) * global.std_log * global.std_log;
                let std_log = var.sqrt().clamp(MIN_LOG_STD, MAX_LOG_STD);
                let p50_ms = (w * repo.p50_ms as f64 + (1.0 - w) * global.p50_ms as f64)
                    .round()
                    .max(MIN_DURATION_MS) as u64;
                let p80_ms = (w * repo.p80_ms as f64 + (1.0 - w) * global.p80_ms as f64)
                    .round()
                    .max(p50_ms as f64) as u64;
                let success_rate = w * repo.success_rate + (1.0 - w) * global.success_rate;
                Some(CommandDistribution {
                    mean_log,
                    std_log,
                    p50_ms,
                    p80_ms,
                    effective_n: repo.effective_n,
                    sample_count: repo.sample_count,
                    success_rate,
                    is_repo_specific: true,
                    empirical_samples: repo.weighted_samples,
                })
            }
            (Some(repo), None) => Some(CommandDistribution {
                mean_log: repo.mean_log,
                std_log: repo.std_log,
                p50_ms: repo.p50_ms,
                p80_ms: repo.p80_ms,
                effective_n: repo.effective_n,
                sample_count: repo.sample_count,
                success_rate: repo.success_rate,
                is_repo_specific: true,
                empirical_samples: repo.weighted_samples,
            }),
            (None, Some(global)) => Some(CommandDistribution {
                mean_log: global.mean_log,
                std_log: global.std_log,
                p50_ms: global.p50_ms,
                p80_ms: global.p80_ms,
                effective_n: global.effective_n,
                sample_count: global.sample_count,
                success_rate: global.success_rate,
                is_repo_specific: false,
                empirical_samples: global.weighted_samples,
            }),
            (None, None) => None,
        }
    }

    fn summarize_other_command_buckets(
        &self,
        exclude_repo: Option<&str>,
        sig: &str,
        now_ms: i64,
    ) -> Option<CommandBucketSummary> {
        let mut sum_w = 0.0;
        let mut sum_wx = 0.0;
        let mut weighted_samples = Vec::new();
        let mut total_count = 0u64;
        let mut total_success = 0u64;

        for ((k_repo, k_sig), bucket) in &self.commands {
            if k_sig != sig || k_repo == GLOBAL_REPO_ID {
                continue;
            }
            if exclude_repo.is_some_and(|r| r == k_repo) {
                continue;
            }
            if !bucket.samples.is_empty() {
                total_count = total_count.saturating_add(bucket.sample_count);
                total_success = total_success.saturating_add(bucket.success_count);
                for s in &bucket.samples {
                    let w = decay_weight(now_ms, s.observed_at_ms);
                    if !w.is_finite() || w <= 1e-9 {
                        continue;
                    }
                    let dur = (s.duration_ms as f64).clamp(MIN_DURATION_MS, MAX_DURATION_MS);
                    sum_w += w;
                    sum_wx += w * dur.ln();
                    weighted_samples.push((dur, w));
                }
            } else if let Some(s) = bucket.summarize(now_ms) {
                total_count = total_count.saturating_add(bucket.sample_count);
                total_success = total_success.saturating_add(bucket.success_count);
                sum_w += s.effective_n;
                sum_wx += s.effective_n * s.mean_log;
            }
        }

        if sum_w <= 1e-9 || total_count == 0 {
            return None;
        }

        let mean_log = (sum_wx / sum_w).clamp(MIN_DURATION_MS.ln(), MAX_DURATION_MS.ln());
        let std_log = if weighted_samples.len() > 1 {
            let mut sum_w_sq = 0.0;
            for &(dur, w) in &weighted_samples {
                let d = dur.ln() - mean_log;
                sum_w_sq += w * d * d;
            }
            (sum_w_sq / sum_w).max(0.0).sqrt().clamp(MIN_LOG_STD, MAX_LOG_STD)
        } else {
            0.55
        };
        let p50 = weighted_quantile(&weighted_samples, 0.50).unwrap_or_else(|| mean_log.exp());
        let p80 = weighted_quantile(&weighted_samples, 0.80)
            .unwrap_or_else(|| (mean_log + 0.841_621_23 * std_log).exp());

        Some(CommandBucketSummary {
            effective_n: sum_w,
            sample_count: total_count.min(u32::MAX as u64) as u32,
            mean_log,
            std_log,
            p50_ms: p50.round().max(MIN_DURATION_MS) as u64,
            p80_ms: p80.round().max(p50).max(MIN_DURATION_MS) as u64,
            success_rate: (total_success as f64 / total_count as f64).clamp(0.0, 1.0),
            weighted_samples,
        })
    }

    /// Resolves the per-round retry repair penalty `(p50_ms, p80_ms)` for `repo_id`,
    /// shrinking disjoint cross-repo retry observations and then local `repo_id` retry
    /// observations against the DESIGN.md Section 5.3 cold-start prior (`55s` P50 / `90s` P80).
    pub fn resolve_retry_penalty(&self, repo_id: Option<&str>, now_ms: i64) -> (u64, u64) {
        // Cold-start prior: +45s..90s per retry round (P50 = 55s, P80 = 90s)
        let mut mu = 55_000.0_f64.ln();
        let mut var = 0.58_f64 * 0.58_f64;

        let clean_repo = repo_id.map(str::trim).filter(|r| !r.is_empty());

        let mut acc_other = StratumAccumulator::default();
        let mut acc_local = StratumAccumulator::default();

        for (key, bucket) in &self.retry_penalties {
            if bucket.is_empty() {
                continue;
            }
            if clean_repo.is_some_and(|r| r == key) {
                acc_local.absorb_bucket(bucket, now_ms);
            } else {
                acc_other.absorb_bucket(bucket, now_ms);
            }
        }

        let other = acc_other.finish();
        if other.effective_n > 0.0 {
            apply_eb_shrinkage(&mut mu, &mut var, &other);
        }

        let local = acc_local.finish();
        if local.effective_n > 0.0 {
            apply_eb_shrinkage(&mut mu, &mut var, &local);
        }

        let std = var.sqrt().clamp(0.30, 1.0);
        let p50 = mu.exp().round().clamp(20_000.0, 240_000.0) as u64;
        let p80 = (mu + 0.841_621_23 * std)
            .exp()
            .round()
            .max(p50 as f64 * 1.35)
            .clamp(35_000.0, 420_000.0) as u64;
        (p50, p80)
    }

    /// Total number of populated disjoint leaf stage buckets.
    pub fn bucket_count(&self) -> usize {
        self.leaves.len()
    }

    /// Total number of tracked `(repo_id, command_sig)` entries.
    pub fn command_stat_count(&self) -> usize {
        self.commands.len()
    }
}

/// Computes the 30-day half-life exponential decay weight for an observation timestamp.
pub fn decay_weight(now_ms: i64, observed_at_ms: i64) -> f64 {
    let age_ms = now_ms.saturating_sub(observed_at_ms).max(0) as f64;
    (-std::f64::consts::LN_2 * (age_ms / DECAY_HALF_LIFE_MS)).exp()
}

/// Applies Empirical Bayes shrinkage (`w = n / (n + k)`) to update `(mu, var)` in place.
fn apply_eb_shrinkage(mu: &mut f64, var: &mut f64, summary: &BucketSummary) {
    let n = summary.effective_n;
    if !n.is_finite() || n <= 0.0 {
        return;
    }
    let w_mean = n / (n + SHRINKAGE_K);
    let prior_mu = *mu;
    let new_mu = w_mean * summary.mean_log + (1.0 - w_mean) * prior_mu;

    // Only shrink variance once we have >1 effective sample so a single sample never collapses std.
    let n_var = (n - 1.0).max(0.0);
    let w_var = n_var / (n_var + SHRINKAGE_K);
    let new_var = w_var * summary.var_log + (1.0 - w_var) * (*var);

    *mu = new_mu.clamp(MIN_DURATION_MS.ln(), MAX_DURATION_MS.ln());
    *var = new_var.clamp(MIN_LOG_STD * MIN_LOG_STD, MAX_LOG_STD * MAX_LOG_STD);
}

/// Static Day-0 L5 global log-normal priors `(mean_log, std_log)` matching DESIGN.md Section 5.1.
pub fn static_l5_prior(archetype: TaskArchetype, stage_kind: StageKind) -> (f64, f64) {
    let (base_p50_ms, base_std): (f64, f64) = match stage_kind {
        StageKind::Exploring => (28_000.0, 0.64),     // ~15-48s
        StageKind::Planning => (35_000.0, 0.74),      // ~18-65s
        StageKind::Coding => (60_000.0, 0.77),        // ~30-115s
        StageKind::ExplicitStep => (45_000.0, 0.74),  // ~24-85s
        StageKind::Verifying => (40_000.0, 0.80),     // ~20-80s
        StageKind::Summarizing => (15_000.0, 0.72),   // ~8-28s
        StageKind::Idle | StageKind::Done => (1.0, MIN_LOG_STD),
    };

    let mult = match (archetype, stage_kind) {
        (TaskArchetype::Qa, StageKind::Exploring) => 0.75,
        (TaskArchetype::Qa, StageKind::Summarizing) => 0.85,
        (TaskArchetype::Qa, _) => 0.65,
        (TaskArchetype::Bugfix, StageKind::Verifying) => 1.15,
        (TaskArchetype::Bugfix, _) => 0.90,
        (TaskArchetype::Feature, StageKind::Coding | StageKind::ExplicitStep) => 1.15,
        (TaskArchetype::Feature, _) => 1.05,
        (TaskArchetype::Refactor, StageKind::Coding | StageKind::ExplicitStep) => 1.35,
        (TaskArchetype::Refactor, StageKind::Verifying) => 1.25,
        (TaskArchetype::Refactor, _) => 1.15,
        (TaskArchetype::Unknown, _) => 1.0,
    };

    ((base_p50_ms * mult).max(MIN_DURATION_MS).ln(), base_std)
}

/// Computes a weighted quantile `q` in `[0.0, 1.0]` over `(value, weight)` pairs.
pub fn weighted_quantile(samples: &[(f64, f64)], q: f64) -> Option<f64> {
    if samples.is_empty() || !q.is_finite() {
        return None;
    }
    let mut sorted: Vec<(f64, f64)> = samples
        .iter()
        .copied()
        .filter(|&(v, w)| v.is_finite() && w.is_finite() && w > 0.0)
        .collect();
    if sorted.is_empty() {
        return None;
    }
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));

    let total_w: f64 = sorted.iter().map(|&(_, w)| w).sum();
    if total_w <= 0.0 {
        return None;
    }

    let target = q.clamp(0.0, 1.0) * total_w;
    let mut cum_w = 0.0;
    for &(val, w) in &sorted {
        cum_w += w;
        if cum_w >= target {
            return Some(val);
        }
    }
    sorted.last().map(|&(v, _)| v)
}

fn normalize_model_key(model: Option<&str>) -> String {
    model
        .map(|m| m.trim().to_ascii_lowercase())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| "*".to_string())
}

fn resolve_span_duration(span: &StageSpanRecord) -> Option<u64> {
    if let Some(d) = span.duration_ms {
        return (d > 0).then_some(d);
    }
    let ended = span.ended_at_ms?;
    let diff = ended.saturating_sub(span.started_at_ms);
    (diff > 0).then_some(diff as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decay_weight_matches_30_day_half_life() {
        let now = 1_800_000_000_000_i64;
        let w0 = decay_weight(now, now);
        assert!((w0 - 1.0).abs() < 1e-9);

        let w30 = decay_weight(now, now - (DECAY_HALF_LIFE_MS as i64));
        assert!((w30 - 0.5).abs() < 1e-6);

        let w60 = decay_weight(now, now - (2.0 * DECAY_HALF_LIFE_MS) as i64);
        assert!((w60 - 0.25).abs() < 1e-6);
    }

    #[test]
    fn l1_to_l5_shrinkage_progresses_smoothly_with_sample_size() {
        let now = 1_800_000_000_000_i64;
        let mut backoff = HierarchicalBackoff::new();

        // Day-0: hits L5 static prior
        let l5 = backoff.resolve_stage(
            Some("repo/a"),
            &AgentKind::ClaudeCode,
            Some("claude-sonnet"),
            TaskArchetype::Feature,
            StageKind::Verifying,
            now,
        );
        assert_eq!(l5.bucket_level, BucketLevel::L5);
        let l5_p50 = l5.baseline_p50_ms();
        assert!((30_000..=60_000).contains(&l5_p50));

        // Add L2 data for repo/a (10 samples of 15s under a different model)
        for i in 0..10 {
            backoff.observe_stage_sample(&StageObservation {
                repo_id: Some("repo/a".into()),
                agent: AgentKind::Codex,
                model: Some("gpt-codex".into()),
                archetype: TaskArchetype::Bugfix,
                stage_kind: StageKind::Verifying,
                duration_ms: 15_000,
                observed_at_ms: now - i * 1_000,
                retry_round: 0,
            });
        }

        // Querying repo/a with claude-sonnet (no L1 yet) should hit L2!
        let l2 = backoff.resolve_stage(
            Some("repo/a"),
            &AgentKind::ClaudeCode,
            Some("claude-sonnet"),
            TaskArchetype::Feature,
            StageKind::Verifying,
            now,
        );
        assert_eq!(l2.bucket_level, BucketLevel::L2);
        assert!(
            l2.baseline_p50_ms() < l5_p50,
            "L2 samples (15s) should pull estimate below L5 ({l5_p50}ms), got {}ms",
            l2.baseline_p50_ms()
        );

        // Now add 25 L1 samples of 90s for (repo/a, claude_code, claude-sonnet, Feature, Verifying)
        for i in 0..25 {
            backoff.observe_stage_sample(&StageObservation {
                repo_id: Some("repo/a".into()),
                agent: AgentKind::ClaudeCode,
                model: Some("claude-sonnet".into()),
                archetype: TaskArchetype::Feature,
                stage_kind: StageKind::Verifying,
                duration_ms: 90_000,
                observed_at_ms: now - i * 1_000,
                retry_round: 0,
            });
        }

        let l1 = backoff.resolve_stage(
            Some("repo/a"),
            &AgentKind::ClaudeCode,
            Some("claude-sonnet"),
            TaskArchetype::Feature,
            StageKind::Verifying,
            now,
        );
        assert_eq!(l1.bucket_level, BucketLevel::L1);
        assert!(l1.effective_n > 24.0);
        assert!(
            l1.baseline_p50_ms() > 65_000 && l1.baseline_p50_ms() <= 95_000,
            "expected L1 p50 near 90s, got {}ms",
            l1.baseline_p50_ms()
        );

        // Querying a different repo with same (agent, model, archetype, stage) hits L3!
        let l3 = backoff.resolve_stage(
            Some("repo/other"),
            &AgentKind::ClaudeCode,
            Some("claude-sonnet"),
            TaskArchetype::Feature,
            StageKind::Verifying,
            now,
        );
        assert_eq!(l3.bucket_level, BucketLevel::L3);
    }

    #[test]
    fn old_samples_decay_while_recent_samples_dominate() {
        let now = 1_800_000_000_000_i64;
        let old_ts = now - (4.0 * DECAY_HALF_LIFE_MS) as i64; // 120 days ago -> weight 1/16
        let mut backoff = HierarchicalBackoff::new();

        for i in 0..10 {
            backoff.observe_stage_sample(&StageObservation {
                repo_id: Some("repo/decay".into()),
                agent: AgentKind::ClaudeCode,
                model: Some("claude-sonnet".into()),
                archetype: TaskArchetype::Feature,
                stage_kind: StageKind::Coding,
                duration_ms: 200_000,
                observed_at_ms: old_ts - i * 1_000,
                retry_round: 0,
            });
        }
        for i in 0..10 {
            backoff.observe_stage_sample(&StageObservation {
                repo_id: Some("repo/decay".into()),
                agent: AgentKind::ClaudeCode,
                model: Some("claude-sonnet".into()),
                archetype: TaskArchetype::Feature,
                stage_kind: StageKind::Coding,
                duration_ms: 20_000,
                observed_at_ms: now - i * 1_000,
                retry_round: 0,
            });
        }

        let resolved = backoff.resolve_stage(
            Some("repo/decay"),
            &AgentKind::ClaudeCode,
            Some("claude-sonnet"),
            TaskArchetype::Feature,
            StageKind::Coding,
            now,
        );
        assert!(
            resolved.baseline_p50_ms() < 40_000,
            "recent 20s samples should dominate 120-day-old 200s samples, got {}ms",
            resolved.baseline_p50_ms()
        );
    }

    #[test]
    fn hydrates_from_command_stat_record_and_stage_span_record() {
        let now = 1_800_000_000_000_i64;
        let mut backoff = HierarchicalBackoff::new();

        let span = StageSpanRecord {
            span_id: 1,
            turn_id: "t1".into(),
            session_id: "s1".into(),
            stage_kind: StageKind::Exploring,
            stage_label: "Exploring".into(),
            step_index: None,
            retry_round: 0,
            started_at_ms: now - 12_000,
            ended_at_ms: Some(now),
            duration_ms: Some(12_000),
            tool_count: 3,
            fail_count: 0,
        };
        let cmd = CommandStatRecord {
            repo_id: "repo/x".into(),
            command_sig: "cargo test".into(),
            sample_count: 12,
            success_count: 11,
            p50_ms: Some(38_000),
            p80_ms: Some(54_000),
            mean_log_ms: Some(38_000.0_f64.ln()),
            std_log_ms: Some(0.42),
            recent_samples_ms: vec![34_000, 36_000, 38_000, 40_000, 52_000],
            updated_at_ms: now,
        };

        backoff.load_from_records(&[span], &[cmd]);
        assert!(backoff.bucket_count() >= 1);
        assert_eq!(backoff.command_stat_count(), 1);

        let resolved_cmd = backoff
            .resolve_command(Some("repo/x"), "cargo test", now)
            .expect("command stat resolved");
        assert!(resolved_cmd.is_repo_specific);
        assert!(resolved_cmd.p50_ms >= 35_000 && resolved_cmd.p50_ms <= 42_000);
    }

    #[test]
    fn disjoint_strata_prevent_rolling_eviction_corruption_and_l2_l4_double_counting() {
        let now = 1_800_000_000_000_i64;
        let mut backoff = HierarchicalBackoff::new();

        // 1. Exact single-sample weight w = 1/6 (no double counting)
        let (prior_mu, _) = static_l5_prior(TaskArchetype::Feature, StageKind::Coding);
        let sample_ms = 240_000u64;
        backoff.observe_stage_sample(&StageObservation {
            repo_id: Some("repo/single".into()),
            agent: AgentKind::ClaudeCode,
            model: Some("claude-sonnet".into()),
            archetype: TaskArchetype::Feature,
            stage_kind: StageKind::Coding,
            duration_ms: sample_ms,
            observed_at_ms: now,
            retry_round: 0,
        });
        let resolved_single = backoff.resolve_stage(
            Some("repo/single"),
            &AgentKind::ClaudeCode,
            Some("claude-sonnet"),
            TaskArchetype::Feature,
            StageKind::Coding,
            now,
        );
        let expected_single = (1.0 / 6.0) * (sample_ms as f64).ln() + (5.0 / 6.0) * prior_mu;
        assert!((resolved_single.mean_log - expected_single).abs() < 1e-6);

        // 2. Same repo + same archetype + different agent/model MUST NOT be counted in both L4 and L2!
        let mut b2 = HierarchicalBackoff::new();
        b2.observe_stage_sample(&StageObservation {
            repo_id: Some("repo/shared".into()),
            agent: AgentKind::Codex,
            model: Some("gpt-codex".into()),
            archetype: TaskArchetype::Feature,
            stage_kind: StageKind::Coding,
            duration_ms: 240_000,
            observed_at_ms: now,
            retry_round: 0,
        });
        let r_l2 = b2.resolve_stage(
            Some("repo/shared"),
            &AgentKind::ClaudeCode,
            Some("claude-sonnet"),
            TaskArchetype::Feature,
            StageKind::Coding,
            now,
        );
        assert_eq!(r_l2.bucket_level, BucketLevel::L2);
        // Must have exact single-stratum weight w = 1/6, NOT 1 - (5/6)^2!
        assert!((r_l2.mean_log - expected_single).abs() < 1e-6);

        // 3. Heavy multi-agent traffic > 200 samples cannot cause subtraction blow-up!
        let mut b3 = HierarchicalBackoff::new();
        for i in 0..190 {
            b3.observe_stage_sample(&StageObservation {
                repo_id: Some("repo/a".into()),
                agent: AgentKind::ClaudeCode,
                model: Some("claude-sonnet".into()),
                archetype: TaskArchetype::Feature,
                stage_kind: StageKind::Verifying,
                duration_ms: 1_000,
                observed_at_ms: now - 300_000 + i * 10,
                retry_round: 0,
            });
        }
        for i in 0..250 {
            b3.observe_stage_sample(&StageObservation {
                repo_id: Some("repo/b".into()),
                agent: AgentKind::Codex,
                model: Some("gpt-codex".into()),
                archetype: TaskArchetype::Feature,
                stage_kind: StageKind::Verifying,
                duration_ms: 600_000,
                observed_at_ms: now - 10_000 + i * 10,
                retry_round: 0,
            });
        }
        let r_heavy = b3.resolve_stage(
            Some("repo/c"),
            &AgentKind::ClaudeCode,
            Some("claude-sonnet"),
            TaskArchetype::Feature,
            StageKind::Verifying,
            now,
        );
        assert!(r_heavy.mean_log.is_finite());
        assert!(
            r_heavy.mean_log >= MIN_DURATION_MS.ln() && r_heavy.mean_log <= MAX_DURATION_MS.ln(),
            "mean_log out of bounds: {}",
            r_heavy.mean_log
        );
        assert!(r_heavy.baseline_p50_ms() <= MAX_DURATION_MS as u64);

        // 4. Retry penalty does not double-count local repo into global
        let mut b4 = HierarchicalBackoff::new();
        b4.observe_stage_sample(&StageObservation {
            repo_id: Some("repo/retry".into()),
            agent: AgentKind::ClaudeCode,
            model: None,
            archetype: TaskArchetype::Bugfix,
            stage_kind: StageKind::Verifying,
            duration_ms: 180_000,
            observed_at_ms: now,
            retry_round: 1,
        });
        let (p50, _) = b4.resolve_retry_penalty(Some("repo/retry"), now);
        let expected_retry_mu = (1.0 / 6.0) * 180_000.0_f64.ln() + (5.0 / 6.0) * 55_000.0_f64.ln();
        let expected_retry_p50 = expected_retry_mu.exp().round() as u64;
        assert!(
            p50.abs_diff(expected_retry_p50) <= 2,
            "expected single-counted retry p50={expected_retry_p50}, got {p50}"
        );
    }
}
