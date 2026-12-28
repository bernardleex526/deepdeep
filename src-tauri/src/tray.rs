//! Native Tauri v2 System Tray and Global Shortcut registration (DESIGN.md Section 7.1 & 7.3).

use std::sync::Arc;

use tauri::menu::{MenuBuilder, MenuItemBuilder, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tracing::{debug, warn};

use crate::ipc::{clamp_window_to_monitor, open_or_focus_dashboard};
use crate::AppRuntime;

const MENU_TOGGLE_HUD: &str = "toggle_hud";
const MENU_TOGGLE_DND: &str = "toggle_dnd";
const MENU_OPEN_DASHBOARD: &str = "open_dashboard";
const MENU_TOGGLE_DEMO: &str = "toggle_demo";
const MENU_QUIT: &str = "quit";

/// Initializes the native system tray icon and menu.
pub fn setup_tray(app: &AppHandle, runtime: Arc<AppRuntime>) -> tauri::Result<()> {
    let toggle_hud = MenuItemBuilder::with_id(MENU_TOGGLE_HUD, "显示 / 隐藏悬浮 HUD").build(app)?;
    let toggle_dnd = MenuItemBuilder::with_id(MENU_TOGGLE_DND, "切换免打扰 (DND)").build(app)?;
    let open_dashboard =
        MenuItemBuilder::with_id(MENU_OPEN_DASHBOARD, "打开任务概览").build(app)?;
    let toggle_demo =
        MenuItemBuilder::with_id(MENU_TOGGLE_DEMO, "开启 / 关闭模拟演示模式").build(app)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit = MenuItemBuilder::with_id(MENU_QUIT, "退出 DeepDeep").build(app)?;

    let menu = MenuBuilder::new(app)
        .items(&[
            &toggle_hud,
            &toggle_dnd,
            &open_dashboard,
            &toggle_demo,
            &sep,
            &quit,
        ])
        .build()?;

    let rt_menu = Arc::clone(&runtime);
    let mut builder = TrayIconBuilder::with_id("deepdeep-tray")
        .tooltip("DeepDeep — 深潜鲸鱼娘 Agent 进度伴侣")
        .menu(&menu)
        .on_menu_event(move |app_handle, event| match event.id().as_ref() {
            MENU_TOGGLE_HUD => toggle_hud_visibility(app_handle),
            MENU_TOGGLE_DND => {
                rt_menu.toggle_dnd(app_handle);
            }
            MENU_OPEN_DASHBOARD => {
                if let Err(err) = open_or_focus_dashboard(app_handle, Some("overview"), None) {
                    warn!(error = %err, "failed to open dashboard from tray");
                }
            }
            MENU_TOGGLE_DEMO => {
                rt_menu.toggle_demo_mode(app_handle);
            }
            MENU_QUIT => {
                app_handle.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_hud_visibility(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    let _tray = builder.build(app)?;
    Ok(())
}

/// Validates and registers (or clears when empty) the global hotkey toggling floating HUD
/// visibility. Never clears existing hotkeys until the new shortcut syntax parses cleanly.
pub fn register_global_shortcut(app: &AppHandle, shortcut: &str) -> Result<(), String> {
    let trimmed = shortcut.trim();
    let manager = app.global_shortcut();

    if trimmed.is_empty() {
        manager
            .unregister_all()
            .map_err(|e| format!("failed to clear global shortcuts: {e}"))?;
        debug!("cleared global HUD toggle shortcut");
        return Ok(());
    }

    // Parse before unregistering so invalid syntax never wipes a working hotkey.
    let parsed: Shortcut = trimmed
        .parse()
        .map_err(|e| format!("invalid global shortcut `{trimmed}`: {e}"))?;

    let _ = manager.unregister_all();
    manager
        .on_shortcut(parsed, |app_handle, _shortcut, event| {
            if event.state() == ShortcutState::Pressed {
                toggle_hud_visibility(app_handle);
            }
        })
        .map_err(|e| format!("failed to register global shortcut `{trimmed}`: {e}"))?;

    debug!(shortcut = trimmed, "registered global HUD toggle shortcut");
    Ok(())
}

/// Toggles visibility of the floating `hud` window without stealing keyboard focus,
/// clamping inside the current monitor work area whenever re-shown.
pub fn toggle_hud_visibility(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("hud") {
        let visible = win.is_visible().unwrap_or(false);
        if visible {
            let _ = win.hide();
        } else {
            clamp_window_to_monitor(&win);
            let _ = win.show();
        }
    }
}
