use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

pub const STEAM_ID64_BASE: u64 = 76561197960265728;
pub const DEADLOCK_API_BASE_URL: &str = "https://api.deadlock-api.com";

pub fn default_rank_name(tier: u32) -> &'static str {
    match tier {
        0 => "Obscurus",
        1 => "Initiate",
        2 => "Seeker",
        3 => "Acolyte",
        4 => "Sentinel",
        5 => "Mystic",
        6 => "Ritualist",
        7 => "Emissary",
        8 => "Oracle",
        9 => "Phantom",
        10 => "Ascendant",
        11 => "Eternus",
        _ => "Unranked",
    }
}

pub fn sanitize_hex_color(raw: &str, fallback: &str) -> String {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix('#') {
        if matches!(hex.len(), 3 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return s.to_string();
        }
    }
    fallback.to_string()
}

pub fn default_rank_color(tier: u32) -> &'static str {
    match tier {
        1 => "#6A3E1E",
        2 => "#882355",
        3 => "#5C6DAB",
        4 => "#719C47",
        5 => "#DDA326",
        6 => "#EE4F57",
        7 => "#B47FEB",
        8 => "#955138",
        9 => "#7C7C7C",
        10 => "#C39751",
        11 => "#5CE9A9",
        _ => "#7b849b",
    }
}

pub fn roman_subrank(subrank: u32) -> &'static str {
    match subrank {
        1 => "I",
        2 => "II",
        3 => "III",
        4 => "IV",
        5 => "V",
        6 => "VI",
        _ => "",
    }
}

pub fn default_rank_description(tier: u32) -> &'static str {
    match tier {
        0 => "Uncalibrated / unranked — play ranked matches to earn a rank badge.",
        1 => "Tier 1 of 11 · Entry bracket learning heroes, lanes, and core mechanics.",
        2 => "Tier 2 of 11 · Early competitive bracket building shop, movement, and wave fundamentals.",
        3 => "Tier 3 of 11 · Developing bracket focusing on soul secures, denies, and lane trades.",
        4 => "Tier 4 of 11 · Mid-low bracket sharpening objective rotations and fight positioning.",
        5 => "Tier 5 of 11 · Solid mid-tier bracket with consistent farming, builds, and map awareness.",
        6 => "Tier 6 of 11 · Above-average bracket emphasizing macro timing, mid-boss setups, and counter-items.",
        7 => "Tier 7 of 11 · Skilled bracket with strong laning, fast soul tempo, and coordinated picks.",
        8 => "Tier 8 of 11 · High-skill bracket with tight macro control, synergy, and crisp mechanics.",
        9 => "Tier 9 of 11 · Very high MMR bracket with deep hero mastery and punishing rotations.",
        10 => "Tier 10 of 11 · Elite competitive bracket just below the top global ladder.",
        11 => "Tier 11 of 11 · Pinnacle rank — subranks I–VI are percentile-based and refreshed daily by Valve.",
        _ => "Unranked — no recent ranked badge reported.",
    }
}

pub fn rank_tiers_list() -> Vec<Value> {
    (1..=11)
        .map(|t| {
            serde_json::json!({
                "tier": t,
                "name": default_rank_name(t),
                "color": default_rank_color(t),
                "description": default_rank_description(t),
            })
        })
        .collect()
}

pub fn get_data_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("REMLET_DATA_DIR")
        .or_else(|_| std::env::var("DEADLOCK_TRACKER_DATA_DIR"))
    {
        if !override_dir.trim().is_empty() {
            let p = PathBuf::from(override_dir);
            let _ = std::fs::create_dir_all(&p);
            return p;
        }
    }
    let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    let p = base.join("remlet");
    let legacy = base.join("deadlock-tracker");
    if !p.exists() && legacy.exists() {
        let _ = std::fs::rename(&legacy, &p);
    }
    let _ = std::fs::create_dir_all(&p);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700));
    }
    p
}

pub fn get_db_path() -> PathBuf {
    get_data_dir().join("tracker.db")
}

/// Convert SteamID3, SteamID64, `[U:1:12345]`, or Steam profile URL into SteamID3 (u32).
pub fn normalize_account_id(raw: &str) -> Option<u32> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }

    static BRACKET_RE: OnceLock<Regex> = OnceLock::new();
    static URL_RE: OnceLock<Regex> = OnceLock::new();

    let bracket_re = BRACKET_RE.get_or_init(|| Regex::new(r"(?i)\[U:1:(\d+)\]").unwrap());
    let url_re =
        URL_RE.get_or_init(|| Regex::new(r"(?i)steamcommunity\.com/profiles/(\d+)").unwrap());

    let parsed: u64 = if let Some(cap) = bracket_re.captures(text) {
        cap.get(1)?.as_str().parse().ok()?
    } else if let Some(cap) = url_re.captures(text) {
        cap.get(1)?.as_str().parse().ok()?
    } else if text.chars().all(|c| c.is_ascii_digit()) {
        text.parse().ok()?
    } else {
        return None;
    };

    if parsed == 0 {
        return None;
    }
    let normalized = if parsed >= STEAM_ID64_BASE {
        parsed - STEAM_ID64_BASE
    } else {
        parsed
    };
    u32::try_from(normalized).ok().filter(|&v| v > 0)
}

pub fn account_id_to_steam64(account_id: u32) -> u64 {
    (account_id as u64) + STEAM_ID64_BASE
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecodedRank {
    pub badge: u32,
    pub tier: u32,
    pub subrank: u32,
    pub name: String,
    pub label: String,
    pub color: String,
    pub description: String,
    pub image_url: Option<String>,
    pub rating: Option<i64>,
    pub rating_delta: Option<i64>,
    pub is_estimated: bool,
    pub rating_source: String,
}

/// Valve Beta Season 2 flat progress scale: each tier (6 subranks) spans 6,500 SR
/// (subranks I–V = 1,000 each, subrank VI = 1,500). Tier 1 Initiate starts at 0;
/// Tier 3 Acolyte I starts at 13,000; Tier 11 Eternus I starts at 65,000.
pub fn badge_to_sr(badge: u32) -> i64 {
    if badge < 10 {
        return 0;
    }
    let tier = (badge / 10).clamp(1, 11) as i64;
    let sub = (badge % 10).clamp(1, 6) as i64;
    let tier_base = (tier - 1) * 6500;
    let sub_offset = (sub - 1) * 1000 + 500;
    tier_base + sub_offset
}

/// Inverse of `badge_to_sr`: convert an SR / MMR score (0..72,000+) into a Deadlock badge (11..116).
pub fn sr_to_badge(sr: i64) -> u32 {
    let clamped = sr.clamp(0, 71_499);
    let tier = ((clamped / 6500) + 1).clamp(1, 11) as u32;
    let rem = clamped % 6500;
    let sub = if rem >= 5000 {
        6
    } else {
        ((rem / 1000) + 1).clamp(1, 5) as u32
    };
    tier * 10 + sub
}

pub fn decode_badge(badge: u32, rank_map: Option<&HashMap<u32, Value>>) -> DecodedRank {
    if badge == 0 {
        return DecodedRank {
            badge: 0,
            tier: 0,
            subrank: 0,
            name: "Unranked".to_string(),
            label: "Unranked".to_string(),
            color: "#7b849b".to_string(),
            description: default_rank_description(0).to_string(),
            image_url: None,
            rating: None,
            rating_delta: None,
            is_estimated: false,
            rating_source: "unranked".to_string(),
        };
    }

    let tier = badge / 10;
    let subrank = badge % 10;
    let info = rank_map.and_then(|m| m.get(&tier));
    let name = info
        .and_then(|v| v.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| default_rank_name(tier))
        .to_string();
    let fallback_color = default_rank_color(tier);
    let color = info
        .and_then(|v| v.get("color"))
        .and_then(|v| v.as_str())
        .map(|c| sanitize_hex_color(c, fallback_color))
        .unwrap_or_else(|| fallback_color.to_string());

    let sub_lbl = roman_subrank(subrank);
    let label = if tier > 0 {
        if !sub_lbl.is_empty() {
            format!("{name} {sub_lbl}")
        } else {
            name.clone()
        }
    } else {
        "Unranked".to_string()
    };

    let image_url = if tier > 0 && subrank > 0 {
        Some(format!(
            "{DEADLOCK_API_BASE_URL}/v1/assets/ranks/{tier}/{subrank}/image"
        ))
    } else {
        None
    };

    DecodedRank {
        badge,
        tier,
        subrank,
        name,
        label,
        color,
        description: default_rank_description(tier).to_string(),
        image_url,
        rating: Some(badge_to_sr(badge)),
        rating_delta: None,
        is_estimated: false,
        rating_source: "official".to_string(),
    }
}

/// Calibrate an Estimated MMR (on Valve's Season 2 SR scale: 0–71,500) from 60-day aggregate stats
/// when a player has not calibrated in Ranked mode yet (`badge == 0`).
pub fn estimate_rank_from_stats(
    overall: &Value,
    rank_map: Option<&HashMap<u32, Value>>,
) -> Option<DecodedRank> {
    let matches = overall.get("matches_played").and_then(|v| v.as_i64()).unwrap_or(0);
    if matches < 3 {
        return None;
    }
    let wr = overall.get("win_rate").and_then(|v| v.as_f64()).unwrap_or(50.0);
    let spm = overall.get("networth_per_min").and_then(|v| v.as_f64()).unwrap_or(1050.0);
    let dpm = overall.get("damage_per_min").and_then(|v| v.as_f64()).unwrap_or(800.0);
    let odpm = overall.get("obj_damage_per_min").and_then(|v| v.as_f64()).unwrap_or(110.0);
    let kda = overall.get("kda").and_then(|v| v.as_f64()).unwrap_or(2.5);
    let deaths = overall.get("deaths_per_match").and_then(|v| v.as_f64()).unwrap_or(7.0);
    let acc = overall.get("accuracy").and_then(|v| v.as_f64()).unwrap_or(48.0);

    // Calibrated against 2026 Deadlock global tier medians (Seeker..Ascendant)
    let mut sr = 22_000.0; // Sentinel III baseline
    sr += ((wr - 50.0) * 650.0).clamp(-9500.0, 11000.0);
    sr += ((spm - 1120.0) * 28.0).clamp(-7500.0, 8500.0);
    sr += ((dpm - 840.0) * 14.0).clamp(-4500.0, 6000.0);
    sr += ((odpm - 130.0) * 42.0).clamp(-4500.0, 7500.0);
    sr += ((kda - 2.75) * 4200.0).clamp(-6500.0, 8500.0);
    sr -= ((deaths - 6.3) * 1800.0).clamp(-4500.0, 7000.0);
    if acc > 5.0 {
        sr += ((acc - 52.0) * 520.0).clamp(-6500.0, 8000.0);
    }

    // Pull low-sample players slightly toward middle so 3 lucky games don't estimate Eternus
    let confidence = ((matches as f64) / 20.0).clamp(0.35, 1.0);
    let final_sr = (22_000.0 + (sr - 22_000.0) * confidence).clamp(3_500.0, 66_000.0).round() as i64;
    let est_badge = sr_to_badge(final_sr);
    let mut decoded = decode_badge(est_badge, rank_map);
    decoded.label = format!("~{} (Est.)", decoded.label);
    decoded.rating = Some(final_sr);
    decoded.is_estimated = true;
    decoded.rating_source = "estimated_mmr".to_string();
    decoded.description = format!(
        "Unranked in Season 2 Ranked — Estimated ~{} MMR ({}) calibrated from {} recent matches vs global tier medians.",
        final_sr,
        decoded.name,
        matches
    );
    Some(decoded)
}

pub fn badge_tier_bounds(tier: u32) -> (u32, u32) {
    let clamped = tier.clamp(1, 11);
    (clamped * 10 + 1, clamped * 10 + 6)
}

/// Ordered ladder of all 66 valid Deadlock rank badges (`11..16`, `21..26`, ..., `111..116`).
pub fn rank_ladder() -> Vec<u32> {
    let mut out = Vec::with_capacity(66);
    for t in 1..=11 {
        for s in 1..=6 {
            out.push(t * 10 + s);
        }
    }
    out
}

/// Return inclusive `(min_badge, max_badge)` spanning ±`radius` subranks around `badge`.
pub fn similar_badge_bounds(badge: u32, radius: usize) -> (u32, u32) {
    let ladder = rank_ladder();
    let clamped_badge = if ladder.contains(&badge) {
        badge
    } else if badge == 0 {
        73
    } else {
        let t = (badge / 10).clamp(1, 11);
        let s = match badge % 10 {
            1..=6 => badge % 10,
            _ => 3,
        };
        t * 10 + s
    };

    let idx = ladder.iter().position(|&b| b == clamped_badge).unwrap_or(38);
    let lo = idx.saturating_sub(radius);
    let hi = (idx + radius).min(ladder.len() - 1);
    (ladder[lo], ladder[hi])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_id_normalization() {
        let id3: u32 = 123456789;
        let id64 = account_id_to_steam64(id3);
        assert_eq!(normalize_account_id(&id3.to_string()), Some(id3));
        assert_eq!(normalize_account_id(&id64.to_string()), Some(id3));
        assert_eq!(normalize_account_id(&format!("[U:1:{id3}]")), Some(id3));
        assert_eq!(
            normalize_account_id(&format!("https://steamcommunity.com/profiles/{id64}/")),
            Some(id3)
        );
        assert_eq!(normalize_account_id("NotANumber"), None);
    }

    #[test]
    fn badge_decoding_and_similar_bounds() {
        let d = decode_badge(74, None);
        assert_eq!(d.tier, 7);
        assert_eq!(d.subrank, 4);
        assert_eq!(d.label, "Emissary IV");
        assert_eq!(similar_badge_bounds(74, 3), (71, 81));
        assert_eq!(similar_badge_bounds(42, 2), (36, 44));
        assert_eq!(similar_badge_bounds(11, 3), (11, 14));
        assert_eq!(similar_badge_bounds(116, 3), (113, 116));

        // Valve Beta Season 2 flat SR scale: Acolyte I (31) starts at 13,000 SR
        assert_eq!(sr_to_badge(13_350), 31);
        assert_eq!(sr_to_badge(badge_to_sr(74)), 74);

        let est = estimate_rank_from_stats(
            &serde_json::json!({
                "matches_played": 40,
                "win_rate": 46.0,
                "networth_per_min": 1090.0,
                "damage_per_min": 770.0,
                "obj_damage_per_min": 80.0,
                "kda": 2.6,
                "deaths_per_match": 6.8,
                "accuracy": 43.0
            }),
            None,
        )
        .expect("should estimate MMR");
        assert!(est.is_estimated);
        assert!(est.rating.unwrap() >= 5000 && est.rating.unwrap() <= 25000);
    }

    #[test]
    fn hex_color_sanitizer_blocks_css_injection() {
        assert_eq!(sanitize_hex_color("#eab044", "#000000"), "#eab044");
        assert_eq!(sanitize_hex_color("#fff", "#000000"), "#fff");
        assert_eq!(
            sanitize_hex_color("red; background:url(https://evil.example)", "#d4af37"),
            "#d4af37"
        );
        assert_eq!(sanitize_hex_color("#zzzzzz", "#d4af37"), "#d4af37");
    }
}
