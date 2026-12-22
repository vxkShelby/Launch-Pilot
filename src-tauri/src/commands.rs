//! Tauri IPC wrappers over `launchpilot_core::commands`. Behaviour, argument
//! names and JSON shapes are unchanged from v0.9.4 (see
//! .research/backend-contract.md); the logic and its tests live in the core.
//!
//! Threading: Tauri runs a plain `fn` command inline on the thread that
//! handles the IPC message, so a provider that waits on a registry scan, a
//! PowerShell spawn or a 4 s network timeout froze the window. Every command
//! that does real work below is `async` and hands its body to
//! `spawn_blocking` (Tauri's own runtime pool), so the webview thread never
//! waits on provider I/O and the per-launcher `provider_data` calls the
//! frontend fires together really do run concurrently.

use launchpilot_core::commands as core;
use launchpilot_core::commands::{PendingItem, ProviderResult, SpaceReport};

/// Static id list — fast, no registry/network/process work.
#[tauri::command]
pub fn launcher_ids() -> Vec<&'static str> {
    core::launcher_ids()
}

#[tauri::command]
pub async fn launcher_icon(launcher: String) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || core::launcher_icon(&launcher).map(|i| i.bmp_data_uri()))
        .await
        .unwrap_or(None)
}

#[tauri::command]
pub async fn game_icon(launcher: String, game_id: String) -> Option<String> {
    if !core::is_safe_id(&game_id) {
        return None;
    }
    tauri::async_runtime::spawn_blocking(move || core::game_icon(&launcher, &game_id).map(|i| i.bmp_data_uri()))
        .await
        .unwrap_or(None)
}

/// Resolves to None for an undetected launcher; rejects (Err string) only if
/// the worker thread itself fails.
#[tauri::command]
pub async fn provider_data(launcher: String) -> Result<Option<ProviderResult>, String> {
    tauri::async_runtime::spawn_blocking(move || core::provider_data(&launcher))
        .await
        .map_err(|e| format!("provider check failed: {e}"))
}

#[tauri::command]
pub async fn trigger_update(launcher: String, game_id: String) -> Result<(), String> {
    if !core::is_safe_id(&game_id) {
        return Err(format!("invalid game id: {game_id:?}"));
    }
    tauri::async_runtime::spawn_blocking(move || core::trigger_update(&launcher, &game_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn launch_game(launcher: String, game_id: String) -> Result<(), String> {
    if !core::is_safe_id(&game_id) {
        return Err(format!("invalid game id: {game_id:?}"));
    }
    tauri::async_runtime::spawn_blocking(move || core::launch_game(&launcher, &game_id))
        .await
        .map_err(|e| e.to_string())?
}

/// Report-only list of Steam leftovers. Reads folders only; nothing is
/// deleted and no delete command exists.
#[tauri::command]
pub async fn find_leftovers() -> Result<Vec<launchpilot_core::leftovers::Leftover>, String> {
    tauri::async_runtime::spawn_blocking(launchpilot_core::leftovers::find)
        .await
        .map_err(|e| format!("leftover scan failed: {e}"))
}

#[tauri::command]
pub async fn update_space(items: Vec<PendingItem>) -> Result<SpaceReport, String> {
    tauri::async_runtime::spawn_blocking(move || core::update_space(&items))
        .await
        .map_err(|e| format!("free-space check failed: {e}"))
}
