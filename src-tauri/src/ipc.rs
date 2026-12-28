//! Tauri v2 IPC command handlers matching `src/api/tauri.ts` and DESIGN.md Section 9.1 1:1.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use deepdeep_core::config::{AppSettings, SettingsPatch};
use deepdeep_core::skin::SkinManifest;
use deepdeep_core::types::{
    AnalyticsFilter, AnalyticsReport, ArchiveOpResult, DemoScenario, FocusResult, HistoryQuery,
    HookInstallResult, HookTarget, HudMode, HudSnapshot, PagedSessions, RetrainSummary,
    SessionTrace, SkinChangedEvent,
};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, State, WebviewUrl,
    WebviewWindowBuilder,
};
use tracing::debug;

use crate::hooks_installer;
use crate::tray::register_global_shortcut;
use crate::window_focus::{focus_window, FocusTarget};
use crate::{AppRuntime, EVENT_SKIN_CHANGED};

#[tauri::command]
pub fn get_hud_snapshot(state: State<'_, Arc<AppRuntime>>) -> Result<HudSnapshot, String> {
    Ok(state.build_snapshot())
}

#[tauri::command]
pub fn pin_session(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    session_id: Option<String>,
) -> Result<(), String> {
    state.pin_session(session_id);
    state.emit_snapshot_now(&app);
    Ok(())
}

#[tauri::command]
pub fn dismiss_session(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    session_id: String,
) -> Result<(), String> {
    state.dismiss_session(session_id);
    state.emit_snapshot_now(&app);
    Ok(())
}

#[tauri::command]
pub fn focus_session_window(
    state: State<'_, Arc<AppRuntime>>,
    session_id: String,
) -> Result<FocusResult, String> {
    let target = state.focus_target_for_session(&session_id);
    match target {
        Some(focus_target) => Ok(focus_window(&focus_target)),
        None => Ok(FocusResult {
            focused: false,
            strategy: "session_not_found".to_string(),
            needs_permission: false,
            permission_hint: None,
            message: format!("Session `{session_id}` is not currently active"),
        }),
    }
}

#[tauri::command]
pub fn set_hud_mode(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    mode: HudMode,
) -> Result<(), String> {
    state.set_hud_mode(mode);
    apply_hud_mode_window_geometry(&app, mode);
    state.emit_snapshot_now(&app);
    Ok(())
}

#[tauri::command]
pub fn get_archive_size(state: State<'_, Arc<AppRuntime>>) -> u64 {
    state.storage.lock().unwrap_or_else(|p| p.into_inner()).db_size_bytes()
}

#[tauri::command]
pub fn get_analytics(
    state: State<'_, Arc<AppRuntime>>,
    filter: AnalyticsFilter,
) -> Result<AnalyticsReport, String> {
    let storage = state.storage.lock().unwrap_or_else(|p| p.into_inner());
    storage.get_analytics(&filter).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_history_sessions(
    state: State<'_, Arc<AppRuntime>>,
    query: HistoryQuery,
) -> Result<PagedSessions, String> {
    let storage = state.storage.lock().unwrap_or_else(|p| p.into_inner());
    storage
        .list_history_sessions(&query)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_session_trace(
    state: State<'_, Arc<AppRuntime>>,
    session_id: String,
) -> Result<SessionTrace, String> {
    let storage = state.storage.lock().unwrap_or_else(|p| p.into_inner());
    storage
        .get_session_trace(&session_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("session `{session_id}` not found"))
}

#[tauri::command]
pub fn retrain_baseline(state: State<'_, Arc<AppRuntime>>) -> Result<RetrainSummary, String> {
    state.retrain_and_rehydrate().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn install_hooks(
    state: State<'_, Arc<AppRuntime>>,
    target: HookTarget,
) -> Result<HookInstallResult, String> {
    let port = state.active_http_port();
    hooks_installer::install_hooks(target, port, &state.paths.token_path, &state.paths.backups_dir)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn uninstall_hooks(target: HookTarget) -> Result<HookInstallResult, String> {
    hooks_installer::uninstall_hooks(target).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_skins(state: State<'_, Arc<AppRuntime>>) -> Result<Vec<SkinManifest>, String> {
    Ok(state.skin_loader.list_skins())
}

#[tauri::command]
pub fn import_skin_pack(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    path: String,
) -> Result<SkinManifest, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("skin pack path must not be empty".to_string());
    }
    let manifest = state
        .skin_loader
        .import_skin_pack(Path::new(trimmed))
        .map_err(|e| e.to_string())?;

    // Only notify live HUD to reload mascot assets if the imported pack replaces the active skin.
    let active_skin_id = state.settings_snapshot().hud.active_skin_id;
    if manifest.id == active_skin_id {
        let _ = app.emit(
            EVENT_SKIN_CHANGED,
            &SkinChangedEvent {
                skin_id: manifest.id.clone(),
                manifest: manifest.clone(),
            },
        );
    }
    Ok(manifest)
}

#[tauri::command]
pub fn set_active_skin(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    skin_id: String,
) -> Result<SkinManifest, String> {
    let manifest = state
        .skin_loader
        .get_skin(&skin_id)
        .map_err(|e| e.to_string())?;

    state
        .update_settings(SettingsPatch {
            hud: Some(deepdeep_core::config::HudSettingsPatch {
                active_skin_id: Some(manifest.id.clone()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .map_err(|e| e.to_string())?;

    let _ = app.emit(
        EVENT_SKIN_CHANGED,
        &SkinChangedEvent {
            skin_id: manifest.id.clone(),
            manifest: manifest.clone(),
        },
    );
    state.emit_snapshot_now(&app);
    Ok(manifest)
}

#[tauri::command]
pub fn get_settings(state: State<'_, Arc<AppRuntime>>) -> Result<AppSettings, String> {
    Ok(state.settings_snapshot())
}

#[tauri::command]
pub async fn update_settings(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    patch: SettingsPatch,
) -> Result<AppSettings, String> {
    let prev = state.settings_snapshot();

    // Validate & register any changed global shortcut BEFORE persisting; rollback on failure.
    if let Some(new_shortcut) = patch.hud.as_ref().and_then(|h| h.global_shortcut.as_deref()) {
        if new_shortcut.trim() != prev.hud.global_shortcut.trim() {
            if let Err(err) = register_global_shortcut(&app, new_shortcut) {
                let _ = register_global_shortcut(&app, &prev.hud.global_shortcut);
                return Err(err);
            }
        }
    }

    let requested_port = patch.http_port;
    let mut updated = state.update_settings(patch).map_err(|e| e.to_string())?;

    // Rebind the live loopback HTTP ingest server when http_port changed.
    if let Some(new_port) = requested_port {
        if new_port != state.active_http_port() {
            match state.inner().start_or_rebind_http_ingest(new_port).await {
                Ok(bound_port) => {
                    if bound_port != updated.http_port {
                        updated = state
                            .update_settings(SettingsPatch {
                                http_port: Some(bound_port),
                                ..Default::default()
                            })
                            .map_err(|e| e.to_string())?;
                    }
                }
                Err(err) => {
                    // Revert persisted http_port to the still-active port on bind failure.
                    let _ = state.update_settings(SettingsPatch {
                        http_port: Some(state.active_http_port()),
                        ..Default::default()
                    });
                    return Err(err);
                }
            }
        }
    }

    if updated.hud != prev.hud || updated.notifications != prev.notifications {
        app.emit("hud:preferences", serde_json::json!({
            "hud": updated.hud,
            "notifications": updated.notifications,
        })).map_err(|e| e.to_string())?;
    }
    state.emit_snapshot_now(&app);
    Ok(updated)
}

#[tauri::command]
pub fn export_archive(
    state: State<'_, Arc<AppRuntime>>,
    path: String,
) -> Result<ArchiveOpResult, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("export path must not be empty".to_string());
    }
    let storage = state.storage.lock().unwrap_or_else(|p| p.into_inner());
    storage
        .export_archive(Path::new(trimmed))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn import_archive(
    state: State<'_, Arc<AppRuntime>>,
    path: String,
) -> Result<ArchiveOpResult, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("import path must not be empty".to_string());
    }
    let result = {
        let mut storage = state.storage.lock().unwrap_or_else(|p| p.into_inner());
        storage
            .import_archive(Path::new(trimmed))
            .map_err(|e| e.to_string())?
    };
    state.rehydrate_predictor_from_storage().map_err(|e| e.to_string())?;
    Ok(result)
}

#[tauri::command]
pub fn set_demo_mode(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    enabled: bool,
    scenario: Option<DemoScenario>,
) -> Result<(), String> {
    state.set_demo_mode(enabled, scenario);
    state.emit_snapshot_now(&app);
    Ok(())
}

#[tauri::command]
pub fn open_dashboard_window(
    app: AppHandle,
    tab: Option<String>,
    session_id: Option<String>,
) -> Result<(), String> {
    open_or_focus_dashboard(&app, tab.as_deref(), session_id.as_deref())
        .map_err(|e| e.to_string())
}

/// Lazily creates or focuses the independent `dashboard` window (closing destroys its WebView
/// so idle desktop RAM stays within the 30–60MB budget from DESIGN.md Section 7.1).
pub fn open_or_focus_dashboard(
    app: &AppHandle,
    tab: Option<&str>,
    session_id: Option<&str>,
) -> tauri::Result<()> {
    let hash_route = build_dashboard_hash(tab, session_id);

    if let Some(existing) = app.get_webview_window("dashboard") {
        let _ = existing.show();
        let _ = existing.unminimize();
        let _ = existing.set_focus();
        if let Ok(json_hash) = serde_json::to_string(&hash_route) {
            let js = format!("window.location.hash = {json_hash};");
            let _ = existing.eval(&js);
        }
        return Ok(());
    }

    let url = format!("index.html{hash_route}");
    WebviewWindowBuilder::new(app, "dashboard", WebviewUrl::App(url.into()))
        .title("DeepDeep — 任务概览与分析")
        .inner_size(1120.0, 740.0)
        .min_inner_size(860.0, 560.0)
        .center()
        .resizable(true)
        .visible(true)
        .build()?;
    Ok(())
}

/// Builds the hash route for the Dashboard window, percent-encoding `session_id` so special
/// characters (`&`, `?`, `#`, `+`, `%`, spaces) never corrupt `URLSearchParams`.
pub fn build_dashboard_hash(tab: Option<&str>, session_id: Option<&str>) -> String {
    let tab_seg = match tab {
        Some("overview") => "overview",
        Some("history") => "history",
        Some("settings") => "settings",
        _ => "analytics",
    };
    match session_id.filter(|s| !s.trim().is_empty()) {
        Some(sid) => format!("#dashboard/{tab_seg}?session={}", percent_encode_component(sid)),
        None => format!("#dashboard/{tab_seg}"),
    }
}

fn percent_encode_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

/// Returns target logical `(width, height)` for each [`HudMode`].
pub fn hud_mode_logical_size(mode: HudMode) -> (f64, f64) {
    match mode {
        HudMode::Compact => (396.0, 108.0),
        HudMode::Queue => (404.0, 380.0),
        HudMode::Detail => (420.0, 520.0),
        HudMode::EdgePeek => (108.0, 92.0),
    }
}

/// Resizes the floating `hud` window cleanly for each [`HudMode`] and clamps its coordinates
/// inside the current monitor's usable work area (`monitor.work_area()`) using the target size
/// so async OS resize latency never clamps against stale pre-resize dimensions.
pub fn apply_hud_mode_window_geometry(app: &AppHandle, mode: HudMode) {
    let Some(win) = app.get_webview_window("hud") else {
        return;
    };

    let (width, height) = hud_mode_logical_size(mode);
    if let Err(err) = win.set_size(LogicalSize::new(width, height)) {
        debug!(error = %err, "failed to resize HUD window");
    }

    clamp_window_to_monitor_with_target(&win, Some((width, height)));
}

/// Ensures the HUD window stays within the visible work area of its current (or primary) monitor.
pub fn clamp_window_to_monitor(win: &tauri::WebviewWindow) {
    clamp_window_to_monitor_with_target(win, None);
}

fn clamp_window_to_monitor_with_target(
    win: &tauri::WebviewWindow,
    target_logical_size: Option<(f64, f64)>,
) {
    let monitor = win
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| win.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        return;
    };
    let (Ok(pos), Ok(current_size)) = (win.outer_position(), win.outer_size()) else {
        return;
    };

    let scale = monitor.scale_factor();
    let (win_w, win_h) = match target_logical_size {
        Some((lw, lh)) => (
            (lw * scale).ceil().max(current_size.width as f64) as i32,
            (lh * scale).ceil().max(current_size.height as f64) as i32,
        ),
        None => (current_size.width as i32, current_size.height as i32),
    };

    let margin: i32 = 12;
    let work_area = monitor.work_area();
    let mon_pos = work_area.position;
    let mon_size = work_area.size;

    let min_x = mon_pos.x + margin;
    let min_y = mon_pos.y + margin;
    let max_x = (mon_pos.x + mon_size.width as i32 - win_w - margin).max(min_x);
    let max_y = (mon_pos.y + mon_size.height as i32 - win_h - margin).max(min_y);

    let clamped_x = pos.x.clamp(min_x, max_x);
    let clamped_y = pos.y.clamp(min_y, max_y);

    if clamped_x != pos.x || clamped_y != pos.y {
        let _ = win.set_position(PhysicalPosition::new(clamped_x, clamped_y));
    }
}

/// Helper building a [`FocusTarget`] for tests or runtime callers.
pub fn build_focus_target(
    view: &deepdeep_core::types::SessionProgressView,
    pid: Option<u32>,
) -> FocusTarget {
    FocusTarget::from_session(view, pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashboard_hash_percent_encodes_special_session_id_chars() {
        assert_eq!(
            build_dashboard_hash(Some("history"), Some("sess/a&b?c#d+e%20f g")),
            "#dashboard/history?session=sess%2Fa%26b%3Fc%23d%2Be%2520f%20g"
        );
        assert_eq!(build_dashboard_hash(Some("settings"), None), "#dashboard/settings");
        assert_eq!(build_dashboard_hash(None, Some("   ")), "#dashboard/analytics");
        assert!(hud_mode_logical_size(HudMode::EdgePeek).0 >= 100.0);
    }
}
