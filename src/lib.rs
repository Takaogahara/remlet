use deadlock_core::analytics::{compute_match_grade, AnalyticsService};
use deadlock_core::api_client::DeadlockApiClient;
use deadlock_core::config::{normalize_account_id, rank_tiers_list};
use deadlock_core::db::{now_unix_f64, TrackerDB};
use deadlock_core::scoreboard_ocr::ocr_scoreboard_image;
use deadlock_core::steam_ingest::{detect_local_steam_users, SteamIngestService};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};

struct AppState {
    db: Arc<TrackerDB>,
    api: Arc<DeadlockApiClient>,
    analytics: Arc<AnalyticsService>,
    ingest: Arc<SteamIngestService>,
}

#[derive(Deserialize)]
struct SettingsUpdate {
    account_id: Option<u32>,
    api_key: Option<String>,
    steam_path: Option<String>,
    auto_ingest_enabled: Option<bool>,
    poll_interval_s: Option<u32>,
}

fn sanitized_settings(settings: &std::collections::HashMap<String, Value>) -> Value {
    let has_api_key = settings
        .get("api_key")
        .and_then(|v| v.as_str())
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    json!({
        "account_id": settings.get("account_id").cloned().unwrap_or(Value::Null),
        "has_api_key": has_api_key,
        "steam_path": settings.get("steam_path").and_then(|v| v.as_str()).unwrap_or(""),
        "auto_ingest_enabled": settings.get("auto_ingest_enabled").and_then(|v| v.as_bool()).unwrap_or(true),
        "poll_interval_s": settings.get("poll_interval_s").and_then(|v| v.as_u64()).unwrap_or(25),
        "session_start_ts": settings.get("session_start_ts").cloned().unwrap_or(Value::Null),
    })
}

#[tauri::command]
async fn get_bootstrap(state: State<'_, AppState>) -> Result<Value, String> {
    let settings = state.db.get_all_settings();
    let steam_dir = state.ingest.resolved_steam_dir();
    let local_users = detect_local_steam_users(steam_dir.as_deref());

    Ok(json!({
        "version": deadlock_core::VERSION,
        "runtime": "tauri",
        "settings": sanitized_settings(&settings),
        "local_steam_users": local_users,
        "bookmarks": state.db.list_bookmarks(),
        "ingest": state.ingest.status(),
        "rank_tiers": rank_tiers_list(),
    }))
}

#[tauri::command]
async fn update_settings(
    state: State<'_, AppState>,
    payload: SettingsUpdate,
) -> Result<Value, String> {
    if let Some(id) = payload.account_id {
        state.db.set_setting("account_id", &json!(id));
    }
    if let Some(key) = payload.api_key {
        if key.trim().is_empty() {
            state.db.set_setting("api_key", &Value::Null);
        } else {
            state.db.set_setting("api_key", &json!(key.trim()));
        }
    }
    if let Some(path) = payload.steam_path {
        if path.trim().is_empty() {
            state.db.set_setting("steam_path", &Value::Null);
        } else {
            state.db.set_setting("steam_path", &json!(path.trim()));
        }
    }
    if let Some(enabled) = payload.auto_ingest_enabled {
        state.db.set_setting("auto_ingest_enabled", &json!(enabled));
    }
    if let Some(poll_s) = payload.poll_interval_s {
        let clamped = poll_s.clamp(10, 300);
        state.db.set_setting("poll_interval_s", &json!(clamped));
    }
    let settings = state.db.get_all_settings();
    Ok(json!({
        "ok": true,
        "settings": sanitized_settings(&settings),
        "ingest": state.ingest.status(),
    }))
}

#[tauri::command]
async fn reset_session(state: State<'_, AppState>) -> Result<Value, String> {
    let ts = now_unix_f64();
    state.db.set_setting("session_start_ts", &json!(ts));
    Ok(json!({ "ok": true, "session_start_ts": ts }))
}

#[tauri::command]
async fn clear_session_reset(state: State<'_, AppState>) -> Result<Value, String> {
    state.db.set_setting("session_start_ts", &Value::Null);
    Ok(json!({ "ok": true, "session_start_ts": Value::Null }))
}

#[tauri::command]
async fn search_players(state: State<'_, AppState>, query: String) -> Result<Value, String> {
    if let Some(direct_id) = normalize_account_id(&query) {
        let profiles = state
            .api
            .get_steam_profiles(&[direct_id])
            .await
            .map_err(|e| e.to_string())?;
        let ranks = state
            .api
            .get_player_ranks(&[direct_id], false)
            .await
            .map_err(|e| e.to_string())?;
        let mut prof = profiles
            .get(&direct_id)
            .cloned()
            .unwrap_or_else(|| json!({ "account_id": direct_id, "personaname": format!("Player {direct_id}") }));
        let badge = ranks
            .get(&direct_id)
            .and_then(|r| r.get("badge"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        if let Some(obj) = prof.as_object_mut() {
            obj.insert("badge".into(), json!(badge));
        }
        return Ok(json!({ "results": [prof] }));
    }

    let results = state
        .api
        .search_players(query.trim(), 12)
        .await
        .map_err(|e| e.to_string())?;
    Ok(json!({ "results": results }))
}

#[tauri::command]
async fn get_session(
    state: State<'_, AppState>,
    account_id: u32,
    window: Option<String>,
    force_refetch: Option<bool>,
) -> Result<Value, String> {
    state
        .analytics
        .build_session_report(
            account_id,
            window.as_deref().unwrap_or("session"),
            force_refetch.unwrap_or(false),
        )
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_live_scout(
    state: State<'_, AppState>,
    account_id: u32,
    force_refresh: Option<bool>,
) -> Result<Value, String> {
    state
        .analytics
        .build_live_scout(account_id, force_refresh.unwrap_or(false))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn scout_lobby_text(
    state: State<'_, AppState>,
    account_id: u32,
    raw_text: String,
) -> Result<Value, String> {
    state
        .analytics
        .scout_custom_lobby(account_id, &raw_text)
        .await
        .map_err(|e| e.to_string())
}

#[derive(Deserialize)]
struct LiveCheckInInput {
    minutes: f64,
    kills: i64,
    deaths: i64,
    assists: i64,
    souls: i64,
    hero_damage: Option<i64>,
    obj_damage: Option<i64>,
    last_hits: Option<i64>,
    denies: Option<i64>,
    unspent_souls: Option<i64>,
}

#[tauri::command]
async fn evaluate_live_checkin(input: LiveCheckInInput) -> Result<Value, String> {
    let mins = input.minutes.max(1.0);
    let spm = (input.souls.max(0) as f64) / mins;
    let lh10 = (input.last_hits.unwrap_or(0).max(0) as f64) / mins * 10.0;
    let denies = input.denies.unwrap_or(0).max(0);
    let dpm = input
        .hero_damage
        .filter(|&v| v > 0)
        .map(|v| (v as f64) / mins);
    let odpm = input
        .obj_damage
        .filter(|&v| v > 0)
        .map(|v| (v as f64) / mins);
    let kda = ((input.kills + input.assists) as f64) / (input.deaths.max(1) as f64);

    let perf = compute_match_grade(
        input.kills.max(0),
        input.deaths.max(0),
        input.assists.max(0),
        spm,
        lh10,
        denies,
        dpm,
        odpm,
        false,
    );

    Ok(json!({
        "minutes": (mins * 10.0).round() / 10.0,
        "kills": input.kills.max(0),
        "deaths": input.deaths.max(0),
        "assists": input.assists.max(0),
        "kda": (kda * 100.0).round() / 100.0,
        "souls": input.souls.max(0),
        "hero_damage": input.hero_damage.unwrap_or(0).max(0),
        "obj_damage": input.obj_damage.unwrap_or(0).max(0),
        "last_hits": input.last_hits.unwrap_or(0).max(0),
        "denies": denies,
        "unspent_souls": input.unspent_souls.unwrap_or(0).max(0),
        "souls_per_min": (spm * 10.0).round() / 10.0,
        "damage_per_min": dpm.map(|v| (v * 10.0).round() / 10.0).unwrap_or(0.0),
        "obj_damage_per_min": odpm.map(|v| (v * 10.0).round() / 10.0).unwrap_or(0.0),
        "last_hits_per_10m": (lh10 * 10.0).round() / 10.0,
        "performance": perf,
        "checked_at": now_unix_f64(),
    }))
}

#[tauri::command]
async fn parse_scoreboard_image(
    image_base64: String,
    player_name: Option<String>,
) -> Result<Value, String> {
    let parsed = tokio::task::spawn_blocking(move || {
        ocr_scoreboard_image(&image_base64, player_name.as_deref())
    })
    .await
    .map_err(|e| format!("OCR task failed: {e}"))??;
    serde_json::to_value(parsed).map_err(|e| e.to_string())
}

#[tauri::command]
async fn scout_live_match_id(
    state: State<'_, AppState>,
    match_id: u64,
    account_id: u32,
) -> Result<Value, String> {
    state
        .analytics
        .scout_live_match_by_id(match_id, account_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_featured_live(state: State<'_, AppState>) -> Result<Value, String> {
    state
        .analytics
        .build_featured_live_matches()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_improvement(
    state: State<'_, AppState>,
    account_id: u32,
    hero_id: Option<u32>,
    current_tier: Option<u32>,
    target_tier: Option<u32>,
    days: Option<i64>,
) -> Result<Value, String> {
    state
        .analytics
        .build_improvement_report(
            account_id,
            hero_id,
            current_tier,
            target_tier,
            days.unwrap_or(45).clamp(7, 365),
        )
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_similar_peers(
    state: State<'_, AppState>,
    account_id: u32,
    hero_id: Option<u32>,
    radius: Option<usize>,
    days: Option<i64>,
) -> Result<Value, String> {
    state
        .analytics
        .build_peer_comparison(
            account_id,
            hero_id,
            radius.unwrap_or(3).clamp(1, 6),
            days.unwrap_or(45).clamp(7, 365),
        )
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn compare_players(
    state: State<'_, AppState>,
    account_a: u32,
    account_b: u32,
    hero_id: Option<u32>,
    days: Option<i64>,
) -> Result<Value, String> {
    state
        .analytics
        .build_player_comparison(
            account_a,
            account_b,
            hero_id,
            days.unwrap_or(60).clamp(7, 365),
        )
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_match_detail(
    state: State<'_, AppState>,
    match_id: u64,
    focus_account_id: Option<u32>,
) -> Result<Value, String> {
    state
        .analytics
        .build_match_detail(match_id, focus_account_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn sync_match(
    state: State<'_, AppState>,
    account_id: u32,
    match_id: u64,
) -> Result<Value, String> {
    state
        .analytics
        .sync_match_for_account(account_id, match_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_meta_tier_list(
    state: State<'_, AppState>,
    min_tier: Option<u32>,
    max_tier: Option<u32>,
    days: Option<i64>,
) -> Result<Value, String> {
    state
        .analytics
        .build_meta_tier_list(min_tier, max_tier, days.unwrap_or(14).clamp(3, 90))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_hero_meta(
    state: State<'_, AppState>,
    hero_id: u32,
    min_tier: Option<u32>,
    max_tier: Option<u32>,
    same_lane: Option<bool>,
    days: Option<i64>,
) -> Result<Value, String> {
    state
        .analytics
        .build_hero_meta_detail(
            hero_id,
            min_tier,
            max_tier,
            same_lane.unwrap_or(false),
            days.unwrap_or(14).clamp(3, 90),
        )
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_social_report(
    state: State<'_, AppState>,
    account_id: u32,
    min_matches: Option<u32>,
) -> Result<Value, String> {
    state
        .analytics
        .build_social_report(account_id, min_matches.unwrap_or(2))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_leaderboard(
    state: State<'_, AppState>,
    region: String,
    hero_id: Option<u32>,
) -> Result<Value, String> {
    state
        .analytics
        .build_leaderboard_report(&region, hero_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_match_note(
    state: State<'_, AppState>,
    match_id: u64,
    note: String,
    tags: Vec<String>,
) -> Result<Value, String> {
    let saved = state.db.save_match_note(match_id, &note, tags);
    Ok(json!({ "ok": true, "note": saved }))
}

#[tauri::command]
async fn add_bookmark(
    state: State<'_, AppState>,
    account_id: u32,
    label: String,
    tag: Option<String>,
    avatar_url: Option<String>,
) -> Result<Value, String> {
    let item = state.db.upsert_bookmark(
        account_id,
        &label,
        tag.as_deref().unwrap_or("friend"),
        avatar_url.as_deref(),
    );
    Ok(json!({ "ok": true, "bookmark": item, "bookmarks": state.db.list_bookmarks() }))
}

#[tauri::command]
async fn remove_bookmark(state: State<'_, AppState>, account_id: u32) -> Result<Value, String> {
    state.db.delete_bookmark(account_id);
    Ok(json!({ "ok": true, "bookmarks": state.db.list_bookmarks() }))
}

#[tauri::command]
async fn trigger_ingest_scan(state: State<'_, AppState>) -> Result<Value, String> {
    let result = state.ingest.scan_once(true).await;
    Ok(json!({ "result": result, "status": state.ingest.status() }))
}

#[tauri::command]
async fn clear_cache(state: State<'_, AppState>) -> Result<Value, String> {
    let removed = state.db.cache_clear();
    Ok(json!({ "ok": true, "removed": removed }))
}

fn theme_window_icon(theme: tauri::Theme) -> tauri::image::Image<'static> {
    match theme {
        tauri::Theme::Light => tauri::include_image!("icons/icon-light.png"),
        _ => tauri::include_image!("icons/icon.png"),
    }
}

#[tauri::command]
async fn toggle_overlay(app: AppHandle) -> Result<Value, String> {
    if let Some(win) = app.get_webview_window("overlay") {
        let _ = win.show();
        let _ = win.set_focus();
        return Ok(json!({ "ok": true, "opened": true }));
    }

    let overlay_win = WebviewWindowBuilder::new(&app, "overlay", WebviewUrl::App("overlay.html".into()))
        .title("Remlet Mini-HUD")
        .inner_size(420.0, 720.0)
        .min_inner_size(340.0, 420.0)
        .always_on_top(true)
        .decorations(false)
        .resizable(true)
        .build()
        .map_err(|e| e.to_string())?;
    let theme = overlay_win.theme().unwrap_or(tauri::Theme::Dark);
    let _ = overlay_win.set_icon(theme_window_icon(theme));

    Ok(json!({ "ok": true, "opened": true }))
}

#[tauri::command]
async fn focus_main_window(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.set_focus();
    }
    Ok(())
}

#[tauri::command]
async fn close_overlay(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("overlay") {
        let _ = win.close();
    }
    Ok(())
}

#[tauri::command]
fn set_app_theme(app: AppHandle, theme: String) {
    let tauri_theme = if theme.eq_ignore_ascii_case("light") {
        tauri::Theme::Light
    } else {
        tauri::Theme::Dark
    };
    let icon = theme_window_icon(tauri_theme);
    for label in ["main", "overlay"] {
        if let Some(win) = app.get_webview_window(label) {
            let _ = win.set_theme(Some(tauri_theme));
            let _ = win.set_icon(icon.clone());
        }
    }
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    app.exit(0);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let db = Arc::new(TrackerDB::open(None).expect("failed to initialize SQLite database"));
    let api = Arc::new(DeadlockApiClient::new(Arc::clone(&db), None));
    let analytics = Arc::new(AnalyticsService::new(Arc::clone(&db), Arc::clone(&api)));
    let ingest = Arc::new(SteamIngestService::new(Arc::clone(&db), Arc::clone(&api)));

    let bg_ingest = Arc::clone(&ingest);
    tauri::Builder::default()
        .manage(AppState {
            db,
            api,
            analytics,
            ingest,
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::ThemeChanged(theme) = event {
                let _ = window.set_icon(theme_window_icon(*theme));
            }
        })
        .setup(move |app| {
            if let Some(win) = app.get_webview_window("main") {
                let theme = win.theme().unwrap_or(tauri::Theme::Dark);
                let _ = win.set_icon(theme_window_icon(theme));
            }
            // Periodic background Steam HTTP cache salt ingest loop
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                let mut first = true;
                loop {
                    if bg_ingest.is_enabled() {
                        let _ = bg_ingest.scan_once(first).await;
                        first = false;
                    }
                    tokio::time::sleep(Duration::from_secs(45)).await;
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_bootstrap,
            update_settings,
            reset_session,
            clear_session_reset,
            search_players,
            get_session,
            get_live_scout,
            scout_lobby_text,
            scout_live_match_id,
            evaluate_live_checkin,
            parse_scoreboard_image,
            get_featured_live,
            get_improvement,
            get_similar_peers,
            compare_players,
            get_match_detail,
            sync_match,
            get_meta_tier_list,
            get_hero_meta,
            get_social_report,
            get_leaderboard,
            save_match_note,
            add_bookmark,
            remove_bookmark,
            trigger_ingest_scan,
            clear_cache,
            toggle_overlay,
            focus_main_window,
            close_overlay,
            set_app_theme,
            quit_app,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Remlet");
}
