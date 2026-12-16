use reqwest::{Client, Method};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::RwLock;

use crate::config::DEADLOCK_API_BASE_URL;
use crate::db::TrackerDB;
use crate::sourcetv::extract_players_from_start_fragment;

#[derive(Debug, Error)]
pub enum ApiError {
    #[error("Deadlock API HTTP {status}: {message}")]
    Http {
        status: u16,
        message: String,
        retry_after: Option<f64>,
    },
    #[error("Network error: {0}")]
    Network(String),
}

pub struct DeadlockApiClient {
    db: Arc<TrackerDB>,
    base_url: String,
    client: Client,
    heroes_cache: RwLock<Option<HashMap<u32, Value>>>,
    ranks_cache: RwLock<Option<HashMap<u32, Value>>>,
    items_cache: RwLock<Option<HashMap<u32, Value>>>,
}

impl DeadlockApiClient {
    pub fn new(db: Arc<TrackerDB>, base_url: Option<String>) -> Self {
        // Only follow same-host redirects (prevents X-API-Key leakage and cross-host SSRF)
        let redirect_policy = reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("too many redirects");
            }
            let same_host = attempt
                .previous()
                .last()
                .and_then(|prev| prev.host_str())
                .zip(attempt.url().host_str())
                .map(|(a, b)| a.eq_ignore_ascii_case(b))
                .unwrap_or(false);
            if same_host {
                attempt.follow()
            } else {
                attempt.stop()
            }
        });
        let client = Client::builder()
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(8))
            .redirect(redirect_policy)
            .user_agent("Remlet/0.1.0")
            .build()
            .expect("failed to construct reqwest client");
        Self {
            db,
            base_url: base_url
                .unwrap_or_else(|| DEADLOCK_API_BASE_URL.to_string())
                .trim_end_matches('/')
                .to_string(),
            client,
            heroes_cache: RwLock::new(None),
            ranks_cache: RwLock::new(None),
            items_cache: RwLock::new(None),
        }
    }

    async fn read_error_snippet(mut resp: reqwest::Response, max_chars: usize) -> String {
        const MAX_ERR_BYTES: usize = 8 * 1024;
        let mut buf = Vec::new();
        while let Ok(Some(chunk)) = resp.chunk().await {
            let remaining = MAX_ERR_BYTES.saturating_sub(buf.len());
            if remaining == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
            if buf.len() >= MAX_ERR_BYTES {
                break;
            }
        }
        String::from_utf8_lossy(&buf).chars().take(max_chars).collect()
    }

    fn cache_key(prefix: &str, path: &str, params: &BTreeMap<String, String>) -> String {
        let payload = json!({ "p": path, "q": params }).to_string();
        let mut hasher = Sha256::new();
        hasher.update(payload.as_bytes());
        let digest = format!("{:x}", hasher.finalize());
        format!("{prefix}:{}", &digest[..24])
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        params: BTreeMap<String, String>,
        json_body: Option<Value>,
        cache_prefix: Option<&str>,
        ttl_seconds: Option<f64>,
        bypass_cache: bool,
    ) -> Result<Value, ApiError> {
        let ckey = if method == Method::GET {
            cache_prefix.map(|p| Self::cache_key(p, path, &params))
        } else {
            None
        };

        if let Some(ref k) = ckey {
            if !bypass_cache {
                if let Some(cached) = self.db.cache_get(k) {
                    return Ok(cached);
                }
            }
        }

        let url = format!("{}{}", self.base_url, path);
        let api_key = self
            .db
            .get_setting("api_key")
            .and_then(|v| v.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty());

        let mut attempt = 0u32;
        let max_retries = 2u32;
        loop {
            let mut req = self
                .client
                .request(method.clone(), &url)
                .header("Accept", "application/json");
            if !params.is_empty() {
                req = req.query(&params);
            }
            if let Some(ref key) = api_key {
                req = req.header("X-API-Key", key);
            }
            if let Some(ref body) = json_body {
                req = req.json(body);
            }

            let resp = match req.send().await {
                Ok(r) => r,
                Err(e) => {
                    if attempt < max_retries {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(750 * attempt as u64)).await;
                        continue;
                    }
                    return Err(ApiError::Network(e.to_string()));
                }
            };

            let status = resp.status().as_u16();
            if status == 429 || status == 503 {
                let retry_after = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<f64>().ok())
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .unwrap_or(2.0);
                if attempt < max_retries && retry_after <= 6.0 {
                    attempt += 1;
                    tokio::time::sleep(Duration::from_secs_f64(retry_after)).await;
                    continue;
                }
                let text = Self::read_error_snippet(resp, 240).await;
                return Err(ApiError::Http {
                    status,
                    message: if text.is_empty() {
                        "API temporarily busy".to_string()
                    } else {
                        text
                    },
                    retry_after: Some(retry_after),
                });
            }

            if status >= 400 {
                let text = Self::read_error_snippet(resp, 300).await;
                return Err(ApiError::Http {
                    status,
                    message: text,
                    retry_after: None,
                });
            }

            const MAX_API_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
            if let Some(len) = resp.content_length() {
                if len > MAX_API_RESPONSE_BYTES as u64 {
                    return Err(ApiError::Network(
                        "API response exceeded maximum allowed size".to_string(),
                    ));
                }
            }
            let mut body_bytes = Vec::new();
            let mut resp = resp;
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| ApiError::Network(e.to_string()))?
            {
                if body_bytes.len().saturating_add(chunk.len()) > MAX_API_RESPONSE_BYTES {
                    return Err(ApiError::Network(
                        "API response exceeded maximum allowed size".to_string(),
                    ));
                }
                body_bytes.extend_from_slice(&chunk);
            }
            let data = if body_bytes.is_empty() {
                json!({})
            } else {
                serde_json::from_slice(&body_bytes).unwrap_or_else(|_| json!({}))
            };

            if let Some(ref k) = ckey {
                self.db.cache_set(k, &data, ttl_seconds);
            }
            return Ok(data);
        }
    }

    // -- Static Assets ----------------------------------------------------

    pub async fn get_heroes(&self) -> Result<HashMap<u32, Value>, ApiError> {
        if let Some(map) = self.heroes_cache.read().await.as_ref() {
            return Ok(map.clone());
        }
        let mut params = BTreeMap::new();
        params.insert("only_active".into(), "false".into());
        let raw = self
            .request(
                Method::GET,
                "/v1/assets/heroes",
                params,
                None,
                Some("assets_heroes_v2"),
                Some(86400.0),
                false,
            )
            .await?;

        let mut map = HashMap::new();
        if let Some(arr) = raw.as_array() {
            for h in arr {
                if let Some(id) = h.get("id").and_then(|v| v.as_u64()) {
                    let imgs = h.get("images").and_then(|v| v.as_object());
                    let pick = |keys: &[&str]| -> Option<String> {
                        for k in keys {
                            if let Some(s) = imgs.and_then(|m| m.get(*k)).and_then(|v| v.as_str()) {
                                if !s.is_empty() {
                                    return Some(s.to_string());
                                }
                            }
                        }
                        None
                    };
                    let icon = pick(&[
                        "icon_image_small_webp",
                        "icon_image_small",
                        "icon_hero_card_webp",
                        "icon_hero_card",
                    ]);
                    let player_selectable = h
                        .get("player_selectable")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let disabled = h
                        .get("disabled")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let active = player_selectable && !disabled;
                    map.insert(
                        id as u32,
                        json!({
                            "id": id as u32,
                            "name": h.get("name").and_then(|v| v.as_str()).unwrap_or("Unknown"),
                            "icon": icon,
                            "active": active,
                        }),
                    );
                }
            }
        }
        *self.heroes_cache.write().await = Some(map.clone());
        Ok(map)
    }

    pub async fn get_ranks(&self) -> Result<HashMap<u32, Value>, ApiError> {
        if let Some(map) = self.ranks_cache.read().await.as_ref() {
            return Ok(map.clone());
        }
        let raw = self
            .request(
                Method::GET,
                "/v1/assets/ranks",
                BTreeMap::new(),
                None,
                Some("assets_ranks"),
                Some(86400.0),
                false,
            )
            .await?;
        let mut map = HashMap::new();
        if let Some(arr) = raw.as_array() {
            for r in arr {
                if let Some(tier) = r.get("tier").and_then(|v| v.as_u64()) {
                    let fallback_col = crate::config::default_rank_color(tier as u32);
                    let safe_col = r
                        .get("color")
                        .and_then(|v| v.as_str())
                        .map(|c| crate::config::sanitize_hex_color(c, fallback_col))
                        .unwrap_or_else(|| fallback_col.to_string());
                    map.insert(
                        tier as u32,
                        json!({
                            "tier": tier as u32,
                            "name": r.get("name").and_then(|v| v.as_str()).unwrap_or("Tier"),
                            "color": safe_col,
                        }),
                    );
                }
            }
        }
        *self.ranks_cache.write().await = Some(map.clone());
        Ok(map)
    }

    pub async fn get_items(&self) -> Result<HashMap<u32, Value>, ApiError> {
        if let Some(map) = self.items_cache.read().await.as_ref() {
            return Ok(map.clone());
        }
        let raw = self
            .request(
                Method::GET,
                "/v1/assets/items",
                BTreeMap::new(),
                None,
                Some("assets_items_v2"),
                Some(86400.0),
                false,
            )
            .await?;
        let mut map = HashMap::new();
        if let Some(arr) = raw.as_array() {
            for it in arr {
                if let Some(id) = it.get("id").and_then(|v| v.as_u64()) {
                    let image = ["shop_image_small_webp", "shop_image_webp", "image_webp", "image"]
                        .iter()
                        .find_map(|k| it.get(*k).and_then(|v| v.as_str()))
                        .map(str::to_string);
                    map.insert(
                        id as u32,
                        json!({
                            "id": id as u32,
                            "class_name": it.get("class_name").and_then(|v| v.as_str()).unwrap_or(""),
                            "name": it.get("name").or_else(|| it.get("class_name")).and_then(|v| v.as_str()).unwrap_or("Item"),
                            "type": it.get("type").and_then(|v| v.as_str()).unwrap_or("upgrade"),
                            "item_slot_type": it.get("item_slot_type"),
                            "item_tier": it.get("item_tier"),
                            "image": image,
                        }),
                    );
                }
            }
        }
        *self.items_cache.write().await = Some(map.clone());
        Ok(map)
    }

    // -- Player & Match Endpoints -----------------------------------------

    pub async fn search_players(&self, query: &str, limit: u32) -> Result<Vec<Value>, ApiError> {
        let mut params = BTreeMap::new();
        params.insert("search_query".into(), query.to_string());
        params.insert("limit".into(), limit.to_string());
        let res = self
            .request(
                Method::GET,
                "/v1/players/steam-search",
                params,
                None,
                Some("steam_search"),
                Some(120.0),
                false,
            )
            .await?;
        Ok(res.as_array().cloned().unwrap_or_default())
    }

    pub async fn get_steam_profiles(&self, account_ids: &[u32]) -> Result<HashMap<u32, Value>, ApiError> {
        let mut ids: Vec<u32> = account_ids.iter().copied().filter(|&x| x > 0).collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut params = BTreeMap::new();
        params.insert(
            "account_ids".into(),
            ids.iter().map(u32::to_string).collect::<Vec<_>>().join(","),
        );
        let res = self
            .request(
                Method::GET,
                "/v1/players/steam",
                params,
                None,
                Some("steam_profiles"),
                Some(600.0),
                false,
            )
            .await?;
        let mut map = HashMap::new();
        if let Some(arr) = res.as_array() {
            for p in arr {
                if let Some(aid) = p.get("account_id").and_then(|v| v.as_u64()) {
                    map.insert(aid as u32, p.clone());
                }
            }
        }
        Ok(map)
    }

    pub async fn get_player_ranks(
        &self,
        account_ids: &[u32],
        bypass_cache: bool,
    ) -> Result<HashMap<u32, Value>, ApiError> {
        let mut ids: Vec<u32> = account_ids.iter().copied().filter(|&x| x > 0).collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut params = BTreeMap::new();
        params.insert(
            "account_ids".into(),
            ids.iter().map(u32::to_string).collect::<Vec<_>>().join(","),
        );
        let res = self
            .request(
                Method::GET,
                "/v1/players/rank",
                params,
                None,
                Some("player_ranks"),
                Some(180.0),
                bypass_cache,
            )
            .await?;
        let mut map = HashMap::new();
        if let Some(arr) = res.as_array() {
            for r in arr {
                if let Some(aid) = r.get("account_id").and_then(|v| v.as_u64()) {
                    map.insert(aid as u32, r.clone());
                }
            }
        }
        Ok(map)
    }

    pub async fn get_match_history(
        &self,
        account_id: u32,
        force_refetch: bool,
    ) -> Result<Vec<Value>, ApiError> {
        let mut params = BTreeMap::new();
        if force_refetch {
            params.insert("force_refetch".into(), "true".into());
        }
        let res = self
            .request(
                Method::GET,
                &format!("/v1/players/{account_id}/match-history"),
                params,
                None,
                Some(&format!("history_{account_id}")),
                Some(60.0),
                force_refetch,
            )
            .await?;
        Ok(res.as_array().cloned().unwrap_or_default())
    }

    pub async fn get_player_hero_stats(
        &self,
        account_ids: &[u32],
        hero_ids: Option<&[u32]>,
        min_unix_timestamp: Option<i64>,
    ) -> Result<Vec<Value>, ApiError> {
        let mut ids: Vec<u32> = account_ids.iter().copied().filter(|&x| x > 0).collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut params = BTreeMap::new();
        params.insert(
            "account_ids".into(),
            ids.iter().map(u32::to_string).collect::<Vec<_>>().join(","),
        );
        if let Some(hids) = hero_ids {
            if !hids.is_empty() {
                let mut sorted = hids.to_vec();
                sorted.sort_unstable();
                sorted.dedup();
                params.insert(
                    "hero_ids".into(),
                    sorted.iter().map(u32::to_string).collect::<Vec<_>>().join(","),
                );
            }
        }
        if let Some(ts) = min_unix_timestamp {
            params.insert("min_unix_timestamp".into(), ts.to_string());
        }
        let res = self
            .request(
                Method::GET,
                "/v1/players/hero-stats",
                params,
                None,
                Some("player_hero_stats"),
                Some(180.0),
                false,
            )
            .await?;
        Ok(res.as_array().cloned().unwrap_or_default())
    }

    pub async fn get_active_matches(
        &self,
        account_ids: Option<&[u32]>,
        bypass_cache: bool,
    ) -> Result<Vec<Value>, ApiError> {
        let mut params = BTreeMap::new();
        if let Some(ids) = account_ids {
            if !ids.is_empty() {
                let mut sorted = ids.to_vec();
                sorted.sort_unstable();
                sorted.dedup();
                params.insert(
                    "account_ids".into(),
                    sorted.iter().map(u32::to_string).collect::<Vec<_>>().join(","),
                );
            }
        }
        let res = self
            .request(
                Method::GET,
                "/v1/matches/active",
                params,
                None,
                Some("active_matches"),
                Some(12.0),
                bypass_cache,
            )
            .await?;
        Ok(res.as_array().cloned().unwrap_or_default())
    }

    pub async fn get_match_metadata(&self, match_id: u64) -> Result<Value, ApiError> {
        // Immutable finished match metadata -> cache indefinitely (ttl = None)
        self.request(
            Method::GET,
            &format!("/v1/matches/{match_id}/metadata"),
            BTreeMap::new(),
            None,
            Some(&format!("match_meta_{match_id}")),
            None,
            false,
        )
        .await
    }

    pub async fn get_match_salts(&self, match_id: u64) -> Result<Value, ApiError> {
        self.request(
            Method::GET,
            &format!("/v1/matches/{match_id}/salts"),
            BTreeMap::new(),
            None,
            Some(&format!("match_salts_{match_id}")),
            Some(300.0),
            false,
        )
        .await
    }

    pub async fn get_live_broadcast_url(&self, match_id: u64) -> Result<Option<String>, ApiError> {
        // 1. Check cached broadcast_url in SQLite first (1h TTL — saves spectate quota!)
        let ckey = format!("live_bcast_url:{match_id}");
        if let Some(cached) = self.db.cache_get(&ckey) {
            if let Some(url) = cached.as_str() {
                if !url.is_empty() {
                    return Ok(Some(url.to_string()));
                }
            }
        }

        // 2. Check global /v1/matches/live/urls first (0 spectate quota!)
        if let Ok(urls) = self
            .request(
                Method::GET,
                "/v1/matches/live/urls",
                BTreeMap::new(),
                None,
                Some("live_urls_all"),
                Some(20.0),
                false,
            )
            .await
        {
            if let Some(arr) = urls.as_array() {
                for item in arr {
                    if item.get("match_id").and_then(|v| v.as_u64()) == Some(match_id) {
                        if let Some(u) = item.get("broadcast_url").and_then(|v| v.as_str()) {
                            self.db.cache_set(&ckey, &json!(u), Some(3300.0));
                            return Ok(Some(u.to_string()));
                        }
                    }
                }
            }
        }

        // 3. Spectate match via /v1/matches/{match_id}/live/url (cached for 1h on both server & client)
        let res = self
            .request(
                Method::GET,
                &format!("/v1/matches/{match_id}/live/url"),
                BTreeMap::new(),
                None,
                Some(&format!("spectate_url_{match_id}")),
                Some(3300.0),
                false,
            )
            .await?;

        let url = res
            .get("broadcast_url")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        if let Some(ref u) = url {
            self.db.cache_set(&ckey, &json!(u), Some(3300.0));
        }
        Ok(url)
    }

    /// Query a live match's broadcast stream via `/v1/matches/demo/live/query` (SSE)
    /// and collect the latest player snapshot for every player in the match.
    pub async fn query_live_match_players(
        &self,
        match_id: u64,
        broadcast_url: Option<&str>,
    ) -> Result<Vec<Value>, ApiError> {
        let sql = r#"SELECT tick, "m_steamID" AS steam_id, "m_iszPlayerName" AS name, "m_iTeamNum" AS team, "m_PlayerDataGlobal__m_nHeroID" AS hero_id, "m_PlayerDataGlobal__m_iLevel" AS level, "m_PlayerDataGlobal__m_iHealth" AS hp, "m_PlayerDataGlobal__m_iHealthMax" AS max_hp, "m_PlayerDataGlobal__m_bAlive" AS alive, "m_PlayerDataGlobal__m_iGold" AS gold, "m_PlayerDataGlobal__m_iGoldNetWorth" AS net_worth, "m_PlayerDataGlobal__m_iCreepGold" AS creep_gold, "m_PlayerDataGlobal__m_iCreepGoldKill" AS creep_gold_kill, "m_PlayerDataGlobal__m_iCreepGoldAirOrb" AS creep_gold_air_orb, "m_PlayerDataGlobal__m_iCreepGoldGroundOrb" AS creep_gold_ground_orb, "m_PlayerDataGlobal__m_iCreepGoldDeny" AS creep_gold_deny, "m_PlayerDataGlobal__m_iCreepGoldNeutral" AS creep_gold_neutral, "m_PlayerDataGlobal__m_iPlayerKills" AS kills, "m_PlayerDataGlobal__m_iDeaths" AS deaths, "m_PlayerDataGlobal__m_iPlayerAssists" AS assists, "m_PlayerDataGlobal__m_iLastHits" AS last_hits, "m_PlayerDataGlobal__m_iDenies" AS denies, "m_PlayerDataGlobal__m_iHeroDamage" AS hero_damage, "m_PlayerDataGlobal__m_iObjectiveDamage" AS obj_damage, "m_PlayerDataGlobal__m_iHeroHealing" AS healing, "m_PlayerDataGlobal__m_iKillStreak" AS kill_streak, "m_PlayerDataGlobal__m_bHasRejuvenator" AS has_rejuv, "m_PlayerDataGlobal__m_vecUpgrades" AS upgrades FROM CCitadelPlayerController WHERE "m_steamID" > 0 AND "m_PlayerDataGlobal__m_nHeroID" > 0 LIMIT 360"#;

        let mut params: BTreeMap<String, String> = BTreeMap::new();
        params.insert("query".into(), sql.to_string());
        if let Some(burl) = broadcast_url {
            params.insert("broadcast_url".into(), burl.to_string());
        } else {
            params.insert("match_id".into(), match_id.to_string());
        }

        let url = format!("{}/v1/matches/demo/live/query", self.base_url);
        let api_key = self
            .db
            .get_setting("api_key")
            .and_then(|v| v.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty());

        let mut req_attempt = 0u32;
        let mut resp = loop {
            let mut req = self
                .client
                .get(&url)
                .query(&params)
                .header("Accept", "text/event-stream");
            if let Some(ref key) = api_key {
                req = req.header("X-API-Key", key);
            }

            let r = req
                .send()
                .await
                .map_err(|e| ApiError::Network(e.to_string()))?;

            let st = r.status().as_u16();
            if (st == 429 || st == 503) && req_attempt < 1 {
                req_attempt += 1;
                tokio::time::sleep(Duration::from_millis(1800)).await;
                continue;
            }
            break r;
        };

        let status = resp.status().as_u16();
        if status >= 400 {
            let text = Self::read_error_snippet(resp, 260).await;
            return Err(ApiError::Http {
                status,
                message: if text.is_empty() {
                    format!("Live broadcast query failed (HTTP {status})")
                } else {
                    text
                },
                retry_after: None,
            });
        }

        const MAX_SSE_BUFFER_BYTES: usize = 2 * 1024 * 1024;
        const MAX_SSE_TOTAL_BYTES: usize = 8 * 1024 * 1024;

        let mut latest_by_steam: HashMap<u64, Value> = HashMap::new();
        let mut buffer = String::new();
        let mut total_sse_bytes: usize = 0;
        let mut current_event = String::new();
        let mut last_status_msg: Option<String> = None;
        let mut not_ready_count: u32 = 0;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(18);

        while let Ok(chunk_res) = tokio::time::timeout_at(deadline, resp.chunk()).await {
            let Some(chunk) = chunk_res.map_err(|e| ApiError::Network(e.to_string()))? else {
                break;
            };
            total_sse_bytes = total_sse_bytes.saturating_add(chunk.len());
            if total_sse_bytes > MAX_SSE_TOTAL_BYTES {
                break;
            }
            buffer.push_str(&String::from_utf8_lossy(&chunk));
            if buffer.len() > MAX_SSE_BUFFER_BYTES {
                break;
            }

            while let Some(pos) = buffer.find('\n') {
                let line = buffer[..pos].trim_end_matches('\r').trim().to_string();
                buffer.drain(..=pos);

                if line.is_empty() {
                    current_event.clear();
                    continue;
                }
                if let Some(ev) = line.strip_prefix("event:") {
                    current_event = ev.trim().to_string();
                    continue;
                }
                if let Some(data_str) = line.strip_prefix("data:") {
                    let payload = data_str.trim();
                    if current_event == "status" {
                        let msg = serde_json::from_str::<Value>(payload)
                            .ok()
                            .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(str::to_string))
                            .unwrap_or_else(|| payload.to_string());
                        let lower = msg.to_lowercase();
                        last_status_msg = Some(msg);
                        if lower.contains("not started") || lower.contains("not ready") {
                            not_ready_count += 1;
                            if not_ready_count >= 2 && latest_by_steam.is_empty() {
                                return Err(ApiError::Http {
                                    status: 202,
                                    message: "Valve live broadcast relay has not started yet (matches have a ~2-minute spectator delay at the start).".to_string(),
                                    retry_after: Some(15.0),
                                });
                            }
                        }
                        continue;
                    }
                    if current_event == "error" {
                        let msg = serde_json::from_str::<Value>(payload)
                            .ok()
                            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
                            .unwrap_or_else(|| payload.to_string());
                        return Err(ApiError::Http {
                            status: 502,
                            message: msg,
                            retry_after: None,
                        });
                    }
                    if current_event == "end" {
                        return Ok(latest_by_steam.into_values().collect());
                    }
                    if let Ok(obj) = serde_json::from_str::<Value>(payload) {
                        if let Some(sid) = obj.get("steam_id").and_then(|v| v.as_u64()) {
                            if sid > 0 {
                                latest_by_steam.insert(sid, obj);
                            }
                        }
                    }
                }
            }
        }

        if latest_by_steam.is_empty() {
            if let Some(msg) = last_status_msg {
                return Err(ApiError::Http {
                    status: 202,
                    message: msg,
                    retry_after: Some(15.0),
                });
            }
        }

        Ok(latest_by_steam.into_values().collect())
    }

    /// Validate that a SourceTV `broadcast_url` points strictly to Valve's public CDN
    /// (prevents client-side SSRF to localhost, LAN, or cloud metadata endpoints).
    fn validate_broadcast_url(raw: &str) -> Result<reqwest::Url, ApiError> {
        let parsed = reqwest::Url::parse(raw.trim())
            .map_err(|_| ApiError::Network("Invalid broadcast_url".to_string()))?;
        let scheme = parsed.scheme();
        if scheme != "https" && scheme != "http" {
            return Err(ApiError::Network("Disallowed broadcast_url scheme".to_string()));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(ApiError::Network("Credentials not allowed in broadcast_url".to_string()));
        }
        if let Some(port) = parsed.port() {
            if port != 80 && port != 443 {
                return Err(ApiError::Network("Disallowed broadcast_url port".to_string()));
            }
        }
        let host = parsed
            .host_str()
            .ok_or_else(|| ApiError::Network("Missing broadcast_url host".to_string()))?
            .to_ascii_lowercase();
        const ALLOWED_SUFFIXES: [&str; 3] = ["steamcontent.com", "valve.net", "steampowered.com"];
        let allowed = ALLOWED_SUFFIXES
            .iter()
            .any(|d| host == *d || host.ends_with(&format!(".{d}")));
        if !allowed {
            return Err(ApiError::Network("Disallowed broadcast_url host".to_string()));
        }
        Ok(parsed)
    }

    /// Directly fetch `{broadcast_url}/sync` and `{broadcast_url}/0/start` from Valve's Steam CDN
    /// to extract all lobby players' SteamID3s and current match elapsed time with zero API rate limits.
    pub async fn fetch_sourcetv_direct_roster(
        &self,
        broadcast_url: &str,
    ) -> Result<(Vec<u32>, i64), ApiError> {
        const MAX_SOURCETV_DOWNLOAD_BYTES: usize = 8 * 1024 * 1024;

        let validated = Self::validate_broadcast_url(broadcast_url)?;
        let base = validated.as_str().trim_end_matches('/');
        let sync_url = format!("{base}/sync");
        let start_url = format!("{base}/0/start");

        let sync_fut = self.client.get(&sync_url).timeout(Duration::from_secs(8)).send();
        let start_fut = self.client.get(&start_url).timeout(Duration::from_secs(10)).send();
        let (sync_res, start_res) = tokio::join!(sync_fut, start_fut);

        let mut duration_s = 0i64;
        if let Ok(r) = sync_res {
            if Self::validate_broadcast_url(r.url().as_str()).is_ok() && r.status().is_success() {
                if let Ok(sync_json) = r.json::<Value>().await {
                    let tick = sync_json.get("tick").and_then(|v| v.as_i64()).unwrap_or(0);
                    let tps = sync_json.get("tps").and_then(|v| v.as_i64()).unwrap_or(64).max(1);
                    duration_s = tick / tps;
                }
            }
        }

        let mut start_resp = start_res.map_err(|e| ApiError::Network(e.to_string()))?;
        Self::validate_broadcast_url(start_resp.url().as_str())?;
        if !start_resp.status().is_success() {
            return Err(ApiError::Http {
                status: start_resp.status().as_u16(),
                message: "Valve SourceTV broadcast start fragment not available yet".to_string(),
                retry_after: None,
            });
        }
        if let Some(len) = start_resp.content_length() {
            if len > MAX_SOURCETV_DOWNLOAD_BYTES as u64 {
                return Err(ApiError::Network("SourceTV fragment exceeds maximum size".to_string()));
            }
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = start_resp
            .chunk()
            .await
            .map_err(|e| ApiError::Network(e.to_string()))?
        {
            if bytes.len().saturating_add(chunk.len()) > MAX_SOURCETV_DOWNLOAD_BYTES {
                return Err(ApiError::Network("SourceTV fragment exceeds maximum size".to_string()));
            }
            bytes.extend_from_slice(&chunk);
        }
        let player_ids = extract_players_from_start_fragment(&bytes);
        Ok((player_ids, duration_s))
    }

    pub async fn ingest_salts(&self, salts: Value) -> Result<Value, ApiError> {
        self.request(
            Method::POST,
            "/v1/matches/salts",
            BTreeMap::new(),
            Some(salts),
            None,
            None,
            true,
        )
        .await
    }

    pub async fn get_benchmark_metrics(
        &self,
        hero_ids: Option<&[u32]>,
        min_average_badge: Option<u32>,
        max_average_badge: Option<u32>,
        min_unix_timestamp: Option<i64>,
    ) -> Result<Value, ApiError> {
        let mut params = BTreeMap::new();
        if let Some(hids) = hero_ids {
            if !hids.is_empty() {
                params.insert(
                    "hero_ids".into(),
                    hids.iter().map(u32::to_string).collect::<Vec<_>>().join(","),
                );
            }
        }
        if let Some(min_b) = min_average_badge {
            params.insert("min_average_badge".into(), min_b.to_string());
        }
        if let Some(max_b) = max_average_badge {
            params.insert("max_average_badge".into(), max_b.to_string());
        }
        if let Some(ts) = min_unix_timestamp {
            params.insert("min_unix_timestamp".into(), ts.to_string());
        }
        self.request(
            Method::GET,
            "/v1/analytics/player-stats/metrics",
            params,
            None,
            Some("benchmark_metrics"),
            Some(1800.0),
            false,
        )
        .await
    }

    pub async fn get_meta_hero_stats(
        &self,
        min_average_badge: Option<u32>,
        max_average_badge: Option<u32>,
        min_unix_timestamp: Option<i64>,
    ) -> Result<Vec<Value>, ApiError> {
        let mut params = BTreeMap::new();
        if let Some(b) = min_average_badge {
            params.insert("min_average_badge".into(), b.to_string());
        }
        if let Some(b) = max_average_badge {
            params.insert("max_average_badge".into(), b.to_string());
        }
        if let Some(ts) = min_unix_timestamp {
            params.insert("min_unix_timestamp".into(), ts.to_string());
        }
        let res = self
            .request(
                Method::GET,
                "/v1/analytics/hero-stats",
                params,
                None,
                Some("meta_hero_stats"),
                Some(1800.0),
                false,
            )
            .await?;
        Ok(res.as_array().cloned().unwrap_or_default())
    }

    pub async fn get_item_stats(
        &self,
        hero_id: u32,
        min_average_badge: Option<u32>,
        max_average_badge: Option<u32>,
        min_unix_timestamp: Option<i64>,
    ) -> Result<Vec<Value>, ApiError> {
        let mut params = BTreeMap::new();
        params.insert("hero_id".into(), hero_id.to_string());
        params.insert("min_matches".into(), "40".into());
        if let Some(b) = min_average_badge {
            params.insert("min_average_badge".into(), b.to_string());
        }
        if let Some(b) = max_average_badge {
            params.insert("max_average_badge".into(), b.to_string());
        }
        if let Some(ts) = min_unix_timestamp {
            params.insert("min_unix_timestamp".into(), ts.to_string());
        }
        let res = self
            .request(
                Method::GET,
                "/v1/analytics/item-stats",
                params,
                None,
                Some("meta_item_stats"),
                Some(1800.0),
                false,
            )
            .await?;
        Ok(res.as_array().cloned().unwrap_or_default())
    }

    pub async fn get_item_wpa_stats(
        &self,
        hero_id: u32,
        min_average_badge: Option<u32>,
        max_average_badge: Option<u32>,
        min_unix_timestamp: Option<i64>,
    ) -> Result<Vec<Value>, ApiError> {
        let mut params = BTreeMap::new();
        params.insert("hero_ids".into(), hero_id.to_string());
        params.insert("min_purchases".into(), "50".into());
        if let Some(b) = min_average_badge {
            params.insert("min_average_badge".into(), b.to_string());
        }
        if let Some(b) = max_average_badge {
            params.insert("max_average_badge".into(), b.to_string());
        }
        if let Some(ts) = min_unix_timestamp {
            params.insert("min_unix_timestamp".into(), ts.to_string());
        }
        let res = self
            .request(
                Method::GET,
                "/v1/analytics/item-wpa-stats",
                params,
                None,
                Some("meta_item_wpa"),
                Some(1800.0),
                false,
            )
            .await?;
        Ok(res.as_array().cloned().unwrap_or_default())
    }

    pub async fn get_ability_max_first_stats(
        &self,
        hero_id: u32,
        min_average_badge: Option<u32>,
        max_average_badge: Option<u32>,
        min_unix_timestamp: Option<i64>,
    ) -> Result<Vec<Value>, ApiError> {
        let mut params = BTreeMap::new();
        params.insert("hero_id".into(), hero_id.to_string());
        if let Some(b) = min_average_badge {
            params.insert("min_average_badge".into(), b.to_string());
        }
        if let Some(b) = max_average_badge {
            params.insert("max_average_badge".into(), b.to_string());
        }
        if let Some(ts) = min_unix_timestamp {
            params.insert("min_unix_timestamp".into(), ts.to_string());
        }
        let res = self
            .request(
                Method::GET,
                "/v1/analytics/ability-max-first-stats",
                params,
                None,
                Some("meta_ability_max"),
                Some(1800.0),
                false,
            )
            .await?;
        Ok(res.as_array().cloned().unwrap_or_default())
    }

    pub async fn get_hero_counter_stats(
        &self,
        min_average_badge: Option<u32>,
        max_average_badge: Option<u32>,
        min_unix_timestamp: Option<i64>,
        same_lane: bool,
    ) -> Result<Vec<Value>, ApiError> {
        let mut params = BTreeMap::new();
        params.insert("min_matches".into(), "40".into());
        if same_lane {
            params.insert("same_lane_filter".into(), "true".into());
        }
        if let Some(b) = min_average_badge {
            params.insert("min_average_badge".into(), b.to_string());
        }
        if let Some(b) = max_average_badge {
            params.insert("max_average_badge".into(), b.to_string());
        }
        if let Some(ts) = min_unix_timestamp {
            params.insert("min_unix_timestamp".into(), ts.to_string());
        }
        let res = self
            .request(
                Method::GET,
                "/v1/analytics/hero-counter-stats",
                params,
                None,
                Some("meta_hero_counters"),
                Some(3600.0),
                false,
            )
            .await?;
        Ok(res.as_array().cloned().unwrap_or_default())
    }

    pub async fn get_hero_synergy_stats(
        &self,
        min_average_badge: Option<u32>,
        max_average_badge: Option<u32>,
        min_unix_timestamp: Option<i64>,
        same_lane: bool,
    ) -> Result<Vec<Value>, ApiError> {
        let mut params = BTreeMap::new();
        params.insert("min_matches".into(), "40".into());
        if same_lane {
            params.insert("same_lane_filter".into(), "true".into());
        }
        if let Some(b) = min_average_badge {
            params.insert("min_average_badge".into(), b.to_string());
        }
        if let Some(b) = max_average_badge {
            params.insert("max_average_badge".into(), b.to_string());
        }
        if let Some(ts) = min_unix_timestamp {
            params.insert("min_unix_timestamp".into(), ts.to_string());
        }
        let res = self
            .request(
                Method::GET,
                "/v1/analytics/hero-synergy-stats",
                params,
                None,
                Some("meta_hero_synergy"),
                Some(3600.0),
                false,
            )
            .await?;
        Ok(res.as_array().cloned().unwrap_or_default())
    }

    pub async fn get_hero_builds(&self, hero_id: u32, limit: u32) -> Result<Vec<Value>, ApiError> {
        let mut params = BTreeMap::new();
        params.insert("hero_id".into(), hero_id.to_string());
        params.insert("sort_by".into(), "weekly_favorites".into());
        params.insert("sort_direction".into(), "desc".into());
        params.insert("only_latest".into(), "true".into());
        params.insert("build_language".into(), "English".into());
        params.insert("limit".into(), limit.to_string());
        let res = self
            .request(
                Method::GET,
                "/v1/builds",
                params,
                None,
                Some("hero_builds_en"),
                Some(1800.0),
                false,
            )
            .await?;
        Ok(res.as_array().cloned().unwrap_or_default())
    }

    pub async fn get_mate_stats(
        &self,
        account_id: u32,
        min_matches: u32,
    ) -> Result<Vec<Value>, ApiError> {
        let mut params = BTreeMap::new();
        params.insert("min_matches_played".into(), min_matches.to_string());
        let res = self
            .request(
                Method::GET,
                &format!("/v1/players/{account_id}/mate-stats"),
                params,
                None,
                Some(&format!("mates_{account_id}")),
                Some(300.0),
                false,
            )
            .await?;
        Ok(res.as_array().cloned().unwrap_or_default())
    }

    pub async fn get_enemy_stats(
        &self,
        account_id: u32,
        min_matches: u32,
    ) -> Result<Vec<Value>, ApiError> {
        let mut params = BTreeMap::new();
        params.insert("min_matches_played".into(), min_matches.to_string());
        let res = self
            .request(
                Method::GET,
                &format!("/v1/players/{account_id}/enemy-stats"),
                params,
                None,
                Some(&format!("enemies_{account_id}")),
                Some(300.0),
                false,
            )
            .await?;
        Ok(res.as_array().cloned().unwrap_or_default())
    }

    pub async fn get_leaderboard(
        &self,
        region: &str,
        hero_id: Option<u32>,
    ) -> Result<Value, ApiError> {
        let clean_region = match region {
            "Europe" | "NAmerica" | "SAmerica" | "Asia" | "Oceania" => region,
            _ => "Europe",
        };
        let path = match hero_id.filter(|&h| h > 0) {
            Some(hid) => format!("/v1/leaderboard/{clean_region}/{hid}"),
            None => format!("/v1/leaderboard/{clean_region}"),
        };
        self.request(
            Method::GET,
            &path,
            BTreeMap::new(),
            None,
            Some("leaderboard"),
            Some(900.0),
            false,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broadcast_url_allowlist_blocks_ssrf() {
        assert!(DeadlockApiClient::validate_broadcast_url(
            "https://dist1-iad1.steamcontent.com/tv/12345"
        )
        .is_ok());
        assert!(DeadlockApiClient::validate_broadcast_url(
            "http://replay184.valve.net/1422450/98765"
        )
        .is_ok());
        assert!(DeadlockApiClient::validate_broadcast_url("http://127.0.0.1:47281/overwolf/state").is_err());
        assert!(DeadlockApiClient::validate_broadcast_url("http://169.254.169.254/latest/meta-data").is_err());
        assert!(DeadlockApiClient::validate_broadcast_url("https://steamcontent.com.evil.example/tv").is_err());
        assert!(DeadlockApiClient::validate_broadcast_url("file:///etc/passwd").is_err());
        assert!(DeadlockApiClient::validate_broadcast_url("https://user:pass@dist1.steamcontent.com/tv").is_err());
        assert!(DeadlockApiClient::validate_broadcast_url("https://dist1.steamcontent.com:8080/tv").is_err());
    }
}
