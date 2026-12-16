use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::get_db_path;

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS bookmarks (
    account_id INTEGER PRIMARY KEY,
    label TEXT NOT NULL,
    tag TEXT NOT NULL DEFAULT 'friend',
    avatar_url TEXT,
    added_at REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS http_cache (
    cache_key TEXT PRIMARY KEY,
    payload TEXT NOT NULL,
    expires_at REAL
);

CREATE TABLE IF NOT EXISTS ingested_salts (
    match_id INTEGER PRIMARY KEY,
    cluster_id INTEGER,
    metadata_salt INTEGER,
    replay_salt INTEGER,
    ingested_at REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS match_notes (
    match_id INTEGER PRIMARY KEY,
    note TEXT NOT NULL,
    tags TEXT NOT NULL DEFAULT '[]',
    updated_at REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS local_matches (
    account_id INTEGER NOT NULL,
    match_id INTEGER NOT NULL,
    payload TEXT NOT NULL,
    saved_at REAL NOT NULL,
    PRIMARY KEY (account_id, match_id)
);
"#;

pub fn now_unix_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bookmark {
    pub account_id: u32,
    pub label: String,
    pub tag: String,
    pub avatar_url: Option<String>,
    pub added_at: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchNote {
    pub match_id: u64,
    pub note: String,
    pub tags: Vec<String>,
    pub updated_at: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IngestedSaltRow {
    pub match_id: u64,
    pub cluster_id: Option<u32>,
    pub metadata_salt: Option<u32>,
    pub replay_salt: Option<u32>,
    pub ingested_at: f64,
}

pub struct TrackerDB {
    pub path: PathBuf,
    conn: Mutex<Connection>,
}

impl TrackerDB {
    pub fn open(path: Option<&Path>) -> rusqlite::Result<Self> {
        let db_path = path.map(Path::to_path_buf).unwrap_or_else(get_db_path);
        if let Some(parent) = db_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(&db_path)?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
        conn.execute_batch(SCHEMA_SQL)?;
        // Prune expired cache rows on startup so tracker.db never grows unboundedly
        let _ = conn.execute(
            "DELETE FROM http_cache WHERE expires_at IS NOT NULL AND expires_at < ?1",
            params![now_unix_f64()],
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&db_path, std::fs::Permissions::from_mode(0o600));
            for suffix in ["db-wal", "db-shm"] {
                let sidecar = db_path.with_extension(suffix);
                if sidecar.exists() {
                    let _ = std::fs::set_permissions(&sidecar, std::fs::Permissions::from_mode(0o600));
                }
            }
        }
        Ok(Self {
            path: db_path,
            conn: Mutex::new(conn),
        })
    }

    // -- Settings ---------------------------------------------------------

    pub fn get_setting(&self, key: &str) -> Option<Value> {
        let conn = self.conn.lock().ok()?;
        let raw: Option<String> = conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .optional()
            .ok()?;
        raw.and_then(|s| serde_json::from_str(&s).ok())
    }

    pub fn set_setting(&self, key: &str, value: &Value) {
        if let Ok(conn) = self.conn.lock() {
            let encoded = serde_json::to_string(value).unwrap_or_else(|_| "null".to_string());
            let _ = conn.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                params![key, encoded, now_unix_f64()],
            );
        }
    }

    pub fn get_all_settings(&self) -> HashMap<String, Value> {
        let mut out = HashMap::new();
        let Ok(conn) = self.conn.lock() else {
            return out;
        };
        let Ok(mut stmt) = conn.prepare("SELECT key, value FROM settings") else {
            return out;
        };
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        }) {
            for item in rows.flatten() {
                if let Ok(val) = serde_json::from_str(&item.1) {
                    out.insert(item.0, val);
                }
            }
        }
        out
    }

    // -- Bookmarks --------------------------------------------------------

    pub fn list_bookmarks(&self) -> Vec<Bookmark> {
        let mut out = Vec::new();
        let Ok(conn) = self.conn.lock() else {
            return out;
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT account_id, label, tag, avatar_url, added_at FROM bookmarks ORDER BY added_at DESC",
        ) else {
            return out;
        };
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok(Bookmark {
                account_id: r.get::<_, i64>(0)? as u32,
                label: r.get(1)?,
                tag: r.get(2)?,
                avatar_url: r.get(3)?,
                added_at: r.get(4)?,
            })
        }) {
            for b in rows.flatten() {
                out.push(b);
            }
        }
        out
    }

    pub fn upsert_bookmark(
        &self,
        account_id: u32,
        label: &str,
        tag: &str,
        avatar_url: Option<&str>,
    ) -> Bookmark {
        let now = now_unix_f64();
        let clean_label: String = label.trim().chars().take(120).collect();
        let clean_tag: String = tag.trim().chars().take(32).collect();
        let clean_avatar: Option<String> = avatar_url
            .map(|u| u.trim().chars().take(512).collect::<String>())
            .filter(|u| !u.is_empty());
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "INSERT INTO bookmarks (account_id, label, tag, avatar_url, added_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(account_id) DO UPDATE SET
                   label = excluded.label,
                   tag = excluded.tag,
                   avatar_url = COALESCE(excluded.avatar_url, bookmarks.avatar_url)",
                params![account_id as i64, clean_label, clean_tag, clean_avatar.as_deref(), now],
            );
        }
        Bookmark {
            account_id,
            label: clean_label,
            tag: clean_tag,
            avatar_url: clean_avatar,
            added_at: now,
        }
    }

    pub fn delete_bookmark(&self, account_id: u32) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "DELETE FROM bookmarks WHERE account_id = ?1",
                params![account_id as i64],
            );
        }
    }

    // -- HTTP Cache -------------------------------------------------------

    pub fn cache_get(&self, cache_key: &str) -> Option<Value> {
        let now = now_unix_f64();
        let conn = self.conn.lock().ok()?;
        let row: Option<(String, Option<f64>)> = conn
            .query_row(
                "SELECT payload, expires_at FROM http_cache WHERE cache_key = ?1",
                [cache_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()?;
        let (payload, expires_at) = row?;
        if let Some(exp) = expires_at {
            if exp < now {
                let _ = conn.execute("DELETE FROM http_cache WHERE cache_key = ?1", [cache_key]);
                return None;
            }
        }
        serde_json::from_str(&payload).ok()
    }

    pub fn cache_set(&self, cache_key: &str, data: &Value, ttl_seconds: Option<f64>) {
        let expires_at = ttl_seconds.map(|t| now_unix_f64() + t);
        let Ok(payload) = serde_json::to_string(data) else {
            return;
        };
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "INSERT INTO http_cache (cache_key, payload, expires_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(cache_key) DO UPDATE SET payload = excluded.payload, expires_at = excluded.expires_at",
                params![cache_key, payload, expires_at],
            );
        }
    }

    pub fn cache_clear(&self) -> usize {
        let Ok(conn) = self.conn.lock() else {
            return 0;
        };
        conn.execute("DELETE FROM http_cache", []).unwrap_or(0)
    }

    // -- Ingested Salts ---------------------------------------------------

    pub fn get_ingested_match_ids(&self) -> HashSet<u64> {
        let mut out = HashSet::new();
        let Ok(conn) = self.conn.lock() else {
            return out;
        };
        let Ok(mut stmt) = conn.prepare("SELECT match_id FROM ingested_salts") else {
            return out;
        };
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, i64>(0)) {
            for id in rows.flatten() {
                if id >= 0 {
                    out.insert(id as u64);
                }
            }
        }
        out
    }

    pub fn mark_salts_ingested(&self, salts: &[IngestedSaltRow]) {
        if salts.is_empty() {
            return;
        }
        let now = now_unix_f64();
        if let Ok(conn) = self.conn.lock() {
            for s in salts {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO ingested_salts (match_id, cluster_id, metadata_salt, replay_salt, ingested_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        s.match_id as i64,
                        s.cluster_id.map(|v| v as i64),
                        s.metadata_salt.map(|v| v as i64),
                        s.replay_salt.map(|v| v as i64),
                        now
                    ],
                );
            }
        }
    }

    pub fn count_ingested_salts(&self) -> u64 {
        let Ok(conn) = self.conn.lock() else {
            return 0;
        };
        conn.query_row("SELECT COUNT(*) FROM ingested_salts", [], |r| r.get::<_, i64>(0))
            .map(|c| c.max(0) as u64)
            .unwrap_or(0)
    }

    pub fn recent_ingested_salts(&self, limit: usize) -> Vec<IngestedSaltRow> {
        let mut out = Vec::new();
        let Ok(conn) = self.conn.lock() else {
            return out;
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT match_id, cluster_id, metadata_salt, replay_salt, ingested_at
             FROM ingested_salts ORDER BY ingested_at DESC LIMIT ?1",
        ) else {
            return out;
        };
        if let Ok(rows) = stmt.query_map(params![limit as i64], |r| {
            Ok(IngestedSaltRow {
                match_id: r.get::<_, i64>(0)? as u64,
                cluster_id: r.get::<_, Option<i64>>(1)?.map(|v| v as u32),
                metadata_salt: r.get::<_, Option<i64>>(2)?.map(|v| v as u32),
                replay_salt: r.get::<_, Option<i64>>(3)?.map(|v| v as u32),
                ingested_at: r.get(4)?,
            })
        }) {
            for row in rows.flatten() {
                out.push(row);
            }
        }
        out
    }

    // -- Match Notes ------------------------------------------------------

    pub fn get_match_note(&self, match_id: u64) -> Option<MatchNote> {
        let conn = self.conn.lock().ok()?;
        conn.query_row(
            "SELECT match_id, note, tags, updated_at FROM match_notes WHERE match_id = ?1",
            params![match_id as i64],
            |r| {
                let tags_raw: String = r.get(2)?;
                let tags: Vec<String> = serde_json::from_str(&tags_raw).unwrap_or_default();
                Ok(MatchNote {
                    match_id: r.get::<_, i64>(0)? as u64,
                    note: r.get(1)?,
                    tags,
                    updated_at: r.get(3)?,
                })
            },
        )
        .optional()
        .ok()?
    }

    pub fn list_match_notes(&self) -> HashMap<u64, MatchNote> {
        let mut out = HashMap::new();
        let Ok(conn) = self.conn.lock() else {
            return out;
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT match_id, note, tags, updated_at FROM match_notes ORDER BY updated_at DESC LIMIT 200",
        ) else {
            return out;
        };
        if let Ok(rows) = stmt.query_map([], |r| {
            let tags_raw: String = r.get(2)?;
            let tags: Vec<String> = serde_json::from_str(&tags_raw).unwrap_or_default();
            Ok(MatchNote {
                match_id: r.get::<_, i64>(0)? as u64,
                note: r.get(1)?,
                tags,
                updated_at: r.get(3)?,
            })
        }) {
            for n in rows.flatten() {
                out.insert(n.match_id, n);
            }
        }
        out
    }

    pub fn save_match_note(&self, match_id: u64, note: &str, tags: Vec<String>) -> MatchNote {
        let now = now_unix_f64();
        let clean_tags: Vec<String> = tags
            .into_iter()
            .map(|t| t.trim().chars().take(48).collect::<String>())
            .filter(|t| !t.is_empty())
            .take(8)
            .collect();
        let trimmed: String = note.trim().chars().take(4000).collect();
        if let Ok(conn) = self.conn.lock() {
            let tags_json = serde_json::to_string(&clean_tags).unwrap_or_else(|_| "[]".to_string());
            let _ = conn.execute(
                "INSERT INTO match_notes (match_id, note, tags, updated_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(match_id) DO UPDATE SET note = excluded.note, tags = excluded.tags, updated_at = excluded.updated_at",
                params![match_id as i64, trimmed, tags_json, now],
            );
        }
        MatchNote {
            match_id,
            note: trimmed,
            tags: clean_tags,
            updated_at: now,
        }
    }

    // -- Locally Synced Matches (merged with API match-history) -----------

    pub fn upsert_local_match(&self, account_id: u32, match_id: u64, entry: &Value) {
        let Ok(payload) = serde_json::to_string(entry) else {
            return;
        };
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "INSERT INTO local_matches (account_id, match_id, payload, saved_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(account_id, match_id) DO UPDATE SET
                   payload = excluded.payload,
                   saved_at = excluded.saved_at",
                params![account_id as i64, match_id as i64, payload, now_unix_f64()],
            );
        }
    }

    pub fn list_local_matches(&self, account_id: u32) -> Vec<Value> {
        let mut out = Vec::new();
        let Ok(conn) = self.conn.lock() else {
            return out;
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT payload FROM local_matches WHERE account_id = ?1 ORDER BY match_id DESC LIMIT 100",
        ) else {
            return out;
        };
        if let Ok(rows) = stmt.query_map(params![account_id as i64], |r| r.get::<_, String>(0)) {
            for raw in rows.flatten() {
                if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                    out.push(val);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn sqlite_roundtrip() {
        let tmp = std::env::temp_dir().join(format!(
            "deadlock_core_test_{}.db",
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
        ));
        let db = TrackerDB::open(Some(&tmp)).unwrap();
        db.set_setting("account_id", &serde_json::json!(1001));
        assert_eq!(db.get_setting("account_id"), Some(serde_json::json!(1001)));

        db.upsert_bookmark(2002, "Rival", "rival", None);
        assert_eq!(db.list_bookmarks().len(), 1);
        db.delete_bookmark(2002);
        assert!(db.list_bookmarks().is_empty());

        db.cache_set("k1", &serde_json::json!({"ok": true}), Some(60.0));
        assert_eq!(db.cache_get("k1"), Some(serde_json::json!({"ok": true})));
        db.cache_set("k2", &serde_json::json!({"old": true}), Some(-1.0));
        assert_eq!(db.cache_get("k2"), None);

        db.save_match_note(555, "Watch mid-boss", vec!["macro".into()]);
        assert_eq!(db.get_match_note(555).unwrap().note, "Watch mid-boss");

        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::remove_file(tmp.with_extension("db-wal"));
        let _ = std::fs::remove_file(tmp.with_extension("db-shm"));
        let _ = Duration::from_secs(0);
    }
}
