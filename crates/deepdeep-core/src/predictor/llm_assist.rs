//! Optional default-disabled sparse semantic LLM helper supporting local Ollama
//! (`http://127.0.0.1:11434/api/chat`) and OpenAI-compatible chat endpoints
//! (DESIGN.md Section 5.5).
//!
//! Hard guardrails:
//! - Strictly disabled by default (`enabled == false` or `provider == LlmProvider::None`).
//! - Hard 4-second request timeout (`timeout_ms.clamp(500, 4_000)`).
//! - Max concurrency `1` (non-blocking skip when another call is already in flight).
//! - Per-session cooldown (default 60 seconds).
//! - Strict JSON schema parsing with complexity factor clamped to `[0.6, 2.2]`.
//! - Silent fallback (`None`) on any network, timeout, HTTP, or schema error.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Semaphore;
use tracing::debug;

use crate::config::{LlmAssistSettings, LlmProvider};
use crate::event::{redact_secrets, AnomalyKind, TaskArchetype};

/// Hard upper bound on LLM assist HTTP timeouts (4 seconds, DESIGN.md Section 5.5).
pub const MAX_LLM_TIMEOUT_MS: u64 = 4_000;

/// Lower clamp on LLM opening complexity multiplier (DESIGN.md Section 5.5).
pub const MIN_COMPLEXITY_FACTOR: f64 = 0.6;

/// Upper clamp on LLM opening complexity multiplier (DESIGN.md Section 5.5).
pub const MAX_COMPLEXITY_FACTOR: f64 = 2.2;

/// Coarse semantic complexity tier returned by opening prompt classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComplexityTier {
    Simple,
    Medium,
    Large,
}

impl ComplexityTier {
    fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "simple" | "small" | "trivial" => Some(Self::Simple),
            "medium" | "normal" | "moderate" => Some(Self::Medium),
            "large" | "complex" | "hard" => Some(Self::Large),
            _ => None,
        }
    }

    fn default_factor(self) -> f64 {
        match self {
            Self::Simple => 0.75,
            Self::Medium => 1.0,
            Self::Large => 1.55,
        }
    }
}

/// Validated result of an opening-turn semantic classification request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct OpeningComplexityResult {
    pub archetype: TaskArchetype,
    pub tier: ComplexityTier,
    pub complexity_factor: f64,
}

/// Validated result of a stall or retry-loop Chinese diagnostic request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AnomalyDiagnosisResult {
    pub diagnosis_zh: String,
}

/// Optional sparse HTTP client for Ollama / OpenAI-compatible fast-model semantic assist.
#[derive(Debug, Clone)]
pub struct LlmAssistClient {
    settings: LlmAssistSettings,
    http: reqwest::Client,
    /// Concurrency guard enforcing at most 1 in-flight request (DESIGN.md Section 5.5).
    in_flight: Arc<Semaphore>,
    /// Per-session last-invocation timestamps in UTC milliseconds for cooldown gating.
    session_cooldowns: Arc<Mutex<HashMap<String, i64>>>,
}

impl LlmAssistClient {
    /// Builds a client respecting the configured hard timeout (clamped to `[500ms, 4000ms]`).
    pub fn new(settings: LlmAssistSettings) -> Result<Self, reqwest::Error> {
        let timeout_ms = settings.timeout_ms.clamp(500, MAX_LLM_TIMEOUT_MS);
        let http = reqwest::Client::builder()
            .timeout(Duration::from_millis(timeout_ms))
            .build()?;
        Ok(Self {
            settings,
            http,
            in_flight: Arc::new(Semaphore::new(1)),
            session_cooldowns: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// Returns whether semantic LLM assistance is currently enabled and permitted to fire.
    pub fn is_enabled(&self) -> bool {
        if !self.settings.enabled {
            return false;
        }
        match self.settings.provider {
            LlmProvider::None => false,
            LlmProvider::Ollama => !self.settings.endpoint.trim().is_empty(),
            LlmProvider::OpenAiCompatible => {
                self.settings.consent_granted && !self.settings.endpoint.trim().is_empty()
            }
        }
    }

    /// Accessor for the configured HTTP client.
    pub fn http_client(&self) -> &reqwest::Client {
        &self.http
    }

    /// Accessor for the immutable LLM assist settings snapshot.
    pub fn settings(&self) -> &LlmAssistSettings {
        &self.settings
    }

    /// Checks whether `session_id` is outside its cooldown window at `now_ms`.
    pub fn can_invoke_for_session(&self, session_id: &str, now_ms: i64) -> bool {
        if !self.is_enabled() {
            return false;
        }
        let cooldown_ms = (self.settings.cooldown_secs as i64).saturating_mul(1_000);
        let guard = self
            .session_cooldowns
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match guard.get(session_id) {
            Some(&last_ms) => now_ms.saturating_sub(last_ms) >= cooldown_ms,
            None => true,
        }
    }

    /// Classifies an opening turn prompt into an archetype and clamped complexity factor `[0.6, 2.2]`.
    ///
    /// Silently returns `None` if disabled, cooling down, busy, or if any network/parse error occurs.
    pub async fn classify_opening_turn(
        &self,
        session_id: &str,
        prompt_summary: &str,
        now_ms: i64,
    ) -> Option<OpeningComplexityResult> {
        let trimmed = prompt_summary.trim();
        if trimmed.is_empty() || !self.can_invoke_for_session(session_id, now_ms) {
            return None;
        }
        let _permit = self.in_flight.try_acquire().ok()?;
        if !self.try_claim_cooldown(session_id, now_ms) {
            return None;
        }

        let scrubbed = truncate_chars(&redact_secrets(trimmed), 400);
        let system_prompt = concat!(
            "You classify software engineering tasks for ETA estimation. ",
            "Return ONLY valid JSON matching schema: ",
            "{\"archetype\":\"qa|bugfix|feature|refactor|unknown\",",
            "\"tier\":\"simple|medium|large\",",
            "\"complexity_factor\":1.0}. ",
            "complexity_factor must be a number in [0.6, 2.2]."
        );
        let user_prompt = format!("Task prompt summary:\n{scrubbed}");

        let raw = self.send_chat_json(system_prompt, &user_prompt).await?;
        parse_opening_complexity_json(&raw)
    }

    /// Generates a concise Chinese diagnosis when a session enters `Stalled` or `Retrying` (`round >= 2`).
    ///
    /// Silently returns `None` if disabled, cooling down, busy, or if any network/parse error occurs.
    pub async fn diagnose_anomaly(
        &self,
        session_id: &str,
        anomaly: AnomalyKind,
        retry_round: u32,
        recent_summaries: &[String],
        now_ms: i64,
    ) -> Option<AnomalyDiagnosisResult> {
        match anomaly {
            AnomalyKind::Stalled => {}
            AnomalyKind::Retrying if retry_round >= 2 => {}
            _ => return None,
        }
        if !self.can_invoke_for_session(session_id, now_ms) {
            return None;
        }
        let _permit = self.in_flight.try_acquire().ok()?;
        if !self.try_claim_cooldown(session_id, now_ms) {
            return None;
        }

        let recent_block: String = recent_summaries
            .iter()
            .rev()
            .take(5)
            .rev()
            .enumerate()
            .map(|(i, s)| format!("{}. {}", i + 1, truncate_chars(&redact_secrets(s), 160)))
            .collect::<Vec<_>>()
            .join("\n");

        let system_prompt = concat!(
            "You diagnose why a local coding agent appears stalled or stuck in a retry loop. ",
            "Return ONLY valid JSON matching schema: {\"diagnosis_zh\":\"一句不超过45字的中文诊断\"}. ",
            "Be concise, factual, and avoid speculation."
        );
        let user_prompt = format!(
            "Anomaly: {} (retry_round={})\nRecent redacted events:\n{}",
            anomaly.as_str(),
            retry_round,
            recent_block
        );

        let raw = self.send_chat_json(system_prompt, &user_prompt).await?;
        parse_anomaly_diagnosis_json(&raw)
    }

    fn try_claim_cooldown(&self, session_id: &str, now_ms: i64) -> bool {
        if !self.is_enabled() {
            return false;
        }
        let cooldown_ms = (self.settings.cooldown_secs as i64).saturating_mul(1_000);
        let mut guard = self
            .session_cooldowns
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(&last_ms) = guard.get(session_id) {
            if now_ms.saturating_sub(last_ms) < cooldown_ms {
                return false;
            }
        }
        guard.insert(session_id.to_string(), now_ms);
        true
    }

    async fn send_chat_json(&self, system_prompt: &str, user_prompt: &str) -> Option<String> {
        match self.settings.provider {
            LlmProvider::None => None,
            LlmProvider::Ollama => self.send_ollama(system_prompt, user_prompt).await,
            LlmProvider::OpenAiCompatible => {
                self.send_openai_compatible(system_prompt, user_prompt).await
            }
        }
    }

    async fn send_ollama(&self, system_prompt: &str, user_prompt: &str) -> Option<String> {
        let url = resolve_ollama_chat_url(&self.settings.endpoint);
        let body = json!({
            "model": self.settings.model,
            "stream": false,
            "format": "json",
            "options": {
                "temperature": 0.1
            },
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": user_prompt }
            ]
        });

        let resp = match self.http.post(&url).json(&body).send().await {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                debug!(status = %r.status(), "ollama assist returned non-success status; falling back");
                return None;
            }
            Err(err) => {
                debug!(error = %err, "ollama assist request failed; falling back silently");
                return None;
            }
        };

        let parsed: Value = resp.json().await.ok()?;
        parsed
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    async fn send_openai_compatible(
        &self,
        system_prompt: &str,
        user_prompt: &str,
    ) -> Option<String> {
        let url = resolve_openai_chat_url(&self.settings.endpoint);
        let body = json!({
            "model": self.settings.model,
            "temperature": 0.1,
            "response_format": { "type": "json_object" },
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": user_prompt }
            ]
        });

        let mut req = self.http.post(&url).json(&body);
        if let Some(key) = self
            .settings
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
        {
            req = req.bearer_auth(key);
        }

        let resp = match req.send().await {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                debug!(status = %r.status(), "openai-compatible assist returned non-success status; falling back");
                return None;
            }
            Err(err) => {
                debug!(error = %err, "openai-compatible assist request failed; falling back silently");
                return None;
            }
        };

        let parsed: Value = resp.json().await.ok()?;
        parsed
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
            .map(str::to_string)
    }
}

/// Resolves the Ollama chat API endpoint URL (`http://127.0.0.1:11434/api/chat`).
pub fn resolve_ollama_chat_url(base: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    if trimmed.ends_with("/api/chat") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/api/chat")
    }
}

/// Resolves an OpenAI-compatible chat completions URL (`.../v1/chat/completions`).
pub fn resolve_openai_chat_url(base: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/chat/completions")
    } else {
        format!("{trimmed}/v1/chat/completions")
    }
}

/// Strictly parses and clamps an opening complexity JSON payload from an LLM response.
pub fn parse_opening_complexity_json(raw: &str) -> Option<OpeningComplexityResult> {
    let json_slice = extract_json_object(raw)?;
    let value: Value = serde_json::from_str(json_slice).ok()?;
    let obj = value.as_object()?;

    let tier = obj
        .get("tier")
        .and_then(Value::as_str)
        .and_then(ComplexityTier::from_str_loose)?;

    let archetype = obj
        .get("archetype")
        .and_then(Value::as_str)
        .map(TaskArchetype::from_str_loose)
        .unwrap_or(TaskArchetype::Unknown);

    let raw_factor = match obj.get("complexity_factor") {
        Some(v) => v.as_f64()?,
        None => tier.default_factor(),
    };
    if !raw_factor.is_finite() {
        return None;
    }

    Some(OpeningComplexityResult {
        archetype,
        tier,
        complexity_factor: raw_factor.clamp(MIN_COMPLEXITY_FACTOR, MAX_COMPLEXITY_FACTOR),
    })
}

/// Strictly parses an anomaly diagnosis JSON payload from an LLM response.
pub fn parse_anomaly_diagnosis_json(raw: &str) -> Option<AnomalyDiagnosisResult> {
    let json_slice = extract_json_object(raw)?;
    let value: Value = serde_json::from_str(json_slice).ok()?;
    let obj = value.as_object()?;

    let diagnosis = obj
        .get("diagnosis_zh")
        .or_else(|| obj.get("diagnosis"))
        .and_then(Value::as_str)?
        .trim();

    if diagnosis.is_empty() {
        return None;
    }

    Some(AnomalyDiagnosisResult {
        diagnosis_zh: truncate_chars(&redact_secrets(diagnosis), 120),
    })
}

fn extract_json_object(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    // Strip optional ```json ... ``` markdown fence if a model included it.
    let stripped = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .map(|s| s.trim().trim_end_matches("```").trim())
        .unwrap_or(trimmed);

    let start = stripped.find('{')?;
    let end = stripped.rfind('}')?;
    (end >= start).then_some(&stripped[start..=end])
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, c) in s.chars().enumerate() {
        if idx >= max_chars {
            break;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_by_default_and_consent_guarded() {
        let default_client = LlmAssistClient::new(LlmAssistSettings::default()).unwrap();
        assert!(!default_client.is_enabled());
        assert!(!default_client.can_invoke_for_session("s1", 100_000));

        // OpenAI-compatible requires explicit consent
        let mut openai = LlmAssistSettings {
            enabled: true,
            provider: LlmProvider::OpenAiCompatible,
            endpoint: "https://api.example.com".into(),
            consent_granted: false,
            ..Default::default()
        };
        let client_no_consent = LlmAssistClient::new(openai.clone()).unwrap();
        assert!(!client_no_consent.is_enabled());

        openai.consent_granted = true;
        let client_ok = LlmAssistClient::new(openai).unwrap();
        assert!(client_ok.is_enabled());
    }

    #[test]
    fn enforces_60s_per_session_cooldown() {
        let settings = LlmAssistSettings {
            enabled: true,
            provider: LlmProvider::Ollama,
            cooldown_secs: 60,
            ..Default::default()
        };
        let client = LlmAssistClient::new(settings).unwrap();

        assert!(client.try_claim_cooldown("sess_a", 1_000_000));
        // Within 60s window for sess_a: blocked
        assert!(!client.try_claim_cooldown("sess_a", 1_030_000));
        // Different session is independent
        assert!(client.try_claim_cooldown("sess_b", 1_030_000));
        // After 60s for sess_a: allowed again
        assert!(client.try_claim_cooldown("sess_a", 1_060_000));
    }

    #[test]
    fn parses_and_clamps_strict_json_schemas() {
        let parsed = parse_opening_complexity_json(
            r#"```json
            {"archetype":"refactor","tier":"large","complexity_factor":3.8}
            ```"#,
        )
        .unwrap();
        assert_eq!(parsed.archetype, TaskArchetype::Refactor);
        assert_eq!(parsed.tier, ComplexityTier::Large);
        assert_eq!(parsed.complexity_factor, MAX_COMPLEXITY_FACTOR);

        let low = parse_opening_complexity_json(
            r#"{"archetype":"qa","tier":"simple","complexity_factor":0.1}"#,
        )
        .unwrap();
        assert_eq!(low.complexity_factor, MIN_COMPLEXITY_FACTOR);

        // Missing required tier or malformed JSON rejected cleanly
        assert!(parse_opening_complexity_json("not json").is_none());
        assert!(parse_opening_complexity_json(r#"{"archetype":"qa"}"#).is_none());

        let diag = parse_anomaly_diagnosis_json(
            r#"{"diagnosis_zh":"pytest 连续因数据库连接超时失败，建议检查测试环境"}"#,
        )
        .unwrap();
        assert!(diag.diagnosis_zh.contains("pytest"));
        assert!(parse_anomaly_diagnosis_json(r#"{"diagnosis_zh":"   "}"#).is_none());
    }

    #[test]
    fn resolves_ollama_and_openai_urls() {
        assert_eq!(
            resolve_ollama_chat_url("http://127.0.0.1:11434"),
            "http://127.0.0.1:11434/api/chat"
        );
        assert_eq!(
            resolve_ollama_chat_url("http://127.0.0.1:11434/api/chat/"),
            "http://127.0.0.1:11434/api/chat"
        );
        assert_eq!(
            resolve_openai_chat_url("https://api.openai.com"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            resolve_openai_chat_url("https://api.openai.com/v1"),
            "https://api.openai.com/v1/chat/completions"
        );
    }

    #[tokio::test]
    async fn disabled_client_returns_none_without_network() {
        let client = LlmAssistClient::new(LlmAssistSettings::default()).unwrap();
        assert!(client
            .classify_opening_turn("s1", "refactor entire engine", 1_000_000)
            .await
            .is_none());
        assert!(client
            .diagnose_anomaly(
                "s1",
                AnomalyKind::Stalled,
                0,
                &["Running cargo test".into()],
                1_000_000
            )
            .await
            .is_none());
    }

    #[tokio::test]
    async fn concurrency_skip_does_not_burn_session_cooldown() {
        let settings = LlmAssistSettings {
            enabled: true,
            provider: LlmProvider::Ollama,
            cooldown_secs: 60,
            ..Default::default()
        };
        let client = LlmAssistClient::new(settings).unwrap();

        // Simulate another session holding the single concurrency permit.
        let held_permit = client.in_flight.try_acquire().expect("permit available");

        // Both opening classification and anomaly diagnosis must skip cleanly WITHOUT burning cooldown.
        assert!(client
            .classify_opening_turn("sess_b", "Implement feature", 1_000_000)
            .await
            .is_none());
        assert!(client
            .diagnose_anomaly(
                "sess_b",
                AnomalyKind::Stalled,
                0,
                &["Waiting...".into()],
                1_000_500
            )
            .await
            .is_none());

        drop(held_permit);

        // Immediately after permit is released (1s later, well inside 60s), sess_b is STILL eligible!
        assert!(client.can_invoke_for_session("sess_b", 1_001_000));
    }
}
