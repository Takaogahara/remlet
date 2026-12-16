use regex::bytes::Regex as BytesRegex;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use crate::api_client::DeadlockApiClient;
use crate::config::normalize_account_id;
use crate::db::{now_unix_f64, IngestedSaltRow, TrackerDB};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalSteamUser {
    pub account_id: u32,
    pub steam_id64: String,
    pub personaname: String,
    pub most_recent: bool,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IngestStatus {
    pub enabled: bool,
    pub steam_dir: Option<String>,
    pub httpcache_found: bool,
    pub last_scan_at: Option<f64>,
    pub last_error: Option<String>,
    pub total_ingested: u64,
    pub last_batch_count: usize,
    pub recent: Vec<IngestedSaltRow>,
}

pub fn candidate_steam_dirs() -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;
        if let Ok(hkcu) = RegKey::predef(HKEY_CURRENT_USER).open_subkey("Software\\Valve\\Steam") {
            if let Ok(path) = hkcu.get_value::<String, _>("SteamPath") {
                if !path.is_empty() {
                    candidates.push(PathBuf::from(path));
                }
            }
        }
        for var in ["PROGRAMFILES(X86)", "PROGRAMFILES"] {
            if let Ok(base) = std::env::var(var) {
                candidates.push(PathBuf::from(base).join("Steam"));
            }
        }
        candidates.push(PathBuf::from("C:/Program Files (x86)/Steam"));
        candidates.push(PathBuf::from("C:/Program Files/Steam"));
        candidates.push(PathBuf::from("D:/Steam"));
    }

    #[cfg(not(windows))]
    {
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join(".local/share/Steam"));
            candidates.push(home.join(".steam/steam"));
            candidates.push(home.join(".steam/debian-installation"));
            candidates.push(home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"));
            candidates.push(home.join("snap/steam/common/.local/share/Steam"));
        }
    }

    candidates
}

pub fn detect_steam_dir(custom_path: Option<&str>) -> Option<PathBuf> {
    if let Some(custom) = custom_path {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    for c in candidate_steam_dirs() {
        if c.join("appcache/httpcache").is_dir() || c.join("config/loginusers.vdf").is_file() {
            return Some(c);
        }
    }
    None
}

pub fn detect_local_steam_users(steam_dir: Option<&Path>) -> Vec<LocalSteamUser> {
    let owned;
    let root = match steam_dir {
        Some(p) => p,
        None => match detect_steam_dir(None) {
            Some(p) => {
                owned = p;
                &owned
            }
            None => return Vec::new(),
        },
    };
    let vdf_path = root.join("config").join("loginusers.vdf");
    let Ok(text) = fs::read_to_string(vdf_path) else {
        return Vec::new();
    };

    static USER_RE: OnceLock<Regex> = OnceLock::new();
    static KV_RE: OnceLock<Regex> = OnceLock::new();
    let user_re = USER_RE.get_or_init(|| Regex::new(r#"(?s)"(7656119\d{10})"\s*\{([^{}]*)\}"#).unwrap());
    let kv_re = KV_RE.get_or_init(|| Regex::new(r#""([^"]+)"\s+"([^"]*)""#).unwrap());

    let mut users = Vec::new();
    for cap in user_re.captures_iter(&text) {
        let steam64 = cap.get(1).map(|m| m.as_str()).unwrap_or_default();
        let body = cap.get(2).map(|m| m.as_str()).unwrap_or_default();
        let Some(account_id) = normalize_account_id(steam64) else {
            continue;
        };
        let mut kv: HashMap<String, String> = HashMap::new();
        for kv_cap in kv_re.captures_iter(body) {
            if let (Some(k), Some(v)) = (kv_cap.get(1), kv_cap.get(2)) {
                kv.insert(k.as_str().to_lowercase(), v.as_str().to_string());
            }
        }
        let personaname = kv
            .get("personaname")
            .or_else(|| kv.get("accountname"))
            .cloned()
            .unwrap_or_else(|| steam64.to_string());
        let most_recent = kv.get("mostrecent").map(|v| v == "1").unwrap_or(false);
        let timestamp = kv
            .get("timestamp")
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);
        users.push(LocalSteamUser {
            account_id,
            steam_id64: steam64.to_string(),
            personaname,
            most_recent,
            timestamp,
        });
    }
    users.sort_by(|a, b| {
        b.most_recent
            .cmp(&a.most_recent)
            .then_with(|| b.timestamp.cmp(&a.timestamp))
    });
    users
}

pub fn extract_salts_from_bytes(blob: &[u8]) -> HashMap<u64, IngestedSaltRow> {
    static SALT_RE: OnceLock<BytesRegex> = OnceLock::new();
    let re = SALT_RE.get_or_init(|| {
        BytesRegex::new(r"(?i)replay(\d+)\.valve\.net/1422450/(\d+)_(\d+)\.(meta|dem)\.bz2")
            .unwrap()
    });

    let mut found: HashMap<u64, IngestedSaltRow> = HashMap::new();
    for cap in re.captures_iter(blob) {
        let cluster_id = std::str::from_utf8(&cap[1]).ok().and_then(|s| s.parse::<u32>().ok());
        let Some(match_id) = std::str::from_utf8(&cap[2]).ok().and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        let salt = std::str::from_utf8(&cap[3]).ok().and_then(|s| s.parse::<u32>().ok());
        let kind = std::str::from_utf8(&cap[4]).unwrap_or("").to_lowercase();

        let entry = found.entry(match_id).or_insert(IngestedSaltRow {
            match_id,
            cluster_id,
            metadata_salt: None,
            replay_salt: None,
            ingested_at: 0.0,
        });
        if cluster_id.is_some() {
            entry.cluster_id = cluster_id;
        }
        if kind == "meta" {
            entry.metadata_salt = salt;
        } else if kind == "dem" {
            entry.replay_salt = salt;
        }
    }
    found
}

const MAX_WALK_DEPTH: usize = 8;
const MAX_FILES_PER_SCAN: usize = 4000;

fn walk_dir_salts(
    dir: &Path,
    since_mtime: Option<f64>,
    depth: usize,
    files_scanned: &mut usize,
    merged: &mut HashMap<u64, IngestedSaltRow>,
) {
    if depth > MAX_WALK_DEPTH || *files_scanned >= MAX_FILES_PER_SCAN {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *files_scanned >= MAX_FILES_PER_SCAN {
            break;
        }
        // Use file_type() so symlinks are never followed (prevents loops and escaping httpcache)
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            walk_dir_salts(&path, since_mtime, depth + 1, files_scanned, merged);
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        *files_scanned += 1;
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.len() == 0 || meta.len() > 32 * 1024 * 1024 {
            continue;
        }
        if let Some(cutoff) = since_mtime {
            if let Ok(modified) = meta.modified() {
                let mtime = modified
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs_f64())
                    .unwrap_or(0.0);
                if mtime < cutoff {
                    continue;
                }
            }
        }
        let Ok(blob) = fs::read(&path) else {
            continue;
        };
        for (mid, row) in extract_salts_from_bytes(&blob) {
            let cur = merged.entry(mid).or_insert_with(|| row.clone());
            if row.cluster_id.is_some() {
                cur.cluster_id = row.cluster_id;
            }
            if row.metadata_salt.is_some() {
                cur.metadata_salt = row.metadata_salt;
            }
            if row.replay_salt.is_some() {
                cur.replay_salt = row.replay_salt;
            }
        }
    }
}

pub fn scan_httpcache_dir(httpcache_dir: &Path, since_mtime: Option<f64>) -> Vec<IngestedSaltRow> {
    if !httpcache_dir.is_dir() {
        return Vec::new();
    }
    let mut merged = HashMap::new();
    let mut files_scanned = 0usize;
    walk_dir_salts(httpcache_dir, since_mtime, 0, &mut files_scanned, &mut merged);
    merged.into_values().collect()
}

#[derive(Default)]
struct WatcherState {
    last_scan_at: Option<f64>,
    last_error: Option<String>,
    last_batch_count: usize,
}

pub struct SteamIngestService {
    db: Arc<TrackerDB>,
    api: Arc<DeadlockApiClient>,
    state: Mutex<WatcherState>,
}

impl SteamIngestService {
    pub fn new(db: Arc<TrackerDB>, api: Arc<DeadlockApiClient>) -> Self {
        Self {
            db,
            api,
            state: Mutex::new(WatcherState::default()),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.db
            .get_setting("auto_ingest_enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true)
    }

    pub fn resolved_steam_dir(&self) -> Option<PathBuf> {
        let custom = self
            .db
            .get_setting("steam_path")
            .and_then(|v| v.as_str().map(str::to_string));
        detect_steam_dir(custom.as_deref())
    }

    pub fn status(&self) -> IngestStatus {
        let sdir = self.resolved_steam_dir();
        let httpcache_found = sdir
            .as_ref()
            .map(|p| p.join("appcache/httpcache").is_dir())
            .unwrap_or(false);
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        IngestStatus {
            enabled: self.is_enabled(),
            steam_dir: sdir.map(|p| p.display().to_string()),
            httpcache_found,
            last_scan_at: st.last_scan_at,
            last_error: st.last_error.clone(),
            total_ingested: self.db.count_ingested_salts(),
            last_batch_count: st.last_batch_count,
            recent: self.db.recent_ingested_salts(8),
        }
    }

    pub async fn scan_once(&self, full_scan: bool) -> Value {
        let Some(sdir) = self.resolved_steam_dir() else {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.last_scan_at = Some(now_unix_f64());
            st.last_batch_count = 0;
            st.last_error = None;
            return json!({ "scanned": false, "reason": "Steam directory not found", "ingested": 0 });
        };

        let httpcache = sdir.join("appcache/httpcache");
        if !httpcache.is_dir() {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.last_scan_at = Some(now_unix_f64());
            st.last_batch_count = 0;
            st.last_error = None;
            return json!({ "scanned": false, "reason": "Steam httpcache not found", "ingested": 0 });
        }

        let prev_scan = self.state.lock().unwrap_or_else(|e| e.into_inner()).last_scan_at;
        let since_mtime = if full_scan || prev_scan.is_none() {
            None
        } else {
            prev_scan.map(|t| t - 300.0)
        };

        let hc_clone = httpcache.clone();
        let discovered = tokio::task::spawn_blocking(move || scan_httpcache_dir(&hc_clone, since_mtime))
            .await
            .unwrap_or_default();

        let already = self.db.get_ingested_match_ids();
        let mut new_salts: Vec<IngestedSaltRow> = discovered
            .iter()
            .filter(|s| {
                !already.contains(&s.match_id)
                    && s.cluster_id.is_some()
                    && (s.metadata_salt.is_some() || s.replay_salt.is_some())
            })
            .cloned()
            .collect();
        // Always submit newest matches first so recent sessions sync immediately
        new_salts.sort_by_key(|s| std::cmp::Reverse(s.match_id));

        let to_payload = |slice: &[IngestedSaltRow]| -> Value {
            Value::Array(
                slice
                    .iter()
                    .map(|s| {
                        json!({
                            "match_id": s.match_id,
                            "cluster_id": s.cluster_id,
                            "metadata_salt": s.metadata_salt,
                            "replay_salt": s.replay_salt,
                        })
                    })
                    .collect(),
            )
        };

        let mut ingested_total = 0usize;
        let mut last_err: Option<String> = None;

        for chunk in new_salts.chunks(10) {
            match self.api.ingest_salts(to_payload(chunk)).await {
                Ok(_) => {
                    self.db.mark_salts_ingested(chunk);
                    ingested_total += chunk.len();
                }
                Err(crate::api_client::ApiError::Http { status: 400, .. }) => {
                    // One stale/invalid salt can reject the batch — retry individually so valid recent matches still upload
                    for item in chunk {
                        match self.api.ingest_salts(to_payload(std::slice::from_ref(item))).await {
                            Ok(_) => {
                                self.db.mark_salts_ingested(std::slice::from_ref(item));
                                ingested_total += 1;
                            }
                            Err(crate::api_client::ApiError::Http { status: 400, .. }) => {
                                // Expired/invalid salt — mark seen so it doesn't block future scans
                                self.db.mark_salts_ingested(std::slice::from_ref(item));
                            }
                            Err(e) => {
                                last_err = Some(e.to_string());
                                break;
                            }
                        }
                    }
                }
                Err(e) => {
                    last_err = Some(e.to_string());
                    break;
                }
            }
        }

        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.last_scan_at = Some(now_unix_f64());
            st.last_batch_count = ingested_total;
            st.last_error = last_err.clone();
        }

        json!({
            "scanned": true,
            "discovered": discovered.len(),
            "ingested": ingested_total,
            "error": last_err,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_salts_from_binary_cache() {
        let blob = b"\x00http://replay184.valve.net/1422450/98765432_111222333.meta.bz2\x00\
                     junkhttp://replay184.valve.net/1422450/98765432_444555666.dem.bz2";
        let found = extract_salts_from_bytes(blob);
        let row = found.get(&98765432).expect("match_id should be extracted");
        assert_eq!(row.cluster_id, Some(184));
        assert_eq!(row.metadata_salt, Some(111222333));
        assert_eq!(row.replay_salt, Some(444555666));
    }
}
