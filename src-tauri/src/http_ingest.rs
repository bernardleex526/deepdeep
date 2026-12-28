//! Local loopback HTTP Ingest API (`127.0.0.1:<port>`) matching DESIGN.md Section 3.2 & 6.3.
//!
//! Security guarantees:
//! - Strictly binds to `127.0.0.1` (never `0.0.0.0`).
//! - Rejects unexpected cross-origin browser `Origin` headers with `403 Forbidden`.
//! - Enforces constant-time Bearer Token verification on `POST /v1/events` (`401 Unauthorized`).
//! - Returns `202 Accepted` immediately after queueing parsed events so hook scripts exit in <15ms.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use deepdeep_core::adapters::generic_http::parse_http_events_batch;
use deepdeep_core::collector::{correlate_event, EventSender};
use deepdeep_core::CORE_VERSION;
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

/// Maximum consecutive port offsets probed when the preferred port is already in use.
const MAX_PORT_RETRIES: u16 = 20;

#[derive(Debug, Error)]
pub enum IngestError {
    #[error("failed to bind loopback HTTP ingest port starting at {start_port}: {source}")]
    BindFailed {
        start_port: u16,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Clone)]
pub struct IngestServerState {
    token: String,
    sender: EventSender,
    redact_secrets: Arc<AtomicBool>,
    active_sessions: Arc<AtomicUsize>,
    bound_port: u16,
}

/// Non-sensitive response returned by `GET /v1/health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
    pub port: u16,
    pub active_sessions: usize,
}

/// Handle to a running loopback HTTP ingest server.
pub struct HttpIngestHandle {
    pub addr: SocketAddr,
    pub task: JoinHandle<()>,
}

/// Builds the Axum router for `GET /v1/health` and `POST /v1/events`.
pub fn build_router(state: IngestServerState) -> Router {
    Router::new()
        .route("/v1/health", get(handle_health))
        .route("/v1/events", post(handle_events))
        .with_state(state)
}

/// Binds strictly on `127.0.0.1` (incrementing port up to `MAX_PORT_RETRIES` if busy; pass `0`
/// for an OS-assigned ephemeral port in tests) and spawns the Axum server task.
pub async fn spawn_http_ingest(
    preferred_port: u16,
    token: String,
    sender: EventSender,
    redact_secrets: Arc<AtomicBool>,
    active_sessions: Arc<AtomicUsize>,
) -> Result<HttpIngestHandle, IngestError> {
    let listener = bind_loopback_listener(preferred_port).await?;
    let addr = listener.local_addr().map_err(|source| IngestError::BindFailed {
        start_port: preferred_port,
        source,
    })?;

    let state = IngestServerState {
        token,
        sender,
        redact_secrets,
        active_sessions,
        bound_port: addr.port(),
    };
    let app = build_router(state);

    info!(addr = %addr, "starting DeepDeep loopback HTTP ingest server");
    let task = tokio::spawn(async move {
        if let Err(err) = axum::serve(listener, app).await {
            warn!(error = %err, "loopback HTTP ingest server exited with error");
        }
    });

    Ok(HttpIngestHandle { addr, task })
}

/// Probes `GET http://127.0.0.1:<port>/v1/health` with a short timeout.
pub async fn probe_ingest_health(port: u16) -> Result<HealthResponse, reqwest::Error> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(500))
        .build()?;
    client
        .get(format!("http://127.0.0.1:{port}/v1/health"))
        .send()
        .await?
        .error_for_status()?
        .json::<HealthResponse>()
        .await
}

async fn bind_loopback_listener(preferred_port: u16) -> Result<TcpListener, IngestError> {
    if preferred_port == 0 {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        return TcpListener::bind(addr)
            .await
            .map_err(|source| IngestError::BindFailed {
                start_port: 0,
                source,
            });
    }

    let mut last_err = None;
    for offset in 0..=MAX_PORT_RETRIES {
        let Some(port) = preferred_port.checked_add(offset) else {
            break;
        };
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        match TcpListener::bind(addr).await {
            Ok(listener) => return Ok(listener),
            Err(err) => {
                debug!(port, error = %err, "preferred HTTP ingest port unavailable; trying next");
                last_err = Some(err);
            }
        }
    }

    Err(IngestError::BindFailed {
        start_port: preferred_port,
        source: last_err.unwrap_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::AddrInUse, "no free loopback port found")
        }),
    })
}

async fn handle_health(
    State(state): State<IngestServerState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if !is_allowed_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "forbidden origin" })),
        )
            .into_response();
    }

    let body = HealthResponse {
        status: "ok".to_string(),
        version: CORE_VERSION.to_string(),
        port: state.bound_port,
        active_sessions: state.active_sessions.load(Ordering::Relaxed),
    };
    (StatusCode::OK, Json(body)).into_response()
}

async fn handle_events(
    State(state): State<IngestServerState>,
    headers: HeaderMap,
    body: String,
) -> impl IntoResponse {
    if !is_allowed_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "forbidden browser origin" })),
        )
            .into_response();
    }

    if !is_authorized(&headers, &state.token) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid or missing bearer token" })),
        )
            .into_response();
    }

    let redact = state.redact_secrets.load(Ordering::Relaxed);
    let mut events = match parse_http_events_batch(&body, redact) {
        Ok(ev) => ev,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": err.to_string() })),
            )
                .into_response();
        }
    };

    let mut accepted = 0usize;
    for ev in &mut events {
        correlate_event(ev);
        if state.sender.try_send(ev.clone()).is_ok() {
            accepted += 1;
        }
    }

    (StatusCode::ACCEPTED, Json(json!({ "accepted": accepted }))).into_response()
}

fn is_allowed_origin(headers: &HeaderMap) -> bool {
    let Some(origin_val) = headers.get(header::ORIGIN) else {
        return true;
    };
    let Ok(origin) = origin_val.to_str() else {
        return false;
    };
    let lower = origin.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "tauri://localhost"
            | "http://tauri.localhost"
            | "https://tauri.localhost"
            | "http://localhost"
            | "http://127.0.0.1"
    ) {
        return true;
    }

    if let Some(port_str) = lower
        .strip_prefix("http://localhost:")
        .or_else(|| lower.strip_prefix("http://127.0.0.1:"))
    {
        return !port_str.is_empty()
            && port_str.bytes().all(|b| b.is_ascii_digit())
            && port_str.parse::<u16>().is_ok();
    }

    false
}

fn is_authorized(headers: &HeaderMap, expected_token: &str) -> bool {
    let Some(auth) = headers.get(header::AUTHORIZATION) else {
        return false;
    };
    let Ok(auth_str) = auth.to_str() else {
        return false;
    };
    let Some(provided) = auth_str.strip_prefix("Bearer ").map(str::trim) else {
        return false;
    };
    constant_time_eq(provided.as_bytes(), expected_token.as_bytes())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tokio::sync::mpsc;

    #[tokio::test]
    async fn http_ingest_enforces_auth_origin_health_and_orca_batch() {
        let (tx, mut rx) = mpsc::channel(64);
        let redact = Arc::new(AtomicBool::new(true));
        let active = Arc::new(AtomicUsize::new(2));
        let token = "test_super_secret_local_bearer_token_1234567890".to_string();

        let handle = spawn_http_ingest(0, token.clone(), tx, redact, active)
            .await
            .unwrap();
        let port = handle.addr.port();
        assert!(handle.addr.ip().is_loopback());

        // 1. Health endpoint works without auth and leaks no token
        let health = probe_ingest_health(port).await.unwrap();
        assert_eq!(health.status, "ok");
        assert_eq!(health.port, port);
        assert_eq!(health.active_sessions, 2);

        let client = reqwest::Client::new();
        let events_url = format!("http://127.0.0.1:{port}/v1/events");

        // 2. Missing/wrong bearer token returns 401
        let unauth = client
            .post(&events_url)
            .body(r#"{"agent":"claude_code","session_id":"s1","event_type":"tool_start"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let wrong_token = client
            .post(&events_url)
            .header(header::AUTHORIZATION, "Bearer wrong-token")
            .body(r#"{"agent":"claude_code","session_id":"s1","event_type":"tool_start"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(wrong_token.status(), StatusCode::UNAUTHORIZED);

        // 3. External & crafted spoofed browser Origin headers are rejected with 403
        for evil_origin in [
            "https://evil.example.com",
            "http://localhost:80@evil.com",
            "http://127.0.0.1:80.evil.com",
            "http://localhost:99999",
        ] {
            let bad_origin = client
                .post(&events_url)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::ORIGIN, evil_origin)
                .body(r#"{"agent":"claude_code","session_id":"s1","event_type":"tool_start"}"#)
                .send()
                .await
                .unwrap();
            assert_eq!(
                bad_origin.status(),
                StatusCode::FORBIDDEN,
                "expected 403 for crafted origin {evil_origin}"
            );
        }

        // 4. Valid Orca 3-worktree fixture batch returns 202 Accepted and queues all 24 events
        let fixture_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../fixtures/orca/http_events_worktree.json");
        let fixture_json = std::fs::read_to_string(fixture_path).unwrap();
        let resp = client
            .post(&events_url)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::ORIGIN, "http://localhost:1420")
            .header(header::CONTENT_TYPE, "application/json")
            .body(fixture_json)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        let resp_json: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(resp_json.get("accepted").and_then(|v| v.as_u64()), Some(24));

        let mut received = 0usize;
        while rx.try_recv().is_ok() {
            received += 1;
        }
        assert_eq!(received, 24);

        handle.task.abort();
    }

    #[tokio::test]
    async fn http_ingest_auto_increments_when_preferred_port_is_busy() {
        let occupied = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .unwrap();
        let busy_port = occupied.local_addr().unwrap().port();

        let (tx, _rx) = mpsc::channel(8);
        let handle = spawn_http_ingest(
            busy_port,
            "token_1234567890abcdef1234567890abcdef".to_string(),
            tx,
            Arc::new(AtomicBool::new(true)),
            Arc::new(AtomicUsize::new(0)),
        )
        .await
        .unwrap();

        assert!(handle.addr.port() > busy_port);
        assert!(handle.addr.port() <= busy_port.saturating_add(MAX_PORT_RETRIES));
        let health = probe_ingest_health(handle.addr.port()).await.unwrap();
        assert_eq!(health.port, handle.addr.port());

        handle.task.abort();
        drop(occupied);
    }
}
