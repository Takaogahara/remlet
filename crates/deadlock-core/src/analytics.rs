use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use crate::api_client::{ApiError, DeadlockApiClient};
use crate::config::{
    badge_tier_bounds, decode_badge, default_rank_description, default_rank_name,
    estimate_rank_from_stats, normalize_account_id, similar_badge_bounds, sr_to_badge, DecodedRank,
};
use crate::db::{now_unix_f64, TrackerDB};
use crate::local_game::{
    extract_account_ids_from_text, extract_status_players_from_text, inspect_local_game,
    StatusPlayer,
};

/// Decode Source 2 `m_PlayerDataGlobal__m_vecUpgrades` little-endian hex strings (e.g. `"82e7349b00000000"`)
/// into resolved Deadlock item objects (`{ id, name, slot, tier, image }`).
fn decode_live_upgrade_id(hex_str: &str) -> Option<u32> {
    let s = hex_str.trim();
    if s.len() < 8 {
        return None;
    }
    let b0 = u8::from_str_radix(&s[0..2], 16).ok()?;
    let b1 = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b2 = u8::from_str_radix(&s[4..6], 16).ok()?;
    let b3 = u8::from_str_radix(&s[6..8], 16).ok()?;
    let id = u32::from_le_bytes([b0, b1, b2, b3]);
    if id > 0 { Some(id) } else { None }
}

fn build_live_stats_from_row(row: &Value, items_map: &HashMap<u32, Value>, elapsed_s: i64) -> Value {
    let mut equipped: Vec<Value> = Vec::new();
    let mut seen = HashSet::new();
    if let Some(arr) = row.get("upgrades").and_then(|v| v.as_array()) {
        for entry in arr {
            let maybe_id = entry
                .as_str()
                .and_then(decode_live_upgrade_id)
                .or_else(|| entry.as_u64().map(|u| u as u32));
            let Some(iid) = maybe_id else { continue; };
            if !seen.insert(iid) {
                continue;
            }
            if let Some(imeta) = items_map.get(&iid) {
                if imeta.get("type").and_then(|v| v.as_str()) == Some("upgrade") {
                    equipped.push(json!({
                        "id": iid,
                        "name": imeta.get("name"),
                        "slot": imeta.get("item_slot_type"),
                        "tier": imeta.get("item_tier"),
                        "image": imeta.get("image"),
                    }));
                }
            }
        }
    }
    equipped.sort_by(|a, b| {
        val_i64(b, "tier")
            .cmp(&val_i64(a, "tier"))
            .then_with(|| {
                a.get("slot")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .cmp(b.get("slot").and_then(|v| v.as_str()).unwrap_or(""))
            })
    });

    let kills = val_i64(row, "kills");
    let deaths = val_i64(row, "deaths");
    let assists = val_i64(row, "assists");
    let net_worth = val_i64(row, "net_worth");
    let last_hits = val_i64(row, "last_hits");
    let denies = val_i64(row, "denies");
    let hero_damage = val_i64(row, "hero_damage");
    let obj_damage = val_i64(row, "obj_damage");
    let healing = val_i64(row, "healing");

    let tick_s = val_i64(row, "tick") / 64;
    let dur_s = elapsed_s.max(tick_s).max(60);
    let dur_m = (dur_s as f64) / 60.0;
    let spm = round1((net_worth as f64) / dur_m);
    let dpm = round1((hero_damage as f64) / dur_m);
    let odpm = round1((obj_damage as f64) / dur_m);
    let lh10 = (last_hits as f64) / (dur_m / 10.0);

    let performance = compute_match_grade(
        kills,
        deaths,
        assists,
        spm,
        lh10,
        denies,
        Some(dpm),
        Some(odpm),
        false,
    );

    // Live Souls Breakdown from Source 2 CreepGold fields + remaining Kills/Objectives/Crates
    let lane_kill_gold = val_i64(row, "creep_gold_kill");
    let orb_gold = val_i64(row, "creep_gold_air_orb") + val_i64(row, "creep_gold_ground_orb");
    let neutral_gold = val_i64(row, "creep_gold_neutral");
    let deny_gold = val_i64(row, "creep_gold_deny");
    let creep_sum = lane_kill_gold + orb_gold + neutral_gold + deny_gold;
    let combat_obj_gold = (net_worth - creep_sum).max(0);
    let total_earned = (creep_sum + combat_obj_gold).max(1) as f64;
    let souls_breakdown = json!({
        "total_net_worth": net_worth,
        "lane_creeps": lane_kill_gold,
        "soul_orbs": orb_gold,
        "neutrals": neutral_gold,
        "denies_gold": deny_gold,
        "kills_obj_other": combat_obj_gold,
        "segments": [
            { "key": "lane_creeps", "label": "Lane Troopers", "amount": lane_kill_gold, "pct": round1(100.0 * lane_kill_gold as f64 / total_earned), "color": "#e6aa3e" },
            { "key": "soul_orbs", "label": "Soul Orbs", "amount": orb_gold, "pct": round1(100.0 * orb_gold as f64 / total_earned), "color": "#38bdf8" },
            { "key": "kills_obj", "label": "Kills, Obj & Crates", "amount": combat_obj_gold, "pct": round1(100.0 * combat_obj_gold as f64 / total_earned), "color": "#f46672" },
            { "key": "neutrals", "label": "Jungle Camps", "amount": neutral_gold, "pct": round1(100.0 * neutral_gold as f64 / total_earned), "color": "#2dd4a2" },
            { "key": "denies", "label": "Orb Denies", "amount": deny_gold, "pct": round1(100.0 * deny_gold as f64 / total_earned), "color": "#a78bfa" },
        ]
    });

    json!({
        "level": val_i64(row, "level"),
        "hp": val_i64(row, "hp"),
        "max_hp": val_i64(row, "max_hp"),
        "alive": row.get("alive").and_then(|v| v.as_bool()).unwrap_or(true),
        "unspent_souls": val_i64(row, "gold"),
        "kills": kills,
        "deaths": deaths,
        "assists": assists,
        "kda": round2(((kills + assists) as f64) / (deaths.max(1) as f64)),
        "net_worth": net_worth,
        "souls_per_min": spm,
        "last_hits": last_hits,
        "denies": denies,
        "hero_damage": hero_damage,
        "damage_per_min": dpm,
        "obj_damage": obj_damage,
        "obj_damage_per_min": odpm,
        "healing": healing,
        "kill_streak": val_i64(row, "kill_streak"),
        "has_rejuv": row.get("has_rejuv").and_then(|v| v.as_bool()).unwrap_or(false),
        "performance": performance,
        "souls_breakdown": souls_breakdown,
        "items": equipped,
    })
}

fn val_i64(v: &Value, key: &str) -> i64 {
    v.get(key)
        .and_then(|x| x.as_i64().or_else(|| x.as_u64().map(|u| u as i64)))
        .unwrap_or(0)
}

fn val_u32(v: &Value, key: &str) -> u32 {
    val_i64(v, key).max(0) as u32
}

fn val_u64(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(|x| x.as_u64()).unwrap_or(0)
}

fn val_f64(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(|x| x.as_f64()).unwrap_or(0.0)
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// Statlocker-style 0–100 Performance Score & Letter Grade (`S+` through `D`) for a single match,
/// including a transparent component breakdown for the post-match summary.
pub fn compute_match_grade(
    kills: i64,
    deaths: i64,
    assists: i64,
    souls_per_min: f64,
    last_hits_per_10m: f64,
    denies: i64,
    hero_dmg_per_min: Option<f64>,
    obj_dmg_per_min: Option<f64>,
    win: bool,
) -> Value {
    let kda = ((kills + assists) as f64) / (deaths.max(1) as f64);
    let kda_pts = ((kda - 2.0) * 7.5).clamp(-18.0, 22.0);
    let death_pts = -((deaths as f64 - 5.0).max(0.0) * 1.8).min(14.0);
    let econ_pts = ((souls_per_min - 980.0) / 28.0).clamp(-14.0, 18.0);
    let farm_pts = ((last_hits_per_10m - 48.0) * 0.16).clamp(-6.0, 7.0)
        + ((denies as f64 - 5.0) * 0.45).clamp(-3.0, 6.0);
    let dmg_pts = hero_dmg_per_min.map(|dpm| ((dpm - 820.0) / 70.0).clamp(-8.0, 11.0));
    let obj_pts = obj_dmg_per_min.map(|odpm| ((odpm - 180.0) / 38.0).clamp(-5.0, 9.0));
    let win_pts = if win { 4.0 } else { 0.0 };

    let score = 48.0
        + kda_pts
        + death_pts
        + econ_pts
        + farm_pts
        + dmg_pts.unwrap_or(0.0)
        + obj_pts.unwrap_or(0.0)
        + win_pts;

    let final_score = score.clamp(12.0, 99.0).round() as i64;
    let (grade, tone) = match final_score {
        90..=100 => ("S+", "good"),
        82..=89 => ("S", "good"),
        72..=81 => ("A", "amber"),
        60..=71 => ("B", "sapphire"),
        46..=59 => ("C", "muted"),
        _ => ("D", "danger"),
    };

    let kda_why = if kda >= 2.0 {
        format!("{:.2} KDA is +{:.2} above the 2.0 baseline (+7.5 pts per 1.0 KDA)", kda, kda - 2.0)
    } else {
        format!("{:.2} KDA is {:.2} below the 2.0 baseline (−7.5 pts per 1.0 KDA)", kda, 2.0 - kda)
    };
    let death_why = if deaths <= 5 {
        format!("{deaths} deaths (at or under the 5-death safe threshold — 0 penalty)")
    } else {
        format!("{deaths} deaths = {} over the 5-death threshold (−1.8 pts each, max −14)", deaths - 5)
    };
    let econ_why = if souls_per_min >= 980.0 {
        format!("{:.0}/m is +{:.0}/m above the 980/m baseline (+1 pt per 28/m)", souls_per_min, souls_per_min - 980.0)
    } else {
        format!("{:.0}/m is {:.0}/m below the 980/m baseline (−1 pt per 28/m)", souls_per_min, 980.0 - souls_per_min)
    };
    let farm_why = format!(
        "{:.0} LH/10m vs 48 baseline & {denies} denies vs 5 baseline",
        last_hits_per_10m
    );

    let mut components = vec![
        json!({
            "key": "kda",
            "label": "Combat & KDA",
            "delta": round1(kda_pts),
            "min_delta": -18.0,
            "max_delta": 22.0,
            "missed": round1((22.0 - kda_pts).max(0.0)),
            "penalty": round1((-kda_pts).max(0.0)),
            "baseline": "2.0 KDA",
            "max_target": "4.9+ KDA",
            "why": kda_why,
            "pct": ((kda_pts + 18.0) / 40.0 * 100.0).clamp(5.0, 100.0).round() as i64,
            "value": format!("{kills}/{deaths}/{assists} ({:.2} KDA)", kda),
        }),
        json!({
            "key": "survival",
            "label": "Survivability",
            "delta": round1(death_pts),
            "min_delta": -14.0,
            "max_delta": 0.0,
            "missed": round1((-death_pts).max(0.0)),
            "penalty": round1((-death_pts).max(0.0)),
            "baseline": "≤ 5 deaths",
            "max_target": "≤ 5 deaths",
            "why": death_why,
            "pct": ((death_pts + 14.0) / 14.0 * 100.0).clamp(5.0, 100.0).round() as i64,
            "value": format!("{deaths} deaths"),
        }),
        json!({
            "key": "economy",
            "label": "Soul Economy",
            "delta": round1(econ_pts),
            "min_delta": -14.0,
            "max_delta": 18.0,
            "missed": round1((18.0 - econ_pts).max(0.0)),
            "penalty": round1((-econ_pts).max(0.0)),
            "baseline": "980 souls/m",
            "max_target": "1,484+ souls/m",
            "why": econ_why,
            "pct": ((econ_pts + 14.0) / 32.0 * 100.0).clamp(5.0, 100.0).round() as i64,
            "value": format!("{:.0} souls/min", souls_per_min),
        }),
        json!({
            "key": "farm",
            "label": "Lane CS & Denies",
            "delta": round1(farm_pts),
            "min_delta": -9.0,
            "max_delta": 13.0,
            "missed": round1((13.0 - farm_pts).max(0.0)),
            "penalty": round1((-farm_pts).max(0.0)),
            "baseline": "48 LH/10m · 5 den",
            "max_target": "92+ LH/10m · 18+ den",
            "why": farm_why,
            "pct": ((farm_pts + 9.0) / 22.0 * 100.0).clamp(5.0, 100.0).round() as i64,
            "value": format!("{:.0} LH/10m · {denies} denies", last_hits_per_10m),
        }),
    ];
    if let (Some(dp), Some(dpm)) = (dmg_pts, hero_dmg_per_min) {
        let dmg_why = if dpm >= 820.0 {
            format!("{:.0}/m is +{:.0}/m above the 820/m baseline (+1 pt per 70/m)", dpm, dpm - 820.0)
        } else {
            format!("{:.0}/m is {:.0}/m below the 820/m baseline (−1 pt per 70/m)", dpm, 820.0 - dpm)
        };
        components.push(json!({
            "key": "hero_dmg",
            "label": "Hero Damage",
            "delta": round1(dp),
            "min_delta": -8.0,
            "max_delta": 11.0,
            "missed": round1((11.0 - dp).max(0.0)),
            "penalty": round1((-dp).max(0.0)),
            "baseline": "820 dmg/m",
            "max_target": "1,590+ dmg/m",
            "why": dmg_why,
            "pct": ((dp + 8.0) / 19.0 * 100.0).clamp(5.0, 100.0).round() as i64,
            "value": format!("{:.0} dmg/min", dpm),
        }));
    }
    if let (Some(op), Some(odpm)) = (obj_pts, obj_dmg_per_min) {
        let obj_why = if odpm >= 180.0 {
            format!("{:.0}/m is +{:.0}/m above the 180/m baseline (+1 pt per 38/m)", odpm, odpm - 180.0)
        } else {
            format!("{:.0}/m is {:.0}/m below the 180/m baseline (−1 pt per 38/m)", odpm, 180.0 - odpm)
        };
        components.push(json!({
            "key": "obj_dmg",
            "label": "Objective Pressure",
            "delta": round1(op),
            "min_delta": -5.0,
            "max_delta": 9.0,
            "missed": round1((9.0 - op).max(0.0)),
            "penalty": round1((-op).max(0.0)),
            "baseline": "180 obj/m",
            "max_target": "522+ obj/m",
            "why": obj_why,
            "pct": ((op + 5.0) / 14.0 * 100.0).clamp(5.0, 100.0).round() as i64,
            "value": format!("{:.0} obj/min", odpm),
        }));
    }
    components.push(json!({
        "key": "win",
        "label": "Victory Bonus",
        "delta": win_pts,
        "min_delta": 0.0,
        "max_delta": 4.0,
        "missed": if win { 0.0 } else { 4.0 },
        "penalty": 0.0,
        "baseline": "Win = +4",
        "max_target": "Match Won",
        "why": if win { "Match won (+4 bonus points)" } else { "Match lost (0 of +4 victory bonus)" },
        "pct": if win { 100 } else { 0 },
        "value": if win { "Match Won" } else { "Match Lost" },
    }));

    let total_gained: f64 = components
        .iter()
        .filter_map(|c| c.get("delta").and_then(|v| v.as_f64()))
        .filter(|&d| d > 0.0)
        .sum();
    let total_penalties: f64 = components
        .iter()
        .filter_map(|c| c.get("delta").and_then(|v| v.as_f64()))
        .filter(|&d| d < 0.0)
        .map(|d| -d)
        .sum();
    let total_missed: f64 = components
        .iter()
        .filter_map(|c| c.get("missed").and_then(|v| v.as_f64()))
        .sum();

    json!({
        "score": final_score,
        "raw_score": round1(score),
        "missing_to_100": (100 - final_score).max(0),
        "grade": grade,
        "tone": tone,
        "base": 48,
        "total_gained": round1(total_gained),
        "total_penalties": round1(total_penalties),
        "total_missed": round1(total_missed),
        "components": components,
    })
}

pub fn is_match_win(entry: &Value) -> bool {
    let result = entry.get("match_result").and_then(|v| v.as_i64());
    let team = entry.get("player_team").and_then(|v| v.as_i64());
    if let (Some(r), Some(t)) = (result, team) {
        if (r == 0 || r == 1) && (t == 0 || t == 1) {
            return r == t;
        }
    }
    entry
        .get("player_match_outcome")
        .and_then(|v| v.as_i64())
        .map(|o| o == 0)
        .unwrap_or(false)
}

pub fn estimate_percentile(value: f64, dist: Option<&Value>, lower_is_better: bool) -> Option<f64> {
    let dist = dist?;
    let keys = [
        (1.0, "percentile1"),
        (5.0, "percentile5"),
        (10.0, "percentile10"),
        (25.0, "percentile25"),
        (50.0, "percentile50"),
        (75.0, "percentile75"),
        (90.0, "percentile90"),
        (95.0, "percentile95"),
        (99.0, "percentile99"),
    ];
    let mut valid: Vec<(f64, f64)> = keys
        .iter()
        .filter_map(|(p, k)| dist.get(*k).and_then(|v| v.as_f64()).map(|val| (*p, val)))
        .collect();
    if valid.len() < 2 {
        return None;
    }
    valid.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));

    let raw_p = if value <= valid[0].1 {
        valid[0].0
    } else if value >= valid[valid.len() - 1].1 {
        valid[valid.len() - 1].0
    } else {
        let mut p = 50.0;
        for w in valid.windows(2) {
            let (p0, v0) = w[0];
            let (p1, v1) = w[1];
            if value >= v0 && value <= v1 {
                p = if (v1 - v0).abs() < f64::EPSILON {
                    p1
                } else {
                    p0 + ((value - v0) / (v1 - v0)) * (p1 - p0)
                };
                break;
            }
        }
        p
    };

    let score = if lower_is_better { 100.0 - raw_p } else { raw_p };
    Some(round1(score.clamp(1.0, 99.0)))
}

fn aggregate_hero_stats_rows(rows: &[&Value]) -> Value {
    let total_matches: i64 = rows.iter().map(|r| val_i64(r, "matches_played")).sum();
    let total_wins: i64 = rows.iter().map(|r| val_i64(r, "wins")).sum();
    let total_time_s: i64 = rows.iter().map(|r| val_i64(r, "time_played")).sum();
    let total_kills: i64 = rows.iter().map(|r| val_i64(r, "kills")).sum();
    let total_deaths: i64 = rows.iter().map(|r| val_i64(r, "deaths")).sum();
    let total_assists: i64 = rows.iter().map(|r| val_i64(r, "assists")).sum();

    if total_matches <= 0 {
        return json!({
            "matches_played": 0, "wins": 0, "win_rate": 0.0, "kda": 0.0,
            "kills_per_match": 0.0, "deaths_per_match": 0.0, "assists_per_match": 0.0,
            "networth_per_min": 0.0, "damage_per_min": 0.0, "obj_damage_per_min": 0.0,
            "damage_taken_per_min": 0.0, "last_hits_per_min": 0.0, "denies_per_min": 0.0,
            "denies_per_match": 0.0, "accuracy": 0.0, "crit_shot_rate": 0.0, "time_played_s": 0
        });
    }

    let weighted_time = |field: &str| -> f64 {
        if total_time_s > 0 {
            rows.iter()
                .map(|r| val_f64(r, field) * (val_i64(r, "time_played") as f64))
                .sum::<f64>()
                / (total_time_s as f64)
        } else {
            rows.iter()
                .map(|r| val_f64(r, field) * (val_i64(r, "matches_played") as f64))
                .sum::<f64>()
                / (total_matches as f64)
        }
    };
    let weighted_matches = |field: &str| -> f64 {
        rows.iter()
            .map(|r| val_f64(r, field) * (val_i64(r, "matches_played") as f64))
            .sum::<f64>()
            / (total_matches as f64)
    };

    let raw_acc = weighted_matches("accuracy");
    let raw_crit = weighted_matches("crit_shot_rate");
    let acc = if raw_acc <= 1.0 { raw_acc * 100.0 } else { raw_acc };
    let crit = if raw_crit <= 1.0 { raw_crit * 100.0 } else { raw_crit };
    let tm = total_matches as f64;

    json!({
        "matches_played": total_matches,
        "wins": total_wins,
        "win_rate": round1(100.0 * (total_wins as f64) / tm),
        "kda": round2(((total_kills + total_assists) as f64) / (total_deaths.max(1) as f64)),
        "kills_per_match": round1((total_kills as f64) / tm),
        "deaths_per_match": round1((total_deaths as f64) / tm),
        "assists_per_match": round1((total_assists as f64) / tm),
        "networth_per_min": round1(weighted_time("networth_per_min")),
        "damage_per_min": round1(weighted_time("damage_per_min")),
        "obj_damage_per_min": round1(weighted_time("obj_damage_per_min")),
        "damage_taken_per_min": round1(weighted_time("damage_taken_per_min")),
        "last_hits_per_min": round2(weighted_time("last_hits_per_min")),
        "denies_per_min": round2(weighted_time("denies_per_min")),
        "denies_per_match": round1(weighted_matches("denies_per_match")),
        "accuracy": round1(acc),
        "crit_shot_rate": round1(crit),
        "time_played_s": total_time_s
    })
}

fn hero_row_to_summary(row: &Value, heroes: &HashMap<u32, Value>) -> Value {
    let hid = val_u32(row, "hero_id");
    let hmeta = heroes.get(&hid);
    let hero_name = hmeta
        .and_then(|v| v.get("name"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| format!("Hero {hid}"));
    let hero_icon = hmeta.and_then(|v| v.get("icon")).cloned().unwrap_or(Value::Null);

    let mp = val_i64(row, "matches_played").max(1) as f64;
    let wins = val_i64(row, "wins");
    let kills = val_i64(row, "kills");
    let deaths = val_i64(row, "deaths");
    let assists = val_i64(row, "assists");
    let raw_acc = val_f64(row, "accuracy");
    let raw_crit = val_f64(row, "crit_shot_rate");

    json!({
        "hero_id": hid,
        "hero_name": hero_name,
        "hero_icon": hero_icon,
        "matches_played": val_i64(row, "matches_played"),
        "wins": wins,
        "win_rate": round1(100.0 * (wins as f64) / mp),
        "kda": round2(((kills + assists) as f64) / (deaths.max(1) as f64)),
        "kills_per_match": round1((kills as f64) / mp),
        "deaths_per_match": round1((deaths as f64) / mp),
        "assists_per_match": round1((assists as f64) / mp),
        "networth_per_min": round1(val_f64(row, "networth_per_min")),
        "damage_per_min": round1(val_f64(row, "damage_per_min")),
        "obj_damage_per_min": round1(val_f64(row, "obj_damage_per_min")),
        "last_hits_per_min": round2(val_f64(row, "last_hits_per_min")),
        "denies_per_match": round1(val_f64(row, "denies_per_match")),
        "accuracy": round1(if raw_acc <= 1.0 { raw_acc * 100.0 } else { raw_acc }),
        "crit_shot_rate": round1(if raw_crit <= 1.0 { raw_crit * 100.0 } else { raw_crit }),
        "last_played": val_i64(row, "last_played"),
    })
}

fn compute_match_stats(matches: &[&Value]) -> Value {
    if matches.is_empty() {
        return json!({
            "matches": 0, "wins": 0, "losses": 0, "win_rate": 0.0,
            "avg_kills": 0.0, "avg_deaths": 0.0, "avg_assists": 0.0, "kda": 0.0,
            "avg_souls_per_min": 0.0, "avg_net_worth": 0,
            "avg_last_hits_per_10m": 0.0, "avg_denies_per_10m": 0.0,
            "avg_duration_min": 0.0, "ranked_delta_net": 0,
            "streak_type": Value::Null, "streak_count": 0
        });
    }

    let mut wins = 0i64;
    let mut kills = 0i64;
    let mut deaths = 0i64;
    let mut assists = 0i64;
    let mut total_spm = 0.0;
    let mut total_nw = 0i64;
    let mut total_lh10 = 0.0;
    let mut total_den10 = 0.0;
    let mut total_dur_s = 0i64;
    let mut ranked_delta_net = 0i64;

    for m in matches {
        if is_match_win(m) {
            wins += 1;
        }
        kills += val_i64(m, "player_kills");
        deaths += val_i64(m, "player_deaths");
        assists += val_i64(m, "player_assists");
        let dur_s = val_i64(m, "match_duration_s").max(60);
        let dur_m = (dur_s as f64) / 60.0;
        let nw = val_i64(m, "net_worth");
        total_nw += nw;
        total_spm += (nw as f64) / dur_m;
        total_lh10 += (val_i64(m, "last_hits") as f64) / (dur_m / 10.0);
        total_den10 += (val_i64(m, "denies") as f64) / (dur_m / 10.0);
        total_dur_s += dur_s;
        if let Some(delta) = m.get("ranked_delta").and_then(|v| v.as_i64()) {
            ranked_delta_net += delta;
        }
    }

    let mut ordered: Vec<&Value> = matches.to_vec();
    ordered.sort_by_key(|m| std::cmp::Reverse(val_i64(m, "start_time")));
    let first_win = is_match_win(ordered[0]);
    let mut streak = 0i64;
    for m in &ordered {
        if is_match_win(m) == first_win {
            streak += 1;
        } else {
            break;
        }
    }

    let n = matches.len() as f64;
    json!({
        "matches": matches.len(),
        "wins": wins,
        "losses": (matches.len() as i64) - wins,
        "win_rate": round1(100.0 * (wins as f64) / n),
        "avg_kills": round1((kills as f64) / n),
        "avg_deaths": round1((deaths as f64) / n),
        "avg_assists": round1((assists as f64) / n),
        "kda": round2(((kills + assists) as f64) / (deaths.max(1) as f64)),
        "avg_souls_per_min": round1(total_spm / n),
        "avg_net_worth": ((total_nw as f64) / n).round() as i64,
        "avg_last_hits_per_10m": round1(total_lh10 / n),
        "avg_denies_per_10m": round1(total_den10 / n),
        "avg_duration_min": round1(((total_dur_s as f64) / n) / 60.0),
        "ranked_delta_net": ranked_delta_net,
        "streak_type": if first_win { "W" } else { "L" },
        "streak_count": streak
    })
}

/// Resolve a player's rank & rating (SR / MMR):
///   1. Official Valve Beta Season 2 ranked badge + exact `player_rank_final_flat_progress` SR & delta.
///   2. Valve's `last_team_avg_badge` from recent Steam profile snapshot.
///   3. Calibrated Estimated MMR (`~Tier · Est.`) from 60-day performance stats when unranked in Season 2.
fn resolve_player_rank(
    rk: Option<&Value>,
    prof: Option<&Value>,
    overall: Option<&Value>,
    ranks_map: &HashMap<u32, Value>,
) -> DecodedRank {
    let official_badge = rk.map(|r| val_u32(r, "badge")).unwrap_or(0);
    if official_badge > 0 {
        let mut d = decode_badge(official_badge, Some(ranks_map));
        if let Some(lm) = rk.and_then(|r| r.get("last_match")) {
            let final_sr = val_i64(lm, "player_rank_final_flat_progress");
            if final_sr > 0 {
                d.rating = Some(final_sr);
            }
            if let Some(delta) = lm
                .get("player_rank_desired_progress_change")
                .and_then(|v| v.as_i64())
            {
                d.rating_delta = Some(delta);
            }
        }
        d.is_estimated = false;
        d.rating_source = "official".to_string();
        return d;
    }

    let lobby_badge = prof.map(|p| val_u32(p, "last_team_avg_badge")).unwrap_or(0);
    if lobby_badge > 0 {
        let mut d = decode_badge(lobby_badge, Some(ranks_map));
        d.label = format!("~{} (Lobby)", d.label);
        d.is_estimated = true;
        d.rating_source = "lobby_avg".to_string();
        return d;
    }

    if let Some(ov) = overall {
        if let Some(est) = estimate_rank_from_stats(ov, Some(ranks_map)) {
            return est;
        }
    }

    decode_badge(0, Some(ranks_map))
}

/// Build a data-backed post-match coaching report for a single player inside a finished match.
fn build_match_coach_report(
    player: &Value,
    all_players: &[Value],
    team_totals: &Value,
    enemy_totals: &Value,
    timeline: &[Value],
    duration_s: i64,
    won: bool,
    ranks_map: &HashMap<u32, Value>,
) -> Value {
    let dur_m = (duration_s.max(60) as f64) / 60.0;
    let perf = player.get("performance").cloned().unwrap_or(Value::Null);
    let current_score = val_i64(&perf, "score");
    let kills = val_i64(player, "kills");
    let deaths = val_i64(player, "deaths");
    let assists = val_i64(player, "assists");
    let net_worth = val_i64(player, "net_worth");
    let spm = val_f64(player, "souls_per_min");
    let dpm = val_f64(player, "damage_per_min");
    let odpm = (val_i64(player, "boss_damage") as f64) / dur_m;
    let player_dmg = val_i64(player, "player_damage");
    let boss_dmg = val_i64(player, "boss_damage");
    let healing = val_i64(player, "healing");
    let denies = val_i64(player, "denies");
    let kda = val_f64(player, "kda");

    let team_kills = val_i64(team_totals, "kills").max(1);
    let team_dmg = val_i64(team_totals, "player_damage").max(1);
    let team_obj = val_i64(team_totals, "boss_damage").max(1);
    let kp_pct = round1((100.0 * ((kills + assists) as f64) / (team_kills as f64)).min(100.0));
    let dmg_share_pct = round1(100.0 * (player_dmg as f64) / (team_dmg as f64));
    let obj_share_pct = round1(100.0 * (boss_dmg as f64) / (team_obj as f64));

    let sb = player.get("souls_breakdown");
    let death_loss = sb.map(|s| val_i64(s, "death_loss")).unwrap_or(0);
    let creep_kills = sb.map(|s| val_i64(s, "creep_kills")).unwrap_or_else(|| val_i64(player, "last_hits"));
    let possible_creeps = sb.map(|s| val_i64(s, "possible_creeps")).unwrap_or(0);
    let neutral_kills = sb.map(|s| val_i64(s, "neutral_kills")).unwrap_or(0);
    let lane_eff_pct = if possible_creeps > 0 {
        Some(round1(100.0 * (creep_kills as f64) / (possible_creeps as f64)))
    } else {
        None
    };

    let cx = player.get("combat_extras");
    let dmg_taken = cx.map(|c| val_i64(c, "damage_taken")).unwrap_or_else(|| val_i64(player, "damage_taken"));
    let dmg_mitigated = cx.map(|c| val_i64(c, "damage_mitigated")).unwrap_or(0);
    let heal_prevented = cx.map(|c| val_i64(c, "heal_prevented")).unwrap_or(0);
    let cc_seconds = player
        .pointer("/damage_breakdown/cc_seconds")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);

    // Phase-by-phase analysis (Early 0-10m, Mid 10-25m, Late 25m+)
    let nw_series = player.get("nw_series").and_then(|v| v.as_array());
    let avg_by_min: HashMap<i64, i64> = timeline
        .iter()
        .map(|t| (val_i64(t, "minute"), val_i64(t, "lobby_avg_nw")))
        .collect();
    let sample_at = |target_min: i64| -> Option<(i64, i64, i64)> {
        let arr = nw_series?;
        let best = arr
            .iter()
            .min_by_key(|p| (val_i64(p, "minute") - target_min).abs())?;
        let min = val_i64(best, "minute");
        let nw = val_i64(best, "net_worth");
        let avg = avg_by_min.get(&min).copied().unwrap_or(nw);
        Some((min, nw, nw - avg))
    };

    let deaths_arr = player.get("death_log").and_then(|v| v.as_array());
    let mut early_deaths = 0i64;
    let mut mid_deaths = 0i64;
    let mut late_deaths = 0i64;
    let mut total_dead_s = 0i64;
    let mut ttk_sum = 0.0;
    let mut ttk_cnt = 0i64;
    let mut killer_counts: HashMap<String, (i64, f64)> = HashMap::new();
    if let Some(dlog) = deaths_arr {
        for d in dlog {
            let t = val_i64(d, "game_time_s");
            if t < 600 {
                early_deaths += 1;
            } else if t < 1500 {
                mid_deaths += 1;
            } else {
                late_deaths += 1;
            }
            total_dead_s += val_i64(d, "death_duration_s");
            let ttk = val_f64(d, "time_to_kill_s");
            if ttk > 0.0 {
                ttk_sum += ttk;
                ttk_cnt += 1;
            }
            let kh = d
                .get("killer_hero")
                .and_then(|v| v.as_str())
                .unwrap_or("Enemy")
                .to_string();
            let entry = killer_counts.entry(kh).or_insert((0, 0.0));
            entry.0 += 1;
            entry.1 += ttk;
        }
    }
    let avg_ttk = if ttk_cnt > 0 { round1(ttk_sum / ttk_cnt as f64) } else { 0.0 };
    let nemesis = killer_counts
        .into_iter()
        .max_by_key(|(_, (cnt, _))| *cnt)
        .filter(|(_, (cnt, _))| *cnt >= 2)
        .map(|(hero, (cnt, tsum))| json!({ "hero": hero, "count": cnt, "avg_ttk": round1(tsum / cnt as f64) }));

    // Build 3 Phase Cards
    let early_sample = sample_at(9);
    let mid_sample = sample_at(21);
    let end_avg_nw = all_players.iter().map(|p| val_i64(p, "net_worth")).sum::<i64>()
        / (all_players.len().max(1) as i64);
    let end_diff = net_worth - end_avg_nw;

    let make_phase = |name: &str, window: &str, diff: i64, ph_deaths: i64, note: String| -> Value {
        let (verdict, tone) = if diff >= 700 && ph_deaths <= 1 {
            ("Strong", "good")
        } else if diff <= -1000 || ph_deaths >= 3 {
            ("Needs Work", "danger")
        } else {
            ("Even", "amber")
        };
        json!({
            "phase": name,
            "window": window,
            "verdict": verdict,
            "tone": tone,
            "soul_diff_vs_lobby": diff,
            "deaths": ph_deaths,
            "summary": note,
        })
    };

    let early_diff = early_sample.map(|(_, _, df)| df).unwrap_or(0);
    let early_note = format!(
        "{} vs lobby avg at ~{}m · {} lane death(s){}.",
        if early_diff >= 0 { format!("+{:.1}k", early_diff as f64 / 1000.0) } else { format!("{:.1}k", early_diff as f64 / 1000.0) },
        early_sample.map(|(m, _, _)| m).unwrap_or(9),
        early_deaths,
        lane_eff_pct.map(|e| format!(" · {e}% wave CS efficiency")).unwrap_or_default()
    );
    let mid_diff = mid_sample.map(|(_, _, df)| df).unwrap_or(end_diff);
    let mid_note = format!(
        "{} vs lobby avg around {}m · {} mid-game death(s) · {} neutral camps cleared.",
        if mid_diff >= 0 { format!("+{:.1}k", mid_diff as f64 / 1000.0) } else { format!("{:.1}k", mid_diff as f64 / 1000.0) },
        mid_sample.map(|(m, _, _)| m).unwrap_or(20),
        mid_deaths,
        neutral_kills
    );
    let late_note = if duration_s >= 1500 {
        format!(
            "Finished {} vs lobby avg · {} late-game death(s) · {}m {}s total dead time.",
            if end_diff >= 0 { format!("+{:.1}k", end_diff as f64 / 1000.0) } else { format!("{:.1}k", end_diff as f64 / 1000.0) },
            late_deaths,
            total_dead_s / 60,
            total_dead_s % 60
        )
    } else {
        format!(
            "Match ended before 25m ({:.0}m) · finished {} vs lobby avg.",
            dur_m,
            if end_diff >= 0 { format!("+{:.1}k", end_diff as f64 / 1000.0) } else { format!("{:.1}k", end_diff as f64 / 1000.0) }
        )
    };
    let phases = vec![
        make_phase("Early Laning", "0 – 10m", early_diff, early_deaths, early_note),
        make_phase("Mid Game", "10 – 25m", mid_diff, mid_deaths, mid_note),
        make_phase("Late Game", "25m+", end_diff, late_deaths, late_note),
    ];

    // Priority Action Items ranked by impact
    let mut improvements: Vec<Value> = Vec::new();
    let mut potential_gain = 0i64;

    if deaths >= 7 || late_deaths >= 2 {
        let gain = ((deaths - 5).max(2) * 2).min(12);
        potential_gain += gain;
        let ttk_hint = if avg_ttk > 0.0 && avg_ttk < 6.5 {
            format!(" Your average Time-to-Kill was only {avg_ttk}s (getting bursted fast) — buy an early defensive item (Barrier / Debuff Remover / Warp Stone) and track enemy engage cooldowns.")
        } else if avg_ttk >= 12.0 {
            format!(" Your average Time-to-Kill was {avg_ttk}s (long drawn-out fights) — keep 1–2 stamina bars reserved to disengage before enemy rotations arrive.")
        } else {
            String::new()
        };
        let nem_hint = nemesis
            .as_ref()
            .map(|n| {
                format!(
                    " {} killed you {} times (avg {}s TTK).",
                    n["hero"].as_str().unwrap_or("Enemy"),
                    n["count"].as_i64().unwrap_or(2),
                    n["avg_ttk"].as_f64().unwrap_or(0.0)
                )
            })
            .unwrap_or_default();
        improvements.push(json!({
            "priority": "High",
            "tone": "danger",
            "est_pts": gain,
            "title": format!("Cut down deaths ({deaths} total · {}m {}s off the map)", total_dead_s / 60, total_dead_s % 60),
            "detail": format!(
                "You had {late_deaths} late-game death(s) after 25m when respawn timers swing Walkers and Mid-Boss.{nem_hint}{ttk_hint}"
            ),
        }));
    }

    if death_loss >= 1200 {
        let gain = if death_loss >= 2500 { 6 } else { 4 };
        potential_gain += gain;
        improvements.push(json!({
            "priority": if death_loss >= 2500 { "High" } else { "Medium" },
            "tone": "warn",
            "est_pts": gain,
            "title": format!("Protect unsecured souls ({} souls dropped on death)", death_loss),
            "detail": "You carried large bags of unsecured souls (from jungle camps / crates / urn) into risky fights. Spend at secret shops or wait for souls to secure before contesting skirmishes.",
        }));
    }

    if odpm < 135.0 {
        let gain = if odpm < 80.0 { 7 } else { 4 };
        potential_gain += gain;
        improvements.push(json!({
            "priority": if odpm < 80.0 { "High" } else { "Medium" },
            "tone": "warn",
            "est_pts": gain,
            "title": format!("Increase objective pressure ({:.0} obj dmg/min · {}% of team)", odpm, obj_share_pct),
            "detail": format!(
                "You dealt {} total objective damage (ranked target is 140+/min). After winning a pick or teamfight, immediately shove waves into Guardians/Walkers instead of backing to farm neutrals.",
                boss_dmg
            ),
        }));
    }

    if spm < 1080.0 || end_diff < -1500 {
        let gain = 6;
        potential_gain += gain;
        let cs_hint = lane_eff_pct
            .filter(|&e| e < 55.0)
            .map(|e| format!(" You secured {e}% of possible lane creeps ({creep_kills}/{possible_creeps}) — catch side waves before rotating."))
            .unwrap_or_default();
        improvements.push(json!({
            "priority": "High",
            "tone": "warn",
            "est_pts": gain,
            "title": format!("Boost soul economy ({:.0}/min vs {:.0}/min lobby avg)", spm, (end_avg_nw as f64) / dur_m),
            "detail": format!(
                "You finished {} souls {} the lobby average. Weave medium/hard neutral camps and break golden statues between waves.{cs_hint}",
                end_diff.abs(),
                if end_diff < 0 { "behind" } else { "near" }
            ),
        }));
    }

    // Counter-building check: enemy healing vs your anti-heal
    let enemy_healing = val_i64(enemy_totals, "healing");
    if enemy_healing >= 45_000 && heal_prevented < 600 {
        let gain = 3;
        potential_gain += gain;
        improvements.push(json!({
            "priority": "Medium",
            "tone": "amber",
            "est_pts": gain,
            "title": format!("Build Anti-Heal vs heavy enemy sustain ({:.1}k enemy healing)", enemy_healing as f64 / 1000.0),
            "detail": format!(
                "The enemy team healed {:.1}k total, while your build only prevented {} healing. Picking up Healbane, Toxic Bullets, or Decay earlier would swing extended fights.",
                enemy_healing as f64 / 1000.0,
                heal_prevented
            ),
        }));
    }

    // Counter-building check: high incoming damage with low mitigation
    if dmg_taken >= 26_000 && (dmg_mitigated as f64) / (dmg_taken.max(1) as f64) < 0.25 {
        let gain = 3;
        potential_gain += gain;
        improvements.push(json!({
            "priority": "Medium",
            "tone": "amber",
            "est_pts": gain,
            "title": format!("Add resistances ({:.1}k dmg taken, only {:.0}% mitigated)", dmg_taken as f64 / 1000.0, 100.0 * dmg_mitigated as f64 / dmg_taken.max(1) as f64),
            "detail": "You absorbed heavy hero damage with low mitigation. A single T2/T3 Spirit Armor, Bullet Armor, or Barrier item greatly boosts survivability and KDA.",
        }));
    }

    if denies < 3 {
        let gain = 3;
        potential_gain += gain;
        improvements.push(json!({
            "priority": "Low",
            "tone": "muted",
            "est_pts": gain,
            "title": format!("Contest more soul orbs ({denies} denies)"),
            "detail": "Pre-aim soul pop arcs on low-HP enemy troopers during minutes 0–8 to deny enemy lane gold and accelerate your first 3,000-soul power spike.",
        }));
    }

    if dpm < 720.0 && kp_pct < 50.0 {
        let gain = 5;
        potential_gain += gain;
        improvements.push(json!({
            "priority": "Medium",
            "tone": "warn",
            "est_pts": gain,
            "title": format!("Join more mid-game skirmishes ({kp_pct}% Kill Participation · {:.0} dmg/m)", dpm),
            "detail": "Your fight presence trailed the team pace. Watch sidelane zip-lines and collapse when enemies overextend past mid river.",
        }));
    }

    improvements.truncate(5);

    // Strengths to Repeat
    let mut strengths: Vec<Value> = Vec::new();
    let rank_in_lobby = |field: &str| -> usize {
        let mut vals: Vec<(u32, f64)> = all_players
            .iter()
            .map(|p| (val_u32(p, "account_id"), val_f64(p, field)))
            .collect();
        vals.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let aid = val_u32(player, "account_id");
        vals.iter().position(|(id, _)| *id == aid).map(|i| i + 1).unwrap_or(12)
    };
    let dmg_rk = rank_in_lobby("player_damage");
    let nw_rk = rank_in_lobby("net_worth");
    let obj_rk = rank_in_lobby("boss_damage");

    if dmg_rk <= 2 {
        strengths.push(json!({ "label": format!("#{dmg_rk} Hero Damage in Lobby"), "detail": format!("{:.1}k dmg ({dmg_share_pct}% of team)", player_dmg as f64 / 1000.0) }));
    }
    if nw_rk <= 2 {
        strengths.push(json!({ "label": format!("#{nw_rk} Souls in Lobby"), "detail": format!("{:.1}k net worth ({:.0}/min)", net_worth as f64 / 1000.0, spm) }));
    }
    if obj_rk <= 2 && boss_dmg >= 5000 {
        strengths.push(json!({ "label": format!("#{obj_rk} Objective Damage"), "detail": format!("{:.1}k boss/structure dmg ({obj_share_pct}% of team)", boss_dmg as f64 / 1000.0) }));
    }
    if kp_pct >= 62.0 {
        strengths.push(json!({ "label": format!("High Kill Participation ({kp_pct}%)"), "detail": format!("Involved in {} of {} team kills ({kills}K / {assists}A)", kills + assists, team_kills) }));
    }
    if early_deaths == 0 {
        strengths.push(json!({ "label": "Clean Laning Phase (0 early deaths)", "detail": "Stayed alive through minutes 0–10 without giving up lane momentum." }));
    }
    if cc_seconds >= 45.0 {
        strengths.push(json!({ "label": format!("Strong Crowd Control ({cc_seconds}s)"), "detail": "Created major teamfight disruption and pick setups." }));
    }
    if healing >= 10_000 {
        strengths.push(json!({ "label": format!("High Sustain ({:.1}k Healing)", healing as f64 / 1000.0), "detail": "Stayed healthy in fights and extended map presence." }));
    }
    if kda >= 4.0 {
        strengths.push(json!({ "label": format!("Elite Efficiency ({kda} KDA)"), "detail": format!("High impact per life ({kills}/{deaths}/{assists}).") }));
    }

    // Match-level Equivalent MMR estimate for this single performance
    let match_sr = (12_000.0 + ((current_score as f64 - 45.0) * 950.0))
        .clamp(4_500.0, 66_000.0)
        .round() as i64;
    let match_rank = decode_badge(sr_to_badge(match_sr), Some(ranks_map));

    let potential_score = (current_score + potential_gain.min(22)).min(99);
    let potential_grade = match potential_score {
        90..=100 => "S+",
        82..=89 => "S",
        72..=81 => "A",
        60..=71 => "B",
        46..=59 => "C",
        _ => "D",
    };

    let headline = if improvements.is_empty() {
        format!(
            "Complete performance ({}/100) — you played at a ~{} ({} MMR) level across economy, fights, and objectives.",
            current_score, match_rank.label, match_sr
        )
    } else {
        let top_fix = improvements[0]["title"].as_str().unwrap_or("clean up key leaks");
        let top_str = strengths
            .first()
            .and_then(|s| s.get("label"))
            .and_then(|v| v.as_str());
        match top_str {
            Some(st) => format!(
                "{} {} — biggest lever to raise your rating is to {}.",
                if won { "Victory with" } else { "Loss despite" },
                st,
                top_fix.to_lowercase()
            ),
            None => format!(
                "{} ({}/100) — fixing {} can push this performance toward {} ({}/100).",
                if won { "Match won" } else { "Tough match" },
                current_score,
                top_fix.to_lowercase(),
                potential_grade,
                potential_score
            ),
        }
    };

    json!({
        "headline": headline,
        "current_score": current_score,
        "potential_score": potential_score,
        "potential_grade": potential_grade,
        "match_performance_mmr": match_sr,
        "match_performance_rank": match_rank.label,
        "match_performance_color": match_rank.color,
        "kp_pct": kp_pct,
        "dmg_share_pct": dmg_share_pct,
        "obj_share_pct": obj_share_pct,
        "total_dead_s": total_dead_s,
        "avg_ttk_s": avg_ttk,
        "nemesis": nemesis,
        "phases": phases,
        "improvements": improvements,
        "strengths": strengths,
    })
}

fn scout_tags(hero_row: Option<&Value>, overall: &Value) -> Vec<Value> {
    let mut tags = Vec::new();
    if let Some(hr) = hero_row {
        let mp = val_i64(hr, "matches_played");
        let wr = 100.0 * (val_i64(hr, "wins") as f64) / (mp.max(1) as f64);
        if mp >= 15 && wr >= 56.0 {
            tags.push(json!({ "label": "Hero Main", "tone": "danger" }));
        } else if mp >= 25 {
            tags.push(json!({ "label": format!("{mp}g Specialist"), "tone": "warn" }));
        } else if mp <= 2 {
            tags.push(json!({ "label": "New on Hero", "tone": "good" }));
        }
    } else {
        tags.push(json!({ "label": "New on Hero", "tone": "good" }));
    }

    if val_i64(overall, "matches_played") >= 10 {
        let wr = val_f64(overall, "win_rate");
        if wr >= 56.0 {
            tags.push(json!({ "label": "Hot WR", "tone": "danger" }));
        } else if wr <= 44.0 {
            tags.push(json!({ "label": "Slumping", "tone": "good" }));
        }
        if val_f64(overall, "networth_per_min") >= 1150.0 {
            tags.push(json!({ "label": "Fast Farmer", "tone": "warn" }));
        }
        if val_f64(overall, "obj_damage_per_min") >= 300.0 {
            tags.push(json!({ "label": "Obj Threat", "tone": "warn" }));
        }
        if val_f64(overall, "deaths_per_match") >= 8.0 {
            tags.push(json!({ "label": "Punishable", "tone": "good" }));
        }
        if val_f64(overall, "kda") >= 3.5 {
            tags.push(json!({ "label": "High KDA", "tone": "danger" }));
        }
    }
    tags.truncate(3);
    tags
}

pub struct AnalyticsService {
    db: Arc<TrackerDB>,
    api: Arc<DeadlockApiClient>,
}

impl AnalyticsService {
    pub fn new(db: Arc<TrackerDB>, api: Arc<DeadlockApiClient>) -> Self {
        Self { db, api }
    }

    // -- 1. Live Match Scouting -------------------------------------------

    pub async fn build_featured_live_matches(&self) -> Result<Value, ApiError> {
        let active = self.api.get_active_matches(None, false).await?;
        let now_s = now_unix_f64() as i64;
        let matches: Vec<Value> = active
            .iter()
            .take(8)
            .map(|m| {
                let first_id = m
                    .get("players")
                    .and_then(|v| v.as_array())
                    .and_then(|arr| {
                        arr.iter()
                            .find_map(|p| p.get("account_id").and_then(|id| id.as_u64()))
                    });
                let start_ts = val_i64(m, "start_time");
                let raw_dur = val_i64(m, "duration_s");
                let elapsed = if raw_dur > 0 {
                    raw_dur
                } else if start_ts > 0 {
                    (now_s - start_ts).max(0)
                } else {
                    0
                };
                let raw_gm = m
                    .get("game_mode_parsed")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let game_mode = if raw_gm.contains("StreetBrawl") {
                    "Street Brawl"
                } else if raw_gm.contains("Normal") {
                    "Standard"
                } else {
                    "Live"
                };
                json!({
                    "match_id": m.get("match_id"),
                    "duration_s": elapsed,
                    "spectators": val_i64(m, "spectators"),
                    "match_score": val_i64(m, "match_score"),
                    "region": m.get("region_mode_parsed").or_else(|| m.get("region_mode")),
                    "game_mode": game_mode,
                    "sample_account_id": first_id,
                })
            })
            .collect();
        Ok(json!({ "matches": matches }))
    }

    /// Enrich an arbitrary list of account IDs (from local `console.log` `status` or pasted lobby text)
    /// into ranked, threat-scored player cards.
    async fn enrich_roster_players(
        &self,
        player_ids: &[u32],
        self_account_id: u32,
        heroes_map: &HashMap<u32, Value>,
        ranks_map: &HashMap<u32, Value>,
    ) -> Result<Vec<Value>, ApiError> {
        if player_ids.is_empty() {
            return Ok(Vec::new());
        }
        let sixty_days_ago = (now_unix_f64() as i64) - 60 * 86400;
        let (profiles, player_ranks, hero_stats_rows) = tokio::try_join!(
            self.api.get_steam_profiles(player_ids),
            self.api.get_player_ranks(player_ids, false),
            self.api.get_player_hero_stats(player_ids, None, Some(sixty_days_ago)),
        )?;

        let mut stats_by_acct: HashMap<u32, Vec<&Value>> = HashMap::new();
        for row in &hero_stats_rows {
            stats_by_acct.entry(val_u32(row, "account_id")).or_default().push(row);
        }

        let mut out = Vec::new();
        for &aid in player_ids {
            let prof = profiles.get(&aid);
            let rk = player_ranks.get(&aid);
            let mut acct_rows = stats_by_acct.get(&aid).cloned().unwrap_or_default();
            acct_rows.sort_by_key(|r| std::cmp::Reverse(val_i64(r, "matches_played")));
            let overall = aggregate_hero_stats_rows(&acct_rows);
            let rank_decoded = resolve_player_rank(rk, prof, Some(&overall), ranks_map);
            let top_hero_row = acct_rows.first().copied();
            let top_hero = top_hero_row.map(|r| hero_row_to_summary(r, heroes_map));
            let tags = scout_tags(top_hero_row, &overall);

            let mut threat = 50.0;
            if val_i64(&overall, "matches_played") >= 5 {
                threat += (val_f64(&overall, "win_rate") - 50.0) * 1.4;
                threat += (val_f64(&overall, "kda") - 2.2) * 5.0;
            }
            let threat_score = threat.clamp(10.0, 99.0).round() as i64;

            let hero_icon = top_hero.as_ref().and_then(|h| h.get("hero_icon")).cloned().unwrap_or(Value::Null);
            let hero_name = top_hero
                .as_ref()
                .and_then(|h| h.get("hero_name"))
                .and_then(|v| v.as_str())
                .unwrap_or("Main Unknown")
                .to_string();

            out.push(json!({
                "account_id": aid,
                "is_self": aid == self_account_id,
                "hero_known": false,
                "personaname": prof.and_then(|p| p.get("personaname")).and_then(|v| v.as_str()).map(str::to_string).unwrap_or_else(|| format!("Player {aid}")),
                "avatar": prof.and_then(|p| p.get("avatarmedium").or_else(|| p.get("avatar"))).cloned().unwrap_or(Value::Null),
                "hero_name": format!("Most played: {hero_name}"),
                "hero_icon": hero_icon,
                "rank": rank_decoded,
                "overall": overall,
                "current_hero": top_hero,
                "tags": tags,
                "threat_score": threat_score,
            }));
        }

        out.sort_by(|a, b| {
            let sa = a.get("is_self").and_then(|v| v.as_bool()).unwrap_or(false);
            let sb = b.get("is_self").and_then(|v| v.as_bool()).unwrap_or(false);
            sb.cmp(&sa).then_with(|| val_i64(b, "threat_score").cmp(&val_i64(a, "threat_score")))
        });
        Ok(out)
    }

    /// Group enriched player cards into side-by-side `(ally_team, enemy_team, top_threat)`.
    /// `team_map` maps `account_id -> team_idx (0 or 1)`. Any player not in `team_map` is split
    /// cleanly across teams by position.
    fn split_into_teams(
        players: &[Value],
        team_map: &HashMap<u32, usize>,
        self_account_id: u32,
        self_team_hint: Option<usize>,
        ranks_map: &HashMap<u32, Value>,
    ) -> (Value, Value, Option<Value>) {
        let mut teams: [Vec<Value>; 2] = [Vec::new(), Vec::new()];
        let half = (players.len() + 1) / 2;
        let mut my_team = self_team_hint.unwrap_or(0);

        for (idx, p) in players.iter().enumerate() {
            let aid = val_u32(p, "account_id");
            let t = team_map
                .get(&aid)
                .copied()
                .unwrap_or(if idx < half { 0 } else { 1 })
                .min(1);
            if aid == self_account_id && self_account_id > 0 {
                my_team = t;
            }
            teams[t].push(p.clone());
        }

        let summarize = |team_idx: usize| -> Value {
            let mut members = teams[team_idx].clone();
            let ranked: Vec<u32> = members
                .iter()
                .filter(|pl| {
                    pl.get("is_bot").and_then(|v| v.as_bool()) != Some(true)
                        && pl.get("is_unmatched").and_then(|v| v.as_bool()) != Some(true)
                })
                .filter_map(|pl| pl.pointer("/rank/badge").and_then(|b| b.as_u64()).map(|b| b as u32))
                .filter(|&b| b > 0)
                .collect();
            let avg_badge = if ranked.is_empty() {
                0
            } else {
                (ranked.iter().map(|&b| b as f64).sum::<f64>() / ranked.len() as f64).round() as u32
            };
            let wrs: Vec<f64> = members
                .iter()
                .filter(|pl| {
                    pl.get("is_bot").and_then(|v| v.as_bool()) != Some(true)
                        && pl.get("is_unmatched").and_then(|v| v.as_bool()) != Some(true)
                })
                .filter(|pl| pl.pointer("/overall/matches_played").and_then(|v| v.as_i64()).unwrap_or(0) >= 5)
                .filter_map(|pl| pl.pointer("/overall/win_rate").and_then(|v| v.as_f64()))
                .collect();
            let avg_wr = if wrs.is_empty() {
                50.0
            } else {
                round1(wrs.iter().sum::<f64>() / wrs.len() as f64)
            };
            members.sort_by(|a, b| {
                let sa = a.get("is_self").and_then(|v| v.as_bool()).unwrap_or(false);
                let sb = b.get("is_self").and_then(|v| v.as_bool()).unwrap_or(false);
                let ba = a.get("is_bot").and_then(|v| v.as_bool()).unwrap_or(false);
                let bb = b.get("is_bot").and_then(|v| v.as_bool()).unwrap_or(false);
                sb.cmp(&sa)
                    .then_with(|| ba.cmp(&bb))
                    .then_with(|| val_i64(b, "threat_score").cmp(&val_i64(a, "threat_score")))
            });
            json!({
                "team": team_idx,
                "name": if team_idx == 0 { "Hidden King" } else { "Archmother" },
                "is_ally": team_idx == my_team,
                "net_worth": 0,
                "avg_rank": decode_badge(avg_badge, Some(ranks_map)),
                "avg_win_rate": avg_wr,
                "players": members,
            })
        };

        let enemy_team_idx = 1 - my_team;
        let top_threat = teams[enemy_team_idx]
            .iter()
            .filter(|p| {
                p.get("is_bot").and_then(|v| v.as_bool()) != Some(true)
                    && p.get("is_unmatched").and_then(|v| v.as_bool()) != Some(true)
            })
            .max_by_key(|p| val_i64(p, "threat_score"))
            .map(|t| {
                json!({
                    "personaname": t.get("personaname"),
                    "hero_name": t.get("hero_name"),
                    "threat_score": val_i64(t, "threat_score"),
                    "win_rate": t.pointer("/overall/win_rate").and_then(|v| v.as_f64()).unwrap_or(50.0),
                })
            });

        (summarize(my_team), summarize(enemy_team_idx), top_threat)
    }

    fn make_bot_player_card(sp: &StatusPlayer, ranks_map: &HashMap<u32, Value>) -> Value {
        let synthetic_id = 900_000_000u32 + sp.slot;
        json!({
            "account_id": synthetic_id,
            "is_self": false,
            "is_bot": true,
            "slot": sp.slot,
            "personaname": format!("{} [BOT]", sp.name),
            "avatar": Value::Null,
            "hero_name": "AI Bot",
            "hero_icon": Value::Null,
            "rank": decode_badge(0, Some(ranks_map)),
            "overall": {
                "matches_played": 0, "wins": 0, "win_rate": 0.0, "kda": 0.0,
                "networth_per_min": 0.0, "deaths_per_match": 0.0
            },
            "current_hero": Value::Null,
            "tags": [{ "label": "BOT", "tone": "warn" }],
            "threat_score": 0,
        })
    }

    fn make_unmatched_player_card(slot: u32, name: &str, ranks_map: &HashMap<u32, Value>) -> Value {
        let synthetic_id = 800_000_000u32 + slot;
        json!({
            "account_id": synthetic_id,
            "is_self": false,
            "is_bot": false,
            "is_unmatched": true,
            "hero_known": false,
            "slot": slot,
            "personaname": name,
            "avatar": Value::Null,
            "hero_name": "Profile not indexed",
            "hero_icon": Value::Null,
            "rank": decode_badge(0, Some(ranks_map)),
            "overall": {
                "matches_played": 0, "wins": 0, "win_rate": 0.0, "kda": 0.0,
                "networth_per_min": 0.0, "deaths_per_match": 0.0
            },
            "current_hero": Value::Null,
            "tags": [{ "label": "Name Unindexed", "tone": "muted" }],
            "threat_score": 0,
        })
    }

    async fn resolve_status_players(
        &self,
        status_players: &[StatusPlayer],
        self_account_id: u32,
        self_slot: Option<u32>,
        ranks_map: &HashMap<u32, Value>,
    ) -> (Vec<u32>, HashMap<u32, usize>, Vec<(usize, Value)>, Vec<Value>) {
        let mut human_pairs: Vec<(u32, String)> = Vec::new();
        let mut extra_cards: Vec<(usize, Value)> = Vec::new();
        let mut server_bots: Vec<Value> = Vec::new();

        for sp in status_players {
            if sp.is_bot {
                if sp.slot < 12 {
                    let team_idx = if sp.slot < 6 { 0 } else { 1 };
                    extra_cards.push((team_idx, Self::make_bot_player_card(sp, ranks_map)));
                } else {
                    let role = if sp.name.eq_ignore_ascii_case("DemoRecorder") {
                        "Valve Replay Recorder (not a player)"
                    } else {
                        "Server / Spectator Bot"
                    };
                    server_bots.push(json!({
                        "slot": sp.slot,
                        "name": format!("{} [BOT]", sp.name),
                        "raw_name": sp.name,
                        "role": role,
                    }));
                }
            } else {
                human_pairs.push((sp.slot, sp.name.clone()));
            }
        }

        let (ids, team_map, unmatched) = self
            .resolve_names_with_slots(&human_pairs, self_account_id, self_slot)
            .await;
        for (slot, name) in unmatched {
            let team_idx = if slot < 6 { 0 } else { 1 };
            extra_cards.push((team_idx, Self::make_unmatched_player_card(slot, &name, ranks_map)));
        }
        (ids, team_map, extra_cards, server_bots)
    }

    async fn resolve_names_with_slots(
        &self,
        slot_pairs: &[(u32, String)],
        self_account_id: u32,
        self_slot: Option<u32>,
    ) -> (Vec<u32>, HashMap<u32, usize>, Vec<(u32, String)>) {
        let mut join_set = tokio::task::JoinSet::new();
        let mut ordered: Vec<(u32, String, Option<u32>)> = slot_pairs
            .iter()
            .map(|(sl, nm)| (*sl, nm.clone(), None))
            .collect();

        for (idx, (slot, name)) in slot_pairs.iter().enumerate() {
            if self_slot == Some(*slot) && self_account_id > 0 {
                ordered[idx].2 = Some(self_account_id);
                continue;
            }
            let api = Arc::clone(&self.api);
            let q = name.clone();
            join_set.spawn(async move {
                let res = api.search_players(&q, 10).await.ok().unwrap_or_default();
                let q_norm = q.trim().to_lowercase();
                // Require an exact case-insensitive persona name match so we NEVER
                // substitute a completely different player when someone renamed on Steam.
                let best = res
                    .iter()
                    .filter(|p| {
                        let pname = p
                            .get("personaname")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_lowercase();
                        pname == q_norm
                    })
                    .max_by_key(|p| val_i64(p, "matches_played_last_30d"))
                    .and_then(|p| p.get("account_id").and_then(|v| v.as_u64()))
                    .map(|id| id as u32);
                (idx, best)
            });
        }

        while let Some(Ok((idx, maybe_id))) = join_set.join_next().await {
            if ordered[idx].2.is_none() {
                ordered[idx].2 = maybe_id;
            }
        }

        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        let mut team_map = HashMap::new();
        let mut unmatched = Vec::new();
        for (slot, name, maybe_id) in ordered {
            if let Some(id) = maybe_id {
                if id > 0 && seen.insert(id) {
                    ids.push(id);
                    team_map.insert(id, if slot < 6 { 0 } else { 1 });
                }
            } else {
                unmatched.push((slot, name));
            }
        }
        (ids, team_map, unmatched)
    }

    pub async fn scout_custom_lobby(&self, self_account_id: u32, raw_text: &str) -> Result<Value, ApiError> {
        // Bound pasted input length and maximum extracted players to prevent API spam / memory abuse
        let bounded_text = if raw_text.len() > 256 * 1024 {
            let mut end = 256 * 1024;
            while end > 0 && !raw_text.is_char_boundary(end) {
                end -= 1;
            }
            &raw_text[..end]
        } else {
            raw_text
        };
        let (heroes_map, ranks_map) = tokio::try_join!(self.api.get_heroes(), self.api.get_ranks())?;
        let mut ids = extract_account_ids_from_text(bounded_text);
        ids.truncate(24);
        let mut team_map: HashMap<u32, usize> = HashMap::new();
        let mut team_bots: Vec<(usize, Value)> = Vec::new();
        let mut server_bots: Vec<Value> = Vec::new();

        // First check if pasted text is Deadlock `status` console output with `'PlayerName'` rows
        let (self_slot, status_players) = extract_status_players_from_text(bounded_text);
        if !status_players.is_empty() {
            let (resolved, tmap, tbots, sbots) = self
                .resolve_status_players(&status_players, self_account_id, self_slot, &ranks_map)
                .await;
            team_bots = tbots;
            server_bots = sbots;
            for (k, v) in tmap {
                team_map.insert(k, v);
            }
            for id in resolved {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }

        // Fallback: newline/comma-separated SteamID3s or player names
        if ids.is_empty() && team_bots.is_empty() {
            let mut plain_pairs: Vec<(u32, String)> = Vec::new();
            for (idx, tok) in bounded_text
                .split(|c| c == ',' || c == '\n' || c == ';')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .take(12)
                .enumerate()
            {
                if let Some(id) = normalize_account_id(tok) {
                    if !ids.contains(&id) {
                        ids.push(id);
                        team_map.insert(id, if idx < 6 { 0 } else { 1 });
                    }
                } else {
                    plain_pairs.push((idx as u32, tok.to_string()));
                }
            }
            if !plain_pairs.is_empty() {
                let (resolved, tmap, unmatched) = self
                    .resolve_names_with_slots(&plain_pairs, self_account_id, None)
                    .await;
                for (k, v) in tmap {
                    team_map.insert(k, v);
                }
                for id in resolved {
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
                for (slot, name) in unmatched {
                    let team_idx = if slot < 6 { 0 } else { 1 };
                    team_bots.push((team_idx, Self::make_unmatched_player_card(slot, &name, &ranks_map)));
                }
            }
        }

        let mut players = self
            .enrich_roster_players(&ids, self_account_id, &heroes_map, &ranks_map)
            .await?;
        for (team_idx, bot_card) in team_bots {
            let bot_id = val_u32(&bot_card, "account_id");
            team_map.insert(bot_id, team_idx);
            players.push(bot_card);
        }

        let self_team_hint = self_slot.map(|s| if s < 6 { 0 } else { 1 });
        let (ally_team, enemy_team, top_threat) =
            Self::split_into_teams(&players, &team_map, self_account_id, self_team_hint, &ranks_map);

        Ok(json!({
            "count": players.len(),
            "teams_known": false,
            "players": players,
            "ally_team": ally_team,
            "enemy_team": enemy_team,
            "top_threat": top_threat,
            "server_bots": server_bots,
        }))
    }

    /// Scout ANY active Deadlock match by its Match Number (`match_id`), even outside Top 200!
    /// Uses a 3-tier strategy so Deadlock API's live-query 429 concurrency limit never blocks scouting:
    ///   1. Check Watch API (`/v1/matches/active`) for instant full team breakdown.
    ///   2. Try Deadlock API live SQL stream (`/v1/matches/demo/live/query`) for live K/D/A & Souls.
    ///   3. Fall back directly to Valve's SourceTV CDN (`{broadcast_url}/0/start`) — zero 429s!
    pub async fn scout_live_match_by_id(
        &self,
        match_id: u64,
        self_account_id: u32,
    ) -> Result<Value, ApiError> {
        let (heroes_map, ranks_map, items_map) = tokio::try_join!(
            self.api.get_heroes(),
            self.api.get_ranks(),
            self.api.get_items(),
        )?;

        // Check Watch API in parallel (gives instant team net worths, start_time, and full roster backup if SQL is 429)
        let watch_match = self
            .api
            .get_active_matches(None, true)
            .await
            .ok()
            .and_then(|list| list.into_iter().find(|m| val_u64(m, "match_id") == match_id));

        // Resolve broadcast URL once (cached 1h in SQLite)
        let broadcast_url = self.api.get_live_broadcast_url(match_id).await.ok().flatten();

        // Try live broadcast SQL query FIRST so we get REAL live K/D/A, Souls, Hero Damage & tick!
        let live_rows = match self
            .api
            .query_live_match_players(match_id, broadcast_url.as_deref())
            .await
        {
            Ok(rows) if !rows.is_empty() => rows,
            Err(sql_err) => {
                // Fallback A: Watch API match (exact teams, exact heroes, live team souls & elapsed time!)
                if let Some(ref wm) = watch_match {
                    let mut scout = self
                        .enrich_watch_match(wm, self_account_id, &heroes_map, &ranks_map, None, HashMap::new())
                        .await?;
                    if let Some(obj) = scout.as_object_mut() {
                        obj.insert("detection_source".into(), json!("match_id_broadcast"));
                        obj.insert("has_live_stats".into(), json!(false));
                        obj.insert(
                            "live_note".into(),
                            json!(format!("Live per-player K/D/A stream temporarily busy ({sql_err}); showing live Watch-API teams, heroes & team souls.")),
                        );
                    }
                    return Ok(scout);
                }
                // Fallback B: Direct Valve SourceTV CDN (`0/start` -> gzip -> Snappy -> all 12 SteamID3s)
                if let Some(ref burl) = broadcast_url {
                    if let Ok((ids, duration_s)) = self.api.fetch_sourcetv_direct_roster(burl).await {
                        if !ids.is_empty() {
                            let players = self
                                .enrich_roster_players(&ids, self_account_id, &heroes_map, &ranks_map)
                                .await?;
                            let team_map: HashMap<u32, usize> = ids
                                .iter()
                                .enumerate()
                                .map(|(idx, &id)| (id, if idx < 6 { 0 } else { 1 }))
                                .collect();
                            let (ally_team, enemy_team, top_threat) = Self::split_into_teams(
                                &players,
                                &team_map,
                                self_account_id,
                                None,
                                &ranks_map,
                            );
                            let ranked: Vec<u32> = players
                                .iter()
                                .filter_map(|pl| pl.pointer("/rank/badge").and_then(|b| b.as_u64()).map(|b| b as u32))
                                .filter(|&b| b > 0)
                                .collect();
                            let avg_badge = if ranked.is_empty() {
                                0
                            } else {
                                (ranked.iter().map(|&b| b as f64).sum::<f64>() / ranked.len() as f64).round() as u32
                            };
                            return Ok(json!({
                                "in_match": true,
                                "teams_known": false,
                                "detection_source": "sourcetv_direct",
                                "account_id": self_account_id,
                                "checked_at": now_unix_f64(),
                                "match_id": match_id,
                                "duration_s": duration_s,
                                "avg_rank": decode_badge(avg_badge, Some(&ranks_map)),
                                "ally_team": ally_team,
                                "enemy_team": enemy_team,
                                "local_players": players,
                                "top_threat": top_threat,
                                "fallback_note": format!("Deadlock API live SQL server was busy ({sql_err}), so all {} players were pulled directly from Valve's live SourceTV broadcast!", players.len()),
                            }));
                        }
                    }
                }
                return Err(sql_err);
            }
            Ok(_) => {
                if let Some(ref wm) = watch_match {
                    let mut scout = self
                        .enrich_watch_match(wm, self_account_id, &heroes_map, &ranks_map, None, HashMap::new())
                        .await?;
                    if let Some(obj) = scout.as_object_mut() {
                        obj.insert("detection_source".into(), json!("match_id_broadcast"));
                    }
                    return Ok(scout);
                }
                return Err(ApiError::Http {
                    status: 404,
                    message: format!(
                        "No live broadcast rows returned for Match #{match_id}. It may still be loading (wait ~30s) or may have already finished."
                    ),
                    retry_after: None,
                });
            }
        };

        let now_s_est = now_unix_f64() as i64;
        let est_watch_s = watch_match
            .as_ref()
            .map(|wm| val_i64(wm, "start_time"))
            .filter(|&st| st > 0)
            .map(|st| (now_s_est - st).max(0))
            .unwrap_or(0);
        let row_max_tick = live_rows.iter().map(|r| val_i64(r, "tick")).max().unwrap_or(0);
        let live_dur_hint = (row_max_tick / 64).max(est_watch_s);

        // Convert live broadcast rows into normalized players
        let mut parsed: Vec<(u32, u32, usize, String, Value)> = Vec::new();
        let mut max_tick = 0i64;
        for row in &live_rows {
            let sid = val_u64(row, "steam_id");
            let Some(aid) = normalize_account_id(&sid.to_string()) else {
                continue;
            };
            let hid = val_u32(row, "hero_id");
            let raw_team = val_i64(row, "team");
            // Source 2 CCitadelPlayerController team numbers: 2 = Amber Hand (team 0), 3 = Sapphire Flame (team 1)
            let team_idx = match raw_team {
                2 | 0 => 0usize,
                3 | 1 => 1usize,
                _ => continue,
            };
            let tick = val_i64(row, "tick");
            if tick > max_tick {
                max_tick = tick;
            }
            let cname = row
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let live_stats = build_live_stats_from_row(row, &items_map, live_dur_hint);
            parsed.push((aid, hid, team_idx, cname, live_stats));
        }

        let player_ids: Vec<u32> = parsed.iter().map(|p| p.0).collect();
        let sixty_days_ago = (now_unix_f64() as i64) - 60 * 86400;
        let (profiles, player_ranks, hero_stats_rows) = tokio::try_join!(
            self.api.get_steam_profiles(&player_ids),
            self.api.get_player_ranks(&player_ids, false),
            self.api.get_player_hero_stats(&player_ids, None, Some(sixty_days_ago)),
        )?;

        let mut stats_by_acct: HashMap<u32, Vec<&Value>> = HashMap::new();
        for row in &hero_stats_rows {
            stats_by_acct.entry(val_u32(row, "account_id")).or_default().push(row);
        }

        let mut teams: [Vec<Value>; 2] = [Vec::new(), Vec::new()];
        let mut team_nw: [i64; 2] = [0, 0];
        let mut my_team = 0usize;

        for (aid, hid, team_idx, cname, live_stats) in parsed {
            if aid == self_account_id {
                my_team = team_idx;
            }
            team_nw[team_idx] += val_i64(&live_stats, "net_worth");

            let prof = profiles.get(&aid);
            let rk = player_ranks.get(&aid);
            let acct_rows = stats_by_acct.get(&aid).map(Vec::as_slice).unwrap_or(&[]);
            let overall = aggregate_hero_stats_rows(acct_rows);
            let rank_decoded = resolve_player_rank(rk, prof, Some(&overall), &ranks_map);
            let cur_hero_row = acct_rows.iter().copied().find(|r| val_u32(r, "hero_id") == hid);
            let cur_hero_summary = cur_hero_row.map(|r| hero_row_to_summary(r, &heroes_map));

            let hmeta = heroes_map.get(&hid);
            let hero_name = hmeta
                .and_then(|v| v.get("name"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| format!("Hero {hid}"));
            let hero_icon = hmeta.and_then(|v| v.get("icon")).cloned().unwrap_or(Value::Null);

            let tags = scout_tags(cur_hero_row, &overall);
            let mut threat = 50.0;
            if val_i64(&overall, "matches_played") >= 5 {
                threat += (val_f64(&overall, "win_rate") - 50.0) * 1.4;
                threat += (val_f64(&overall, "kda") - 2.2) * 5.0;
            }
            if let Some(ref ch) = cur_hero_summary {
                if val_i64(ch, "matches_played") >= 5 {
                    threat += (val_f64(ch, "win_rate") - 50.0) * 0.8;
                }
            }
            let threat_score = threat.clamp(10.0, 99.0).round() as i64;

            let personaname = if !cname.is_empty() {
                cname
            } else {
                prof.and_then(|pr| pr.get("personaname"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("Player {aid}"))
            };

            teams[team_idx].push(json!({
                "account_id": aid,
                "is_self": aid == self_account_id,
                "hero_known": true,
                "personaname": personaname,
                "avatar": prof.and_then(|pr| pr.get("avatarmedium").or_else(|| pr.get("avatar"))).cloned().unwrap_or(Value::Null),
                "abandoned": false,
                "hero_id": hid,
                "hero_name": hero_name,
                "hero_icon": hero_icon,
                "rank": rank_decoded,
                "overall": overall,
                "current_hero": cur_hero_summary,
                "live_stats": live_stats,
                "tags": tags,
                "threat_score": threat_score,
            }));
        }

        let summarize_team = |team_idx: usize| -> Value {
            let mut members = teams[team_idx].clone();
            let ranked: Vec<u32> = members
                .iter()
                .filter_map(|pl| pl.pointer("/rank/badge").and_then(|b| b.as_u64()).map(|b| b as u32))
                .filter(|&b| b > 0)
                .collect();
            let avg_badge = if ranked.is_empty() {
                0
            } else {
                (ranked.iter().map(|&b| b as f64).sum::<f64>() / ranked.len() as f64).round() as u32
            };
            let wrs: Vec<f64> = members
                .iter()
                .filter(|pl| pl.pointer("/overall/matches_played").and_then(|v| v.as_i64()).unwrap_or(0) >= 5)
                .filter_map(|pl| pl.pointer("/overall/win_rate").and_then(|v| v.as_f64()))
                .collect();
            let avg_wr = if wrs.is_empty() {
                50.0
            } else {
                round1(wrs.iter().sum::<f64>() / wrs.len() as f64)
            };
            members.sort_by(|a, b| {
                let sa = a.get("is_self").and_then(|v| v.as_bool()).unwrap_or(false);
                let sb = b.get("is_self").and_then(|v| v.as_bool()).unwrap_or(false);
                sb.cmp(&sa).then_with(|| val_i64(b, "threat_score").cmp(&val_i64(a, "threat_score")))
            });
            let live_kills: i64 = members.iter().filter_map(|pl| pl.pointer("/live_stats/kills").and_then(|v| v.as_i64())).sum();
            let live_dmg: i64 = members.iter().filter_map(|pl| pl.pointer("/live_stats/hero_damage").and_then(|v| v.as_i64())).sum();
            let live_obj: i64 = members.iter().filter_map(|pl| pl.pointer("/live_stats/obj_damage").and_then(|v| v.as_i64())).sum();
            let live_heal: i64 = members.iter().filter_map(|pl| pl.pointer("/live_stats/healing").and_then(|v| v.as_i64())).sum();
            json!({
                "team": team_idx,
                "name": if team_idx == 0 { "Hidden King" } else { "Archmother" },
                "is_ally": team_idx == my_team,
                "net_worth": team_nw[team_idx],
                "live_kills": live_kills,
                "live_damage": live_dmg,
                "live_obj_damage": live_obj,
                "live_healing": live_heal,
                "avg_rank": decode_badge(avg_badge, Some(&ranks_map)),
                "avg_win_rate": avg_wr,
                "players": members,
            })
        };

        let enemy_team = 1 - my_team;
        let top_threat = teams[enemy_team]
            .iter()
            .max_by_key(|p| val_i64(p, "threat_score"))
            .map(|t| {
                json!({
                    "personaname": t.get("personaname"),
                    "hero_name": t.get("hero_name"),
                    "threat_score": val_i64(t, "threat_score"),
                    "win_rate": t.pointer("/overall/win_rate").and_then(|v| v.as_f64()).unwrap_or(50.0),
                })
            });

        let is_spectating = !player_ids.contains(&self_account_id);
        let now_s = now_unix_f64() as i64;
        let watch_elapsed = watch_match
            .as_ref()
            .map(|wm| val_i64(wm, "start_time"))
            .filter(|&st| st > 0)
            .map(|st| (now_s - st).max(0))
            .unwrap_or(0);
        let elapsed_s = (max_tick / 64).max(watch_elapsed);
        let region_lbl = watch_match
            .as_ref()
            .and_then(|wm| wm.get("region_mode_parsed").and_then(|v| v.as_str()))
            .unwrap_or("Live Broadcast");

        Ok(json!({
            "in_match": true,
            "teams_known": true,
            "is_spectating": is_spectating,
            "has_live_stats": true,
            "detection_source": "match_id_broadcast",
            "account_id": self_account_id,
            "checked_at": now_unix_f64(),
            "match_id": match_id,
            "duration_s": elapsed_s,
            "region": region_lbl,
            "match_mode": "Live Broadcast",
            "spectators": watch_match.as_ref().map(|wm| val_i64(wm, "spectators")).unwrap_or(0),
            "my_team": my_team,
            "ally_team": summarize_team(my_team),
            "enemy_team": summarize_team(enemy_team),
            "top_threat": top_threat,
        }))
    }

    async fn enrich_watch_match(
        &self,
        m: &Value,
        self_account_id: u32,
        heroes_map: &HashMap<u32, Value>,
        ranks_map: &HashMap<u32, Value>,
        local_game: Option<Value>,
        live_by_aid: HashMap<u32, Value>,
    ) -> Result<Value, ApiError> {
        let raw_players = m.get("players").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let player_ids: Vec<u32> = raw_players
            .iter()
            .map(|p| val_u32(p, "account_id"))
            .filter(|&id| id > 0)
            .collect();

        let sixty_days_ago = (now_unix_f64() as i64) - 60 * 86400;
        let (profiles, player_ranks, hero_stats_rows) = tokio::try_join!(
            self.api.get_steam_profiles(&player_ids),
            self.api.get_player_ranks(&player_ids, false),
            self.api.get_player_hero_stats(&player_ids, None, Some(sixty_days_ago))
        )?;

        let mut stats_by_acct: HashMap<u32, Vec<&Value>> = HashMap::new();
        for row in &hero_stats_rows {
            let aid = val_u32(row, "account_id");
            stats_by_acct.entry(aid).or_default().push(row);
        }

        let mut teams: [Vec<Value>; 2] = [Vec::new(), Vec::new()];
        let mut my_team = 0usize;
        let mut self_found = false;

        for p in &raw_players {
            let aid = val_u32(p, "account_id");
            let hid = val_u32(p, "hero_id");
            let team = val_i64(p, "team");
            if team != 0 && team != 1 {
                continue;
            }
            let team_idx = team as usize;
            if aid == self_account_id && self_account_id > 0 {
                my_team = team_idx;
                self_found = true;
            }

            let prof = profiles.get(&aid);
            let rk = player_ranks.get(&aid);
            let acct_rows = stats_by_acct.get(&aid).map(Vec::as_slice).unwrap_or(&[]);
            let overall = aggregate_hero_stats_rows(acct_rows);
            let rank_decoded = resolve_player_rank(rk, prof, Some(&overall), ranks_map);
            let cur_hero_row = acct_rows.iter().copied().find(|r| val_u32(r, "hero_id") == hid);
            let cur_hero_summary = cur_hero_row.map(|r| hero_row_to_summary(r, heroes_map));

            let hmeta = heroes_map.get(&hid);
            let hero_name = hmeta
                .and_then(|v| v.get("name"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| format!("Hero {hid}"));
            let hero_icon = hmeta.and_then(|v| v.get("icon")).cloned().unwrap_or(Value::Null);

            let tags = scout_tags(cur_hero_row, &overall);
            let mut threat = 50.0;
            if val_i64(&overall, "matches_played") >= 5 {
                threat += (val_f64(&overall, "win_rate") - 50.0) * 1.4;
                threat += (val_f64(&overall, "kda") - 2.2) * 5.0;
            }
            if let Some(ref ch) = cur_hero_summary {
                if val_i64(ch, "matches_played") >= 5 {
                    threat += (val_f64(ch, "win_rate") - 50.0) * 0.8;
                }
            }
            let threat_score = threat.clamp(10.0, 99.0).round() as i64;

            let personaname = prof
                .and_then(|pr| pr.get("personaname"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| format!("Player {aid}"));
            let avatar = prof
                .and_then(|pr| pr.get("avatarmedium").or_else(|| pr.get("avatar")))
                .cloned()
                .unwrap_or(Value::Null);

            teams[team_idx].push(json!({
                "account_id": aid,
                "is_self": aid == self_account_id && self_account_id > 0,
                "hero_known": true,
                "personaname": personaname,
                "avatar": avatar,
                "abandoned": p.get("abandoned").and_then(|v| v.as_bool()).unwrap_or(false),
                "hero_id": hid,
                "hero_name": hero_name,
                "hero_icon": hero_icon,
                "rank": rank_decoded,
                "overall": overall,
                "current_hero": cur_hero_summary,
                "live_stats": live_by_aid.get(&aid).cloned().unwrap_or(Value::Null),
                "tags": tags,
                "threat_score": threat_score,
            }));
        }

        let summarize_team = |team_idx: usize| -> Value {
            let mut members = teams[team_idx].clone();
            let ranked: Vec<u32> = members
                .iter()
                .filter_map(|pl| pl.pointer("/rank/badge").and_then(|b| b.as_u64()).map(|b| b as u32))
                .filter(|&b| b > 0)
                .collect();
            let avg_badge = if ranked.is_empty() {
                0
            } else {
                (ranked.iter().map(|&b| b as f64).sum::<f64>() / ranked.len() as f64).round() as u32
            };
            let wrs: Vec<f64> = members
                .iter()
                .filter(|pl| pl.pointer("/overall/matches_played").and_then(|v| v.as_i64()).unwrap_or(0) >= 5)
                .filter_map(|pl| pl.pointer("/overall/win_rate").and_then(|v| v.as_f64()))
                .collect();
            let avg_wr = if wrs.is_empty() {
                50.0
            } else {
                round1(wrs.iter().sum::<f64>() / wrs.len() as f64)
            };
            members.sort_by(|a, b| {
                let sa = a.get("is_self").and_then(|v| v.as_bool()).unwrap_or(false);
                let sb = b.get("is_self").and_then(|v| v.as_bool()).unwrap_or(false);
                sb.cmp(&sa).then_with(|| val_i64(b, "threat_score").cmp(&val_i64(a, "threat_score")))
            });
            let nw_key = if team_idx == 0 { "net_worth_team_0" } else { "net_worth_team_1" };
            let live_kills: i64 = members.iter().filter_map(|pl| pl.pointer("/live_stats/kills").and_then(|v| v.as_i64())).sum();
            let live_dmg: i64 = members.iter().filter_map(|pl| pl.pointer("/live_stats/hero_damage").and_then(|v| v.as_i64())).sum();
            let live_obj: i64 = members.iter().filter_map(|pl| pl.pointer("/live_stats/obj_damage").and_then(|v| v.as_i64())).sum();
            let live_heal: i64 = members.iter().filter_map(|pl| pl.pointer("/live_stats/healing").and_then(|v| v.as_i64())).sum();
            json!({
                "team": team_idx,
                "name": if team_idx == 0 { "Hidden King" } else { "Archmother" },
                "is_ally": team_idx == my_team,
                "net_worth": val_i64(m, nw_key),
                "live_kills": live_kills,
                "live_damage": live_dmg,
                "live_obj_damage": live_obj,
                "live_healing": live_heal,
                "avg_rank": decode_badge(avg_badge, Some(ranks_map)),
                "avg_win_rate": avg_wr,
                "players": members,
            })
        };

        let enemy_team = 1 - my_team;
        let top_threat = teams[enemy_team]
            .iter()
            .max_by_key(|p| val_i64(p, "threat_score"))
            .map(|t| {
                json!({
                    "personaname": t.get("personaname"),
                    "hero_name": t.get("hero_name"),
                    "threat_score": val_i64(t, "threat_score"),
                    "win_rate": t.pointer("/overall/win_rate").and_then(|v| v.as_f64()).unwrap_or(50.0),
                })
            });

        let now_s = now_unix_f64() as i64;
        let start_ts = val_i64(m, "start_time");
        let raw_dur = val_i64(m, "duration_s");
        let elapsed_s = if raw_dur > 0 {
            raw_dur
        } else if start_ts > 0 {
            (now_s - start_ts).max(0)
        } else {
            0
        };
        let raw_gm = m.get("game_mode_parsed").and_then(|v| v.as_str()).unwrap_or("");
        let game_mode = if raw_gm.contains("StreetBrawl") {
            "Street Brawl"
        } else if raw_gm.contains("Normal") {
            "Standard"
        } else {
            "Standard"
        };

        Ok(json!({
            "in_match": true,
            "teams_known": true,
            "is_spectating": !self_found,
            "has_live_stats": !live_by_aid.is_empty(),
            "detection_source": "watch_api",
            "local_game": local_game,
            "account_id": self_account_id,
            "checked_at": now_unix_f64(),
            "match_id": m.get("match_id"),
            "duration_s": elapsed_s,
            "start_time": m.get("start_time"),
            "game_mode": game_mode,
            "match_mode": m.get("match_mode_parsed").or_else(|| m.get("match_mode")),
            "region": m.get("region_mode_parsed").or_else(|| m.get("region_mode")),
            "spectators": val_i64(m, "spectators"),
            "my_team": my_team,
            "ally_team": summarize_team(my_team),
            "enemy_team": summarize_team(enemy_team),
            "top_threat": top_threat,
        }))
    }

    pub async fn build_live_scout(&self, account_id: u32, force_refresh: bool) -> Result<Value, ApiError> {
        let custom_steam = self
            .db
            .get_setting("steam_path")
            .and_then(|v| v.as_str().map(str::to_string));
        let local_game = inspect_local_game(custom_steam.as_deref());

        let single_id = [account_id];
        let (heroes_map, ranks_map, items_map, active_list) = tokio::try_join!(
            self.api.get_heroes(),
            self.api.get_ranks(),
            self.api.get_items(),
            self.api.get_active_matches(Some(&single_id), force_refresh)
        )?;

        let found_match = active_list.iter().find(|m| {
            m.get("players")
                .and_then(|p| p.as_array())
                .map(|arr| arr.iter().any(|p| val_u32(p, "account_id") == account_id))
                .unwrap_or(false)
        });

        let Some(m) = found_match else {
            // Fallback: check local Deadlock console.log (-condebug)
            if local_game.in_match {
                // If console.log captured the live Match Number, automatically scout the full live broadcast!
                if let Some(mid) = local_game.match_id {
                    if let Ok(mut live_scout) = self.scout_live_match_by_id(mid, account_id).await {
                        if let Some(obj) = live_scout.as_object_mut() {
                            obj.insert("local_game".into(), json!(local_game));
                        }
                        return Ok(live_scout);
                    }
                }
                let mut ids = local_game.detected_player_ids.clone();
                let mut team_map: HashMap<u32, usize> = HashMap::new();
                let mut team_bots: Vec<(usize, Value)> = Vec::new();
                let mut server_bots: Vec<Value> = Vec::new();
                if ids.is_empty() && !local_game.detected_status_players.is_empty() {
                    let (resolved, tmap, tbots, sbots) = self
                        .resolve_status_players(
                            &local_game.detected_status_players,
                            account_id,
                            local_game.self_slot,
                            &ranks_map,
                        )
                        .await;
                    ids = resolved;
                    team_map = tmap;
                    team_bots = tbots;
                    server_bots = sbots;
                }
                if !ids.is_empty() && !ids.contains(&account_id) {
                    ids.insert(0, account_id);
                }
                let mut local_players = self
                    .enrich_roster_players(&ids, account_id, &heroes_map, &ranks_map)
                    .await
                    .unwrap_or_default();
                for (team_idx, bot_card) in team_bots {
                    let bot_id = val_u32(&bot_card, "account_id");
                    team_map.insert(bot_id, team_idx);
                    local_players.push(bot_card);
                }
                let self_team_hint = local_game.self_slot.map(|s| if s < 6 { 0 } else { 1 });
                let (ally_team, enemy_team, top_threat) = if !local_players.is_empty() {
                    let (a, e, t) = Self::split_into_teams(
                        &local_players,
                        &team_map,
                        account_id,
                        self_team_hint,
                        &ranks_map,
                    );
                    (Some(a), Some(e), t)
                } else {
                    (None, None, None)
                };

                return Ok(json!({
                    "in_match": true,
                    "teams_known": false,
                    "detection_source": "local_console",
                    "account_id": account_id,
                    "checked_at": now_unix_f64(),
                    "match_id": local_game.match_id,
                    "map_name": local_game.map_name,
                    "local_game": local_game,
                    "ally_team": ally_team,
                    "enemy_team": enemy_team,
                    "top_threat": top_threat,
                    "server_bots": server_bots,
                    "local_players": local_players,
                    "message": "Detected active match locally via Deadlock console.log!"
                }));
            }

            return Ok(json!({
                "in_match": false,
                "detection_source": "none",
                "account_id": account_id,
                "checked_at": now_unix_f64(),
                "local_game": local_game,
                "message": "Not found in Valve's Top-200 Watch tab."
            }));
        };

        let mid = val_u64(m, "match_id");
        let now_s = now_unix_f64() as i64;
        let start_ts = val_i64(m, "start_time");
        let est_dur_s = if val_i64(m, "duration_s") > 0 {
            val_i64(m, "duration_s")
        } else if start_ts > 0 {
            (now_s - start_ts).max(0)
        } else {
            0
        };
        let mut live_by_aid: HashMap<u32, Value> = HashMap::new();
        if mid > 0 {
            if let Ok(rows) = self.api.query_live_match_players(mid, None).await {
                for row in rows {
                    let sid = val_u64(&row, "steam_id");
                    if let Some(aid) = normalize_account_id(&sid.to_string()) {
                        live_by_aid.insert(aid, build_live_stats_from_row(&row, &items_map, est_dur_s));
                    }
                }
            }
        }
        self.enrich_watch_match(
            m,
            account_id,
            &heroes_map,
            &ranks_map,
            Some(json!(local_game)),
            live_by_aid,
        )
        .await
    }

    // -- 2. Play Session & Telemetry --------------------------------------

    pub async fn build_session_report(
        &self,
        account_id: u32,
        window: &str,
        force_refetch: bool,
    ) -> Result<Value, ApiError> {
        let single_id = [account_id];
        let sixty_days_ago = (now_unix_f64() as i64) - 60 * 86400;
        let (heroes_map, ranks_map, history, profiles, ranks, hero_rows_60d) = tokio::try_join!(
            self.api.get_heroes(),
            self.api.get_ranks(),
            self.api.get_match_history(account_id, force_refetch),
            self.api.get_steam_profiles(&single_id),
            self.api.get_player_ranks(&single_id, force_refetch),
            self.api.get_player_hero_stats(&single_id, None, Some(sixty_days_ago)),
        )?;

        let hero_rows = if hero_rows_60d.is_empty() {
            self.api.get_player_hero_stats(&single_id, None, None).await.unwrap_or_default()
        } else {
            hero_rows_60d
        };
        let row_refs: Vec<&Value> = hero_rows.iter().collect();
        let overall_60d = aggregate_hero_stats_rows(&row_refs);
        let prof = profiles.get(&account_id);
        let rk = ranks.get(&account_id);
        let rank_decoded = resolve_player_rank(rk, prof, Some(&overall_60d), &ranks_map);

        let local_synced = self.db.list_local_matches(account_id);
        let mut by_id: HashMap<u64, Value> = HashMap::new();
        for m in local_synced {
            let mid = val_u64(&m, "match_id");
            if mid > 0 {
                by_id.insert(mid, m);
            }
        }
        for m in history {
            let mid = val_u64(&m, "match_id");
            if mid > 0 {
                by_id.insert(mid, m);
            }
        }
        let merged_history: Vec<Value> = by_id.into_values().collect();
        let mut ordered: Vec<&Value> = merged_history.iter().collect();
        ordered.sort_by_key(|m| std::cmp::Reverse(val_i64(m, "start_time")));

        let now = now_unix_f64();
        let session_start_ts = self.db.get_setting("session_start_ts").and_then(|v| v.as_f64());

        let cutoff: f64 = match window {
            "session" => {
                if let Some(ts) = session_start_ts {
                    ts
                } else {
                    let mut c = now - 6.0 * 3600.0;
                    if !ordered.is_empty() && !ordered.iter().any(|m| (val_i64(m, "start_time") as f64) >= c) {
                        let latest_ts = val_i64(ordered[0], "start_time") as f64;
                        c = latest_ts - 3.0 * 3600.0;
                        let mut prev_ts = latest_ts;
                        for m in ordered.iter().skip(1).take(24) {
                            let ts = val_i64(m, "start_time") as f64;
                            if prev_ts - ts <= 3.0 * 3600.0 {
                                c = ts;
                                prev_ts = ts;
                            } else {
                                break;
                            }
                        }
                    }
                    c
                }
            }
            "24h" => now - 24.0 * 3600.0,
            "7d" => now - 7.0 * 86400.0,
            "30d" => now - 30.0 * 86400.0,
            _ => 0.0,
        };

        let window_matches: Vec<&Value> = ordered
            .iter()
            .copied()
            .filter(|m| (val_i64(m, "start_time") as f64) >= cutoff)
            .collect();
        let baseline_matches: Vec<&Value> = ordered.iter().copied().take(30).collect();

        let session_summary = compute_match_stats(&window_matches);
        let baseline_summary = compute_match_stats(&baseline_matches);

        let deltas = json!({
            "win_rate": round1(val_f64(&session_summary, "win_rate") - val_f64(&baseline_summary, "win_rate")),
            "kda": round2(val_f64(&session_summary, "kda") - val_f64(&baseline_summary, "kda")),
            "souls_per_min": round1(val_f64(&session_summary, "avg_souls_per_min") - val_f64(&baseline_summary, "avg_souls_per_min")),
            "deaths": round1(val_f64(&session_summary, "avg_deaths") - val_f64(&baseline_summary, "avg_deaths")),
            "last_hits_per_10m": round1(val_f64(&session_summary, "avg_last_hits_per_10m") - val_f64(&baseline_summary, "avg_last_hits_per_10m")),
        });

        let breakdown_source = if window_matches.is_empty() {
            &baseline_matches
        } else {
            &window_matches
        };
        let mut by_hero: HashMap<u32, Vec<&Value>> = HashMap::new();
        for m in breakdown_source {
            by_hero.entry(val_u32(m, "hero_id")).or_default().push(*m);
        }
        let mut hero_breakdown: Vec<Value> = by_hero
            .into_iter()
            .map(|(hid, hm)| {
                let mut st = compute_match_stats(&hm);
                let hmeta = heroes_map.get(&hid);
                if let Some(obj) = st.as_object_mut() {
                    obj.insert("hero_id".into(), json!(hid));
                    obj.insert(
                        "hero_name".into(),
                        json!(hmeta.and_then(|v| v.get("name")).and_then(|v| v.as_str()).unwrap_or("Hero")),
                    );
                    obj.insert(
                        "hero_icon".into(),
                        hmeta.and_then(|v| v.get("icon")).cloned().unwrap_or(Value::Null),
                    );
                }
                st
            })
            .collect();
        hero_breakdown.sort_by(|a, b| {
            val_i64(b, "matches")
                .cmp(&val_i64(a, "matches"))
                .then_with(|| {
                    val_f64(b, "win_rate")
                        .partial_cmp(&val_f64(a, "win_rate"))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        });

        let mut alerts = Vec::new();
        if val_i64(&session_summary, "matches") >= 2 {
            let stype = session_summary.get("streak_type").and_then(|v| v.as_str()).unwrap_or("");
            let scount = val_i64(&session_summary, "streak_count");
            if stype == "L" && scount >= 3 {
                alerts.push(json!({
                    "tone": "danger",
                    "title": format!("{scount}-game loss streak"),
                    "detail": "Take a 10-minute reset or review your deaths before queueing again."
                }));
            } else if stype == "W" && scount >= 3 {
                alerts.push(json!({
                    "tone": "good",
                    "title": format!("Hot streak: {scount} wins in a row!"),
                    "detail": format!(
                        "Averaging {:.0} souls/min and {} KDA this session.",
                        val_f64(&session_summary, "avg_souls_per_min"),
                        val_f64(&session_summary, "kda")
                    )
                }));
            }
            if val_f64(&deltas, "deaths") >= 1.5 {
                alerts.push(json!({
                    "tone": "warn",
                    "title": format!("Deaths up +{:.1}/match vs your baseline", val_f64(&deltas, "deaths")),
                    "detail": "You are dying more than usual today — track enemy ult cooldowns and sidelane rotations."
                }));
            } else if val_f64(&deltas, "souls_per_min") >= 45.0 {
                alerts.push(json!({
                    "tone": "good",
                    "title": format!("Farm pacing +{:.0} souls/min above baseline", val_f64(&deltas, "souls_per_min")),
                    "detail": "Strong economy tempo — convert your lead into walkers and mid-boss control."
                }));
            }
        }

        let notes_map = self.db.list_match_notes();
        let enriched_matches: Vec<Value> = ordered
            .iter()
            .take(40)
            .map(|m| {
                let mid = val_u64(m, "match_id");
                let hid = val_u32(m, "hero_id");
                let hmeta = heroes_map.get(&hid);
                let dur_s = val_i64(m, "match_duration_s").max(60);
                let nw = val_i64(m, "net_worth");
                let ts = val_i64(m, "start_time");
                let k = val_i64(m, "player_kills");
                let d = val_i64(m, "player_deaths");
                let a = val_i64(m, "player_assists");
                let lh = val_i64(m, "last_hits");
                let den = val_i64(m, "denies");
                let win = is_match_win(m);
                let dur_m = (dur_s as f64) / 60.0;
                let spm = round1((nw as f64) / dur_m);
                let lh10 = (lh as f64) / (dur_m / 10.0);
                let perf = compute_match_grade(k, d, a, spm, lh10, den, None, None, win);
                let rbadge = m
                    .get("ranked_display_badge")
                    .and_then(|v| v.as_u64())
                    .filter(|&b| b > 0)
                    .map(|b| decode_badge(b as u32, Some(&ranks_map)));

                json!({
                    "match_id": mid,
                    "start_time": ts,
                    "in_window": (ts as f64) >= cutoff,
                    "win": win,
                    "hero_id": hid,
                    "hero_name": hmeta.and_then(|v| v.get("name")).and_then(|v| v.as_str()).unwrap_or("Hero"),
                    "hero_icon": hmeta.and_then(|v| v.get("icon")).cloned().unwrap_or(Value::Null),
                    "kills": k,
                    "deaths": d,
                    "assists": a,
                    "kda": round2(((k + a) as f64) / (d.max(1) as f64)),
                    "net_worth": nw,
                    "souls_per_min": spm,
                    "last_hits": lh,
                    "denies": den,
                    "duration_s": dur_s,
                    "hero_level": val_i64(m, "hero_level"),
                    "performance": perf,
                    "ranked_delta": m.get("ranked_delta"),
                    "ranked_badge": rbadge,
                    "note": notes_map.get(&mid),
                })
            })
            .collect();

        Ok(json!({
            "account_id": account_id,
            "profile": {
                "account_id": account_id,
                "personaname": prof.and_then(|p| p.get("personaname")).and_then(|v| v.as_str()).map(str::to_string).unwrap_or_else(|| format!("Player {account_id}")),
                "avatar": prof.and_then(|p| p.get("avatarfull").or_else(|| p.get("avatarmedium")).or_else(|| p.get("avatar"))).cloned().unwrap_or(Value::Null),
                "profileurl": prof.and_then(|p| p.get("profileurl")).cloned().unwrap_or(Value::Null),
                "matches_played_last_30d": prof.map(|p| val_i64(p, "matches_played_last_30d")).unwrap_or(0),
                "rank": rank_decoded,
                "last_ranked_match": rk.and_then(|r| r.get("last_match")).cloned().unwrap_or(Value::Null),
            },
            "window": window,
            "session_start_ts": session_start_ts,
            "effective_cutoff_ts": cutoff,
            "session": session_summary,
            "baseline": baseline_summary,
            "deltas": deltas,
            "alerts": alerts,
            "hero_breakdown": hero_breakdown,
            "matches": enriched_matches,
        }))
    }

    // -- 3. Improvement & Rank Benchmarks ---------------------------------

    pub async fn build_improvement_report(
        &self,
        account_id: u32,
        hero_id: Option<u32>,
        current_tier: Option<u32>,
        target_tier: Option<u32>,
        days: i64,
    ) -> Result<Value, ApiError> {
        let min_ts = (now_unix_f64() as i64) - days * 86400;
        let sixty_days_ago = (now_unix_f64() as i64) - 60 * 86400;
        let single_id = [account_id];
        let (heroes_map, ranks_map, profiles, ranks, mut hero_rows, hero_rows_60d) = tokio::try_join!(
            self.api.get_heroes(),
            self.api.get_ranks(),
            self.api.get_steam_profiles(&single_id),
            self.api.get_player_ranks(&single_id, false),
            self.api.get_player_hero_stats(&single_id, None, Some(min_ts)),
            self.api.get_player_hero_stats(&single_id, None, Some(sixty_days_ago)),
        )?;
        if hero_rows.is_empty() {
            hero_rows = self.api.get_player_hero_stats(&single_id, None, None).await?;
        }
        let rank_source_rows = if !hero_rows_60d.is_empty() {
            &hero_rows_60d
        } else {
            &hero_rows
        };
        let rank_row_refs: Vec<&Value> = rank_source_rows.iter().collect();
        let overall_for_rank = aggregate_hero_stats_rows(&rank_row_refs);
        let resolved_rank = resolve_player_rank(
            ranks.get(&account_id),
            profiles.get(&account_id),
            Some(&overall_for_rank),
            &ranks_map,
        );
        let detected_tier = if resolved_rank.tier >= 1 { resolved_rank.tier } else { 4 };
        let cur_tier = current_tier.unwrap_or(detected_tier).clamp(1, 11);
        let tgt_tier = target_tier.unwrap_or((cur_tier + 1).min(11)).clamp(1, 11);

        hero_rows.sort_by_key(|r| std::cmp::Reverse(val_i64(r, "matches_played")));
        let available_heroes: Vec<Value> = hero_rows
            .iter()
            .take(15)
            .map(|r| hero_row_to_summary(r, &heroes_map))
            .collect();

        let selected_hero_id = match hero_id {
            Some(id) => id,
            None => hero_rows.first().map(|r| val_u32(r, "hero_id")).unwrap_or(0),
        };

        let row_refs: Vec<&Value> = hero_rows.iter().collect();
        let (player_metrics, hero_filter, selected_hero_meta) = if selected_hero_id > 0 {
            let pm = hero_rows
                .iter()
                .find(|r| val_u32(r, "hero_id") == selected_hero_id)
                .map(|r| hero_row_to_summary(r, &heroes_map))
                .unwrap_or_else(|| aggregate_hero_stats_rows(&row_refs));
            let meta = heroes_map
                .get(&selected_hero_id)
                .cloned()
                .unwrap_or_else(|| json!({ "id": selected_hero_id, "name": format!("Hero {selected_hero_id}"), "icon": Value::Null }));
            (pm, Some(vec![selected_hero_id]), meta)
        } else {
            (
                aggregate_hero_stats_rows(&row_refs),
                None,
                json!({ "id": 0, "name": "All Heroes", "icon": Value::Null }),
            )
        };

        let (cur_min_b, cur_max_b) = badge_tier_bounds(cur_tier);
        let (tgt_min_b, tgt_max_b) = badge_tier_bounds(tgt_tier);
        let bench_since = (now_unix_f64() as i64) - 30 * 86400;

        let (cur_bench, tgt_bench) = if tgt_tier != cur_tier {
            tokio::try_join!(
                self.api.get_benchmark_metrics(hero_filter.as_deref(), Some(cur_min_b), Some(cur_max_b), Some(bench_since)),
                self.api.get_benchmark_metrics(hero_filter.as_deref(), Some(tgt_min_b), Some(tgt_max_b), Some(bench_since)),
            )?
        } else {
            let b = self
                .api
                .get_benchmark_metrics(hero_filter.as_deref(), Some(cur_min_b), Some(cur_max_b), Some(bench_since))
                .await?;
            (b.clone(), b)
        };

        let specs = [
            ("networth_per_min", "net_worth_per_min", "Souls / Min", "/m", false, "Prioritize wave catch + nearby neutral camps between skirmishes and secure soul orbs."),
            ("damage_per_min", "player_damage_per_min", "Hero Damage / Min", "/m", false, "Look for earlier power-spike item timings and join mid-game objective fights."),
            ("obj_damage_per_min", "boss_damage_per_min", "Objective Dmg / Min", "/m", false, "Convert won lanes and picks immediately into Guardian/Walker pressure instead of resetting."),
            ("kda", "kda", "KDA Ratio", "", false, "Play around cooldowns and stamina bars so you escape with a kill/assist instead of trading 1-for-1."),
            ("deaths_per_match", "deaths", "Deaths / Match", "", true, "Audit your mid/late deaths: avoid pushing past river without enemy minimap info or escape stamina."),
            ("denies_per_match", "denies", "Denies / Match", "", false, "Pre-aim soul pop arcs on contested troopers during the first 8 minutes to swing lane economy."),
            ("accuracy", "accuracy", "Weapon Accuracy", "%", false, "Track strafe patterns cleanly and avoid spray-firing outside effective weapon falloff range."),
            ("crit_shot_rate", "crit_shot_rate", "Headshot / Crit Rate", "%", false, "Keep crosshair placement at head level around corners and punish predictable zip-line / dash landings."),
        ];

        let mut comparisons = Vec::new();
        let mut gaps = Vec::new();
        let mut strengths = Vec::new();
        let mut tgt_ps = Vec::new();

        for (key, api_key, label, unit, lower_better, tip) in specs {
            let val = val_f64(&player_metrics, key);
            let cur_dist = cur_bench.get(api_key);
            let tgt_dist = tgt_bench.get(api_key);
            let is_ratio = unit == "%" && cur_dist.and_then(|d| d.get("percentile50")).and_then(|v| v.as_f64()).map(|m| m <= 1.0).unwrap_or(false);
            let scale = if is_ratio { 100.0 } else { 1.0 };
            let api_val = if is_ratio { val / 100.0 } else { val };

            let cur_p = estimate_percentile(api_val, cur_dist, lower_better);
            let tgt_p = estimate_percentile(api_val, tgt_dist, lower_better);
            if let Some(p) = tgt_p {
                tgt_ps.push(p);
            }

            let cur_med = cur_dist.and_then(|d| d.get("percentile50")).and_then(|v| v.as_f64()).map(|v| round1(v * scale));
            let tgt_med = tgt_dist.and_then(|d| d.get("percentile50")).and_then(|v| v.as_f64()).map(|v| round1(v * scale));
            let p75_k = if lower_better { "percentile25" } else { "percentile75" };
            let tgt_p75 = tgt_dist.and_then(|d| d.get(p75_k)).and_then(|v| v.as_f64()).map(|v| round1(v * scale));

            let item = json!({
                "key": key,
                "label": label,
                "unit": unit,
                "lower_is_better": lower_better,
                "player_value": if key == "kda" { round2(val) } else { round1(val) },
                "current_rank_median": cur_med,
                "target_rank_median": tgt_med,
                "target_rank_p75": tgt_p75,
                "current_rank_percentile": cur_p,
                "target_rank_percentile": tgt_p,
                "tip": tip,
            });
            if let Some(tp) = tgt_p {
                if tp < 42.0 {
                    gaps.push(item.clone());
                } else if tp >= 68.0 {
                    strengths.push(item.clone());
                }
            }
            comparisons.push(item);
        }

        gaps.sort_by(|a, b| val_f64(a, "target_rank_percentile").partial_cmp(&val_f64(b, "target_rank_percentile")).unwrap_or(std::cmp::Ordering::Equal));
        strengths.sort_by(|a, b| val_f64(b, "target_rank_percentile").partial_cmp(&val_f64(a, "target_rank_percentile")).unwrap_or(std::cmp::Ordering::Equal));
        gaps.truncate(3);
        strengths.truncate(3);

        let readiness = if tgt_ps.is_empty() {
            50.0
        } else {
            round1(tgt_ps.iter().sum::<f64>() / tgt_ps.len() as f64)
        };

        let cur_name = ranks_map.get(&cur_tier).and_then(|r| r.get("name")).and_then(|v| v.as_str()).unwrap_or_else(|| default_rank_name(cur_tier));
        let tgt_name = ranks_map.get(&tgt_tier).and_then(|r| r.get("name")).and_then(|v| v.as_str()).unwrap_or_else(|| default_rank_name(tgt_tier));

        Ok(json!({
            "account_id": account_id,
            "days": days,
            "detected_rank": resolved_rank,
            "using_auto_tier": current_tier.is_none(),
            "selected_hero": selected_hero_meta,
            "available_heroes": available_heroes,
            "matches_sample": val_i64(&player_metrics, "matches_played"),
            "win_rate": val_f64(&player_metrics, "win_rate"),
            "current_tier": { "tier": cur_tier, "name": cur_name, "description": default_rank_description(cur_tier) },
            "target_tier": { "tier": tgt_tier, "name": tgt_name, "description": default_rank_description(tgt_tier) },
            "climb_readiness_score": readiness,
            "metrics": comparisons,
            "priority_gaps": gaps,
            "top_strengths": strengths,
        }))
    }

    // -- 3b. Similar-Rating Peer Comparison -------------------------------

    pub async fn build_peer_comparison(
        &self,
        account_id: u32,
        hero_id: Option<u32>,
        radius: usize,
        days: i64,
    ) -> Result<Value, ApiError> {
        let min_ts = (now_unix_f64() as i64) - days * 86400;
        let single_id = [account_id];
        let (heroes_map, ranks_map, profiles, ranks, mut hero_rows) = tokio::try_join!(
            self.api.get_heroes(),
            self.api.get_ranks(),
            self.api.get_steam_profiles(&single_id),
            self.api.get_player_ranks(&single_id, false),
            self.api.get_player_hero_stats(&single_id, None, Some(min_ts)),
        )?;
        if hero_rows.is_empty() {
            hero_rows = self.api.get_player_hero_stats(&single_id, None, None).await?;
        }

        let prof = profiles.get(&account_id);
        let rk = ranks.get(&account_id);
        let all_row_refs: Vec<&Value> = hero_rows.iter().collect();
        let overall_for_rank = aggregate_hero_stats_rows(&all_row_refs);
        let rank_decoded = resolve_player_rank(rk, prof, Some(&overall_for_rank), &ranks_map);
        let badge = rank_decoded.badge;

        let (min_b, max_b) = similar_badge_bounds(badge, radius);
        let min_rk = decode_badge(min_b, Some(&ranks_map));
        let max_rk = decode_badge(max_b, Some(&ranks_map));

        hero_rows.sort_by_key(|r| std::cmp::Reverse(val_i64(r, "matches_played")));
        let available_heroes: Vec<Value> = hero_rows
            .iter()
            .take(15)
            .map(|r| hero_row_to_summary(r, &heroes_map))
            .collect();

        let row_refs: Vec<&Value> = hero_rows.iter().collect();
        let hid = hero_id.unwrap_or(0);
        let (player_metrics, hero_filter, selected_hero_meta) = if hid > 0 {
            let pm = hero_rows
                .iter()
                .find(|r| val_u32(r, "hero_id") == hid)
                .map(|r| hero_row_to_summary(r, &heroes_map))
                .unwrap_or_else(|| aggregate_hero_stats_rows(&row_refs));
            let meta = heroes_map
                .get(&hid)
                .cloned()
                .unwrap_or_else(|| json!({ "id": hid, "name": format!("Hero {hid}"), "icon": Value::Null }));
            (pm, Some(vec![hid]), meta)
        } else {
            (
                aggregate_hero_stats_rows(&row_refs),
                None,
                json!({ "id": 0, "name": "All Heroes", "icon": Value::Null }),
            )
        };

        let bench_since = (now_unix_f64() as i64) - 30 * 86400;
        let peer_dist = self
            .api
            .get_benchmark_metrics(hero_filter.as_deref(), Some(min_b), Some(max_b), Some(bench_since))
            .await?;

        let specs = [
            ("networth_per_min", "net_worth_per_min", "Souls / Min", "/m", false),
            ("damage_per_min", "player_damage_per_min", "Hero Dmg / Min", "/m", false),
            ("obj_damage_per_min", "boss_damage_per_min", "Obj Dmg / Min", "/m", false),
            ("kda", "kda", "KDA Ratio", "", false),
            ("deaths_per_match", "deaths", "Deaths / Match", "", true),
            ("denies_per_match", "denies", "Denies / Match", "", false),
            ("accuracy", "accuracy", "Accuracy", "%", false),
            ("crit_shot_rate", "crit_shot_rate", "Crit Rate", "%", false),
        ];

        let mut rows = Vec::new();
        let mut ahead = Vec::new();
        let mut behind = Vec::new();
        let mut valid_ps = Vec::new();

        for (key, api_key, label, unit, lower_better) in specs {
            let val = val_f64(&player_metrics, key);
            let dist = peer_dist.get(api_key);
            let is_ratio = unit == "%" && dist.and_then(|d| d.get("percentile50")).and_then(|v| v.as_f64()).map(|m| m <= 1.0).unwrap_or(false);
            let scale = if is_ratio { 100.0 } else { 1.0 };
            let api_val = if is_ratio { val / 100.0 } else { val };

            let peer_p = estimate_percentile(api_val, dist, lower_better);
            if let Some(p) = peer_p {
                valid_ps.push(p);
            }
            let fmt = |v: f64| if key == "kda" { round2(v) } else { round1(v) };
            let peer_med = dist.and_then(|d| d.get("percentile50")).and_then(|v| v.as_f64()).map(|v| fmt(v * scale));
            let peer_avg = dist.and_then(|d| d.get("avg")).and_then(|v| v.as_f64()).map(|v| fmt(v * scale));
            let p75_k = if lower_better { "percentile25" } else { "percentile75" };
            let peer_top25 = dist.and_then(|d| d.get(p75_k)).and_then(|v| v.as_f64()).map(|v| fmt(v * scale));

            let delta_abs = peer_med.map(|m| round2(val - m));
            let delta_pct = peer_med.filter(|&m| m > 0.0).map(|m| round1(100.0 * (val - m) / m));

            let row = json!({
                "key": key,
                "label": label,
                "unit": unit,
                "lower_is_better": lower_better,
                "player_value": fmt(val),
                "peer_median": peer_med,
                "peer_avg": peer_avg,
                "peer_top25": peer_top25,
                "delta": delta_abs,
                "delta_pct": delta_pct,
                "percentile": peer_p,
                "radar_a": round1(peer_p.unwrap_or(50.0)),
                "radar_b": 50.0,
            });
            if let Some(p) = peer_p {
                if p >= 60.0 {
                    ahead.push(row.clone());
                } else if p <= 42.0 {
                    behind.push(row.clone());
                }
            }
            rows.push(row);
        }

        ahead.sort_by(|a, b| val_f64(b, "percentile").partial_cmp(&val_f64(a, "percentile")).unwrap_or(std::cmp::Ordering::Equal));
        behind.sort_by(|a, b| val_f64(a, "percentile").partial_cmp(&val_f64(b, "percentile")).unwrap_or(std::cmp::Ordering::Equal));
        ahead.truncate(3);
        behind.truncate(3);

        let overall_p = if valid_ps.is_empty() {
            50.0
        } else {
            round1(valid_ps.iter().sum::<f64>() / valid_ps.len() as f64)
        };

        Ok(json!({
            "account_id": account_id,
            "days": days,
            "radius_subranks": radius,
            "profile": {
                "account_id": account_id,
                "personaname": prof.and_then(|p| p.get("personaname")).and_then(|v| v.as_str()).map(str::to_string).unwrap_or_else(|| format!("Player {account_id}")),
                "avatar": prof.and_then(|p| p.get("avatarfull").or_else(|| p.get("avatarmedium")).or_else(|| p.get("avatar"))).cloned().unwrap_or(Value::Null),
                "rank": rank_decoded,
            },
            "peer_range": {
                "min_badge": min_b,
                "max_badge": max_b,
                "min_label": min_rk.label,
                "max_label": max_rk.label,
                "label": format!("{} – {}", min_rk.label, max_rk.label),
            },
            "selected_hero": selected_hero_meta,
            "available_heroes": available_heroes,
            "matches_sample": val_i64(&player_metrics, "matches_played"),
            "win_rate": val_f64(&player_metrics, "win_rate"),
            "overall_percentile": overall_p,
            "metrics": rows,
            "ahead_of_peers": ahead,
            "behind_peers": behind,
        }))
    }

    // -- 4. Head-to-Head Player Comparison --------------------------------

    pub async fn build_player_comparison(
        &self,
        account_a: u32,
        account_b: u32,
        hero_id: Option<u32>,
        days: i64,
    ) -> Result<Value, ApiError> {
        let min_ts = (now_unix_f64() as i64) - days * 86400;
        let hero_filter = hero_id.filter(|&h| h > 0).map(|h| vec![h]);
        let pair = [account_a, account_b];

        let (heroes_map, ranks_map, profiles, ranks, stats_rows) = tokio::try_join!(
            self.api.get_heroes(),
            self.api.get_ranks(),
            self.api.get_steam_profiles(&pair),
            self.api.get_player_ranks(&pair, false),
            self.api.get_player_hero_stats(&pair, hero_filter.as_deref(), Some(min_ts)),
        )?;

        let mut rows_a: Vec<Value> = stats_rows.iter().filter(|r| val_u32(r, "account_id") == account_a).cloned().collect();
        let mut rows_b: Vec<Value> = stats_rows.iter().filter(|r| val_u32(r, "account_id") == account_b).cloned().collect();

        if rows_a.is_empty() || rows_b.is_empty() {
            let all_rows = self.api.get_player_hero_stats(&pair, hero_filter.as_deref(), None).await?;
            if rows_a.is_empty() {
                rows_a = all_rows.iter().filter(|r| val_u32(r, "account_id") == account_a).cloned().collect();
            }
            if rows_b.is_empty() {
                rows_b = all_rows.iter().filter(|r| val_u32(r, "account_id") == account_b).cloned().collect();
            }
        }

        let pack_player = |aid: u32, rows: &[Value]| -> Value {
            let prof = profiles.get(&aid);
            let rk = ranks.get(&aid);
            let mut sorted: Vec<&Value> = rows.iter().collect();
            sorted.sort_by_key(|r| std::cmp::Reverse(val_i64(r, "matches_played")));
            let summary = aggregate_hero_stats_rows(&sorted);
            let rank_decoded = resolve_player_rank(rk, prof, Some(&summary), &ranks_map);
            let top_heroes: Vec<Value> = sorted.iter().take(5).map(|r| hero_row_to_summary(r, &heroes_map)).collect();
            json!({
                "account_id": aid,
                "personaname": prof.and_then(|p| p.get("personaname")).and_then(|v| v.as_str()).map(str::to_string).unwrap_or_else(|| format!("Player {aid}")),
                "avatar": prof.and_then(|p| p.get("avatarfull").or_else(|| p.get("avatarmedium")).or_else(|| p.get("avatar"))).cloned().unwrap_or(Value::Null),
                "rank": rank_decoded,
                "summary": summary,
                "top_heroes": top_heroes,
            })
        };

        let pa = pack_player(account_a, &rows_a);
        let pb = pack_player(account_b, &rows_b);

        let ha: HashSet<u32> = rows_a.iter().map(|r| val_u32(r, "hero_id")).collect();
        let hb: HashSet<u32> = rows_b.iter().map(|r| val_u32(r, "hero_id")).collect();
        let mut shared_ids: Vec<u32> = ha.intersection(&hb).copied().collect();
        shared_ids.sort_unstable();
        let shared_heroes: Vec<Value> = shared_ids
            .into_iter()
            .map(|hid| {
                let h = heroes_map.get(&hid);
                json!({
                    "hero_id": hid,
                    "hero_name": h.and_then(|v| v.get("name")).and_then(|v| v.as_str()).unwrap_or("Hero"),
                    "hero_icon": h.and_then(|v| v.get("icon")).cloned().unwrap_or(Value::Null),
                })
            })
            .collect();

        let dims = [
            ("win_rate", "Win Rate", "%", false, 70.0),
            ("kda", "KDA", "", false, 5.0),
            ("networth_per_min", "Souls / Min", "/m", false, 1400.0),
            ("damage_per_min", "Hero Dmg / Min", "/m", false, 1300.0),
            ("obj_damage_per_min", "Obj Dmg / Min", "/m", false, 450.0),
            ("deaths_per_match", "Deaths / Match", "", true, 12.0),
            ("accuracy", "Accuracy", "%", false, 65.0),
            ("denies_per_match", "Denies / Match", "", false, 12.0),
        ];

        let mut breakdown = Vec::new();
        let mut a_wins = 0;
        let mut b_wins = 0;
        for (key, label, unit, lower_better, cap) in dims {
            let va = pa.pointer(&format!("/summary/{key}")).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let vb = pb.pointer(&format!("/summary/{key}")).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let delta = round2(va - vb);
            let winner = if (va - vb).abs() < f64::EPSILON {
                "tie"
            } else if (lower_better && va < vb) || (!lower_better && va > vb) {
                a_wins += 1;
                "a"
            } else {
                b_wins += 1;
                "b"
            };
            let (ra, rb) = if lower_better {
                ((100.0 * (1.0 - va / cap)).clamp(5.0, 100.0), (100.0 * (1.0 - vb / cap)).clamp(5.0, 100.0))
            } else {
                ((100.0 * (va / cap)).clamp(5.0, 100.0), (100.0 * (vb / cap)).clamp(5.0, 100.0))
            };
            breakdown.push(json!({
                "key": key, "label": label, "unit": unit, "lower_is_better": lower_better,
                "value_a": va, "value_b": vb, "delta": delta, "winner": winner,
                "radar_a": round1(ra), "radar_b": round1(rb),
            }));
        }

        Ok(json!({
            "days": days,
            "hero_filter": hero_id.filter(|&h| h > 0).and_then(|h| heroes_map.get(&h)).cloned(),
            "player_a": pa,
            "player_b": pb,
            "shared_heroes": shared_heroes,
            "metrics": breakdown,
            "score": { "a": a_wins, "b": b_wins },
        }))
    }

    // -- 5. Post-Match Deep Dive ------------------------------------------

    pub async fn build_match_detail(
        &self,
        match_id: u64,
        focus_account_id: Option<u32>,
    ) -> Result<Value, ApiError> {
        let (heroes_map, ranks_map, items_map, raw) = tokio::try_join!(
            self.api.get_heroes(),
            self.api.get_ranks(),
            self.api.get_items(),
            self.api.get_match_metadata(match_id),
        )?;

        let info = raw.get("match_info").filter(|v| v.is_object()).unwrap_or(&raw);
        let raw_players = info.get("players").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let account_ids: Vec<u32> = raw_players.iter().map(|p| val_u32(p, "account_id")).filter(|&id| id > 0).collect();
        let sixty_days_ago = (now_unix_f64() as i64) - 60 * 86400;
        let (profiles_res, player_ranks_res, hero_stats_res) = tokio::join!(
            self.api.get_steam_profiles(&account_ids),
            self.api.get_player_ranks(&account_ids, false),
            self.api.get_player_hero_stats(&account_ids, None, Some(sixty_days_ago)),
        );
        let profiles = profiles_res.unwrap_or_default();
        let player_ranks = player_ranks_res.unwrap_or_default();
        let hero_stats_rows = hero_stats_res.unwrap_or_default();
        let mut stats_by_acct: HashMap<u32, Vec<&Value>> = HashMap::new();
        for row in &hero_stats_rows {
            stats_by_acct.entry(val_u32(row, "account_id")).or_default().push(row);
        }

        let duration_s = info
            .get("duration_s")
            .or_else(|| info.get("match_duration_s"))
            .and_then(|v| v.as_i64())
            .unwrap_or(60)
            .max(60);
        let duration_m = (duration_s as f64) / 60.0;

        // Build reverse class_name -> item metadata lookup for friendly ability/item damage names
        let mut items_by_class: HashMap<String, &Value> = HashMap::new();
        for imeta in items_map.values() {
            if let Some(cn) = imeta.get("class_name").and_then(|v| v.as_str()) {
                if !cn.is_empty() {
                    items_by_class.insert(cn.to_string(), imeta);
                }
            }
        }

        // Pre-index player_slot -> (personaname, hero_name, hero_icon, team) for killer attribution in death_details
        let mut slot_lookup: HashMap<i64, (String, String, Value, i64)> = HashMap::new();
        for p in &raw_players {
            let slot = val_i64(p, "player_slot");
            let aid = val_u32(p, "account_id");
            let hid = val_u32(p, "hero_id");
            let team = val_i64(p, "team");
            let prof = profiles.get(&aid);
            let hmeta = heroes_map.get(&hid);
            let pname = prof
                .and_then(|pr| pr.get("personaname"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| format!("Player {aid}"));
            let hname = hmeta
                .and_then(|v| v.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("Hero")
                .to_string();
            let hicon = hmeta.and_then(|v| v.get("icon")).cloned().unwrap_or(Value::Null);
            if slot > 0 {
                slot_lookup.insert(slot, (pname, hname, hicon, team));
            }
        }

        // Parse per-slot damage_matrix breakdowns (source_details is { stat_type: [...], source_name: [...] })
        let mut dm_by_slot: HashMap<i64, Value> = HashMap::new();
        if let Some(dm) = info.get("damage_matrix") {
            let dealers = dm.get("damage_dealers").and_then(|v| v.as_array());
            let sd_obj = dm.get("source_details");
            let sd_types = sd_obj.and_then(|s| s.get("stat_type")).and_then(|v| v.as_array());
            let sd_names = sd_obj.and_then(|s| s.get("source_name")).and_then(|v| v.as_array());

            let prettify_source = |raw_name: &str| -> (String, Value) {
                if let Some(im) = items_by_class.get(raw_name) {
                    let nm = im
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or(raw_name)
                        .to_string();
                    let img = im.get("image").cloned().unwrap_or(Value::Null);
                    return (nm, img);
                }
                let cleaned = raw_name
                    .trim_start_matches("ability_")
                    .trim_start_matches("upgrade_")
                    .trim_start_matches("citadel_weapon_")
                    .trim_start_matches("Citadel_Graph_CrowdControl_")
                    .trim_start_matches("Citadel_Graph_Mitigation_")
                    .replace("_set2", " Weapon")
                    .replace("_set", " Weapon")
                    .replace('_', " ");
                let titled: String = cleaned
                    .split_whitespace()
                    .map(|w| {
                        let mut c = w.chars();
                        match c.next() {
                            Some(f) => format!("{}{}", f.to_uppercase(), c.as_str()),
                            None => String::new(),
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                (if titled.is_empty() { raw_name.to_string() } else { titled }, Value::Null)
            };

            if let (Some(dealers), Some(sd_types), Some(sd_names)) = (dealers, sd_types, sd_names) {
                for dealer in dealers {
                    let slot = val_i64(dealer, "dealer_player_slot");
                    if slot <= 0 {
                        continue;
                    }
                    let mut bullet = 0i64;
                    let mut ability = 0i64;
                    let mut melee = 0i64;
                    let mut misc = 0i64;
                    let mut dmg_sources: HashMap<String, i64> = HashMap::new();
                    let mut heal_sources: HashMap<String, i64> = HashMap::new();
                    let mut cc_by_kind: HashMap<String, i64> = HashMap::new();
                    let mut cc_total_ms = 0i64;
                    let mut mit_by_kind: HashMap<String, i64> = HashMap::new();
                    let mut mit_total = 0i64;

                    if let Some(sources) = dealer.get("damage_sources").and_then(|v| v.as_array()) {
                        for src in sources {
                            let sidx = val_i64(src, "source_details_index") as usize;
                            let stat_type = sd_types.get(sidx).and_then(|v| v.as_i64()).unwrap_or(-1);
                            let sname = sd_names.get(sidx).and_then(|v| v.as_str()).unwrap_or("");
                            let mut sum_val = 0i64;
                            if let Some(targets) = src.get("damage_to_players").and_then(|v| v.as_array()) {
                                for tgt in targets {
                                    if val_i64(tgt, "target_player_slot") <= 0 {
                                        continue;
                                    }
                                    let latest_val = tgt
                                        .get("damage")
                                        .and_then(|v| v.as_array())
                                        .and_then(|a| a.last())
                                        .and_then(|v| v.as_i64())
                                        .unwrap_or(0);
                                    sum_val += latest_val;
                                }
                            }
                            if sum_val <= 0 {
                                continue;
                            }
                            match stat_type {
                                0 => match sname {
                                    "Bullet" => bullet += sum_val,
                                    "Ability" => ability += sum_val,
                                    "Melee" => melee += sum_val,
                                    "Misc" | "UnknownAbility" => misc += sum_val,
                                    other if !other.is_empty() => {
                                        *dmg_sources.entry(other.to_string()).or_insert(0) += sum_val;
                                    }
                                    _ => {}
                                },
                                1 => {
                                    if !sname.is_empty() {
                                        *heal_sources.entry(sname.to_string()).or_insert(0) += sum_val;
                                    }
                                }
                                6 => {
                                    cc_total_ms += sum_val;
                                    let k = sname
                                        .trim_start_matches("Citadel_Graph_CrowdControl_")
                                        .to_string();
                                    *cc_by_kind.entry(if k.is_empty() { "CC".into() } else { k }).or_insert(0) += sum_val;
                                }
                                7 => {
                                    mit_total += sum_val;
                                    let k = sname
                                        .trim_start_matches("Citadel_Graph_Mitigation_")
                                        .to_string();
                                    *mit_by_kind.entry(if k.is_empty() { "Resist".into() } else { k }).or_insert(0) += sum_val;
                                }
                                _ => {}
                            }
                        }
                    }

                    // If Valve didn't emit explicit "Bullet" bucket, infer weapon damage from citadel_weapon_* sources
                    if bullet == 0 {
                        let weapon_sum: i64 = dmg_sources
                            .iter()
                            .filter(|(k, _)| k.starts_with("citadel_weapon_"))
                            .map(|(_, v)| *v)
                            .sum();
                        bullet = weapon_sum;
                    }
                    let total = (bullet + ability + melee + misc).max(0);
                    let denom = total.max(1) as f64;

                    let mut top_dmg: Vec<(String, i64)> = dmg_sources.into_iter().collect();
                    top_dmg.sort_by_key(|(_, v)| std::cmp::Reverse(*v));
                    let top_sources: Vec<Value> = top_dmg
                        .into_iter()
                        .take(8)
                        .map(|(raw, val)| {
                            let (label, image) = prettify_source(&raw);
                            json!({
                                "raw": raw,
                                "name": label,
                                "image": image,
                                "damage": val,
                                "pct": round1(100.0 * (val as f64) / denom),
                            })
                        })
                        .collect();

                    let mut top_heal: Vec<(String, i64)> = heal_sources.into_iter().collect();
                    top_heal.sort_by_key(|(_, v)| std::cmp::Reverse(*v));
                    let healing_sources: Vec<Value> = top_heal
                        .into_iter()
                        .take(5)
                        .map(|(raw, val)| {
                            let (label, image) = prettify_source(&raw);
                            json!({ "name": label, "image": image, "healing": val })
                        })
                        .collect();

                    let mut cc_list: Vec<(String, i64)> = cc_by_kind.into_iter().collect();
                    cc_list.sort_by_key(|(_, v)| std::cmp::Reverse(*v));
                    let cc_breakdown: Vec<Value> = cc_list
                        .into_iter()
                        .map(|(k, ms)| json!({ "kind": k, "seconds": round1((ms as f64) / 1000.0) }))
                        .collect();

                    let mut mit_list: Vec<(String, i64)> = mit_by_kind.into_iter().collect();
                    mit_list.sort_by_key(|(_, v)| std::cmp::Reverse(*v));
                    let mitigation_breakdown: Vec<Value> = mit_list
                        .into_iter()
                        .map(|(k, v)| json!({ "kind": k, "amount": v }))
                        .collect();

                    dm_by_slot.insert(
                        slot,
                        json!({
                            "bullet": bullet,
                            "ability": ability,
                            "melee": melee,
                            "misc": misc,
                            "total": total,
                            "bullet_pct": round1(100.0 * (bullet as f64) / denom),
                            "ability_pct": round1(100.0 * (ability as f64) / denom),
                            "melee_pct": round1(100.0 * (melee as f64) / denom),
                            "cc_seconds": round1((cc_total_ms as f64) / 1000.0),
                            "cc_breakdown": cc_breakdown,
                            "mitigated_total": mit_total,
                            "mitigation_breakdown": mitigation_breakdown,
                            "top_sources": top_sources,
                            "healing_sources": healing_sources,
                        }),
                    );
                }
            }
        }

        let mut team_nw_timeline: BTreeMap<i64, [i64; 2]> = BTreeMap::new();
        let mut lobby_nw_by_min: BTreeMap<i64, (i64, i64)> = BTreeMap::new();
        let mut parsed_players = Vec::new();

        for p in &raw_players {
            let aid = val_u32(p, "account_id");
            let hid = val_u32(p, "hero_id");
            let team = val_i64(p, "team");
            let slot = val_i64(p, "player_slot");
            let stats_arr = p.get("stats").and_then(|v| v.as_array());
            let final_st = stats_arr.and_then(|a| a.last());

            let mut personal_nw_series: Vec<Value> = Vec::new();
            if let Some(arr) = stats_arr {
                for st in arr {
                    let ts = val_i64(st, "time_stamp_s");
                    let nw = val_i64(st, "net_worth");
                    let bucket = (ts / 60) * 60;
                    let entry = team_nw_timeline.entry(bucket).or_insert([0, 0]);
                    if team == 0 || team == 1 {
                        entry[team as usize] += nw;
                    }
                    let lentry = lobby_nw_by_min.entry(bucket / 60).or_insert((0, 0));
                    lentry.0 += nw;
                    lentry.1 += 1;
                    personal_nw_series.push(json!({
                        "minute": bucket / 60,
                        "net_worth": nw,
                        "kills": val_i64(st, "kills"),
                        "deaths": val_i64(st, "deaths"),
                        "player_damage": val_i64(st, "player_damage"),
                    }));
                }
            }

            let kills = p.get("kills").and_then(|v| v.as_i64()).or_else(|| final_st.map(|s| val_i64(s, "kills"))).unwrap_or(0);
            let deaths = p.get("deaths").and_then(|v| v.as_i64()).or_else(|| final_st.map(|s| val_i64(s, "deaths"))).unwrap_or(0);
            let assists = p.get("assists").and_then(|v| v.as_i64()).or_else(|| final_st.map(|s| val_i64(s, "assists"))).unwrap_or(0);
            let net_worth = p.get("net_worth").and_then(|v| v.as_i64()).or_else(|| final_st.map(|s| val_i64(s, "net_worth"))).unwrap_or(0);
            let last_hits = p.get("last_hits").and_then(|v| v.as_i64()).or_else(|| final_st.map(|s| val_i64(s, "creep_kills"))).unwrap_or(0);
            let denies = p.get("denies").and_then(|v| v.as_i64()).or_else(|| final_st.map(|s| val_i64(s, "denies"))).unwrap_or(0);
            let player_damage = final_st.map(|s| val_i64(s, "player_damage")).unwrap_or(0);
            let boss_damage = final_st.map(|s| val_i64(s, "boss_damage")).unwrap_or(0);
            let creep_damage = final_st.map(|s| val_i64(s, "creep_damage")).unwrap_or(0);
            let neutral_damage = final_st.map(|s| val_i64(s, "neutral_damage")).unwrap_or(0);
            let damage_taken = final_st.map(|s| val_i64(s, "player_damage_taken")).unwrap_or(0);
            let damage_mitigated = final_st.map(|s| val_i64(s, "damage_mitigated")).unwrap_or(0);
            let healing = final_st.map(|s| val_i64(s, "player_healing")).unwrap_or(0);
            let heal_prevented = final_st.map(|s| val_i64(s, "heal_prevented")).unwrap_or(0);
            let barriering = final_st.map(|s| val_i64(s, "player_barriering")).unwrap_or(0);
            let hero_level = final_st.map(|s| val_i64(s, "level")).filter(|&l| l > 0).unwrap_or_else(|| val_i64(p, "level"));

            // Souls breakdown from final stats snapshot
            let souls_breakdown = if let Some(st) = final_st {
                let lane_creeps = val_i64(st, "gold_lane_creep");
                let lane_orbs = val_i64(st, "gold_lane_creep_orbs");
                let player_kills_assists = val_i64(st, "gold_player") + val_i64(st, "gold_player_orbs");
                let neutrals = val_i64(st, "gold_neutral_creep") + val_i64(st, "gold_neutral_creep_orbs");
                let bosses = val_i64(st, "gold_boss") + val_i64(st, "gold_boss_orb");
                let treasure = val_i64(st, "gold_treasure");
                let denied_gold = val_i64(st, "gold_denied");
                let death_loss = val_i64(st, "gold_death_loss");

                // Refine Kills vs Assists split from gold_sources if available (1=kills, 6=assists)
                let mut kills_gold = 0i64;
                let mut assists_gold = 0i64;
                if let Some(gs) = st.get("gold_sources").and_then(|v| v.as_array()) {
                    for g in gs {
                        match val_i64(g, "source") {
                            1 => kills_gold += val_i64(g, "gold") + val_i64(g, "gold_orbs"),
                            6 => assists_gold += val_i64(g, "gold") + val_i64(g, "gold_orbs"),
                            _ => {}
                        }
                    }
                }
                let tracked_sum = lane_creeps + lane_orbs + player_kills_assists + neutrals + bosses + treasure + denied_gold;
                let other = (net_worth - tracked_sum).max(0);
                let total_earned = (tracked_sum + other).max(1) as f64;
                json!({
                    "total_net_worth": net_worth,
                    "lane_creeps": lane_creeps,
                    "lane_orbs": lane_orbs,
                    "hero_kills_assists": player_kills_assists,
                    "kills_gold": kills_gold,
                    "assists_gold": assists_gold,
                    "neutrals": neutrals,
                    "objectives": bosses,
                    "crates_urn": treasure,
                    "denies_gold": denied_gold,
                    "other": other,
                    "death_loss": death_loss,
                    "creep_kills": val_i64(st, "creep_kills"),
                    "possible_creeps": val_i64(st, "possible_creeps"),
                    "neutral_kills": val_i64(st, "neutral_kills"),
                    "segments": [
                        { "key": "lane_creeps", "label": "Lane Troopers", "amount": lane_creeps, "pct": round1(100.0 * lane_creeps as f64 / total_earned), "color": "#eab044" },
                        { "key": "lane_orbs", "label": "Soul Orbs", "amount": lane_orbs, "pct": round1(100.0 * lane_orbs as f64 / total_earned), "color": "#38bdf8" },
                        { "key": "kills", "label": "Kills & Assists", "amount": player_kills_assists, "pct": round1(100.0 * player_kills_assists as f64 / total_earned), "color": "#f87171" },
                        { "key": "neutrals", "label": "Jungle Camps", "amount": neutrals, "pct": round1(100.0 * neutrals as f64 / total_earned), "color": "#34d399" },
                        { "key": "objectives", "label": "Objectives & Boss", "amount": bosses, "pct": round1(100.0 * bosses as f64 / total_earned), "color": "#a855f7" },
                        { "key": "crates_urn", "label": "Urn & Crates", "amount": treasure + denied_gold + other, "pct": round1(100.0 * (treasure + denied_gold + other) as f64 / total_earned), "color": "#94a3b8" },
                    ],
                })
            } else {
                Value::Null
            };

            let combat_extras = if let Some(st) = final_st {
                json!({
                    "damage_taken": damage_taken,
                    "damage_mitigated": damage_mitigated,
                    "creep_damage": creep_damage,
                    "neutral_damage": neutral_damage,
                    "heal_prevented": heal_prevented,
                    "barriering": barriering,
                    "bullet_kills": val_i64(st, "bullet_kills"),
                    "ability_kills": val_i64(st, "ability_kills"),
                    "melee_kills": val_i64(st, "melee_kills"),
                    "headshot_kills": val_i64(st, "headshot_kills"),
                    "weapon_power": val_i64(st, "weapon_power"),
                    "tech_power": val_i64(st, "tech_power"),
                    "max_health": val_i64(st, "max_health"),
                })
            } else {
                Value::Null
            };

            // Item purchase timeline (both active final build AND full chronological buy/sell history)
            let mut bought_items = Vec::new();
            let mut item_timeline = Vec::new();
            let mut seen_items = HashSet::new();
            if let Some(items) = p.get("items").and_then(|v| v.as_array()) {
                for it in items {
                    let iid = val_u32(it, "item_id");
                    if iid == 0 {
                        continue;
                    }
                    let Some(imeta) = items_map.get(&iid) else { continue; };
                    if imeta.get("type").and_then(|v| v.as_str()) != Some("upgrade") {
                        continue;
                    }
                    let buy_s = val_i64(it, "game_time_s");
                    let sold_s = val_i64(it, "sold_time_s");
                    let item_obj = json!({
                        "id": iid,
                        "name": imeta.get("name"),
                        "slot": imeta.get("item_slot_type"),
                        "tier": imeta.get("item_tier"),
                        "image": imeta.get("image"),
                        "game_time_s": buy_s,
                        "sold_time_s": sold_s,
                    });
                    item_timeline.push(item_obj.clone());
                    if sold_s == 0 && seen_items.insert(iid) {
                        bought_items.push(item_obj);
                    }
                }
            }
            bought_items.sort_by_key(|x| val_i64(x, "game_time_s"));
            bought_items.truncate(12);
            item_timeline.sort_by_key(|x| val_i64(x, "game_time_s"));

            // Per-player death details log
            let mut death_log: Vec<Value> = Vec::new();
            if let Some(dds) = p.get("death_details").and_then(|v| v.as_array()) {
                for dd in dds {
                    let kslot = val_i64(dd, "killer_player_slot");
                    let (killer_name, killer_hero, killer_icon) = slot_lookup
                        .get(&kslot)
                        .map(|(pn, hn, hi, _)| (pn.clone(), hn.clone(), hi.clone()))
                        .unwrap_or_else(|| ("Objective / Trooper".to_string(), "Map".to_string(), Value::Null));
                    death_log.push(json!({
                        "game_time_s": val_i64(dd, "game_time_s"),
                        "time_to_kill_s": round1(val_f64(dd, "time_to_kill_s")),
                        "death_duration_s": val_i64(dd, "death_duration_s"),
                        "killer_name": killer_name,
                        "killer_hero": killer_hero,
                        "killer_icon": killer_icon,
                    }));
                }
            }
            death_log.sort_by_key(|d| val_i64(d, "game_time_s"));

            let prof = profiles.get(&aid);
            let rk = player_ranks.get(&aid);
            let acct_rows = stats_by_acct.get(&aid).map(Vec::as_slice).unwrap_or(&[]);
            let overall_60d = aggregate_hero_stats_rows(acct_rows);
            let player_rank = resolve_player_rank(rk, prof, Some(&overall_60d), &ranks_map);
            let hmeta = heroes_map.get(&hid);
            let spm = round1((net_worth as f64) / duration_m);
            let dpm = round1((player_damage as f64) / duration_m);
            let odpm = round1((boss_damage as f64) / duration_m);
            let won = info.get("winning_team").and_then(|v| v.as_i64()) == Some(team);
            let perf = compute_match_grade(
                kills,
                deaths,
                assists,
                spm,
                (last_hits as f64) / (duration_m / 10.0),
                denies,
                Some(dpm),
                Some(odpm),
                won,
            );
            let dm_entry = dm_by_slot.get(&slot).cloned().unwrap_or(Value::Null);

            parsed_players.push(json!({
                "account_id": aid,
                "player_slot": slot,
                "is_self": focus_account_id == Some(aid),
                "personaname": prof.and_then(|pr| pr.get("personaname")).and_then(|v| v.as_str()).map(str::to_string).unwrap_or_else(|| format!("Player {aid}")),
                "avatar": prof.and_then(|pr| pr.get("avatar")).cloned().unwrap_or(Value::Null),
                "team": team,
                "assigned_lane": val_i64(p, "assigned_lane"),
                "level": hero_level,
                "hero_id": hid,
                "hero_name": hmeta.and_then(|v| v.get("name")).and_then(|v| v.as_str()).unwrap_or("Hero"),
                "hero_icon": hmeta.and_then(|v| v.get("icon")).cloned().unwrap_or(Value::Null),
                "rank": player_rank,
                "kills": kills,
                "deaths": deaths,
                "assists": assists,
                "kda": round2(((kills + assists) as f64) / (deaths.max(1) as f64)),
                "net_worth": net_worth,
                "souls_per_min": spm,
                "last_hits": last_hits,
                "denies": denies,
                "player_damage": player_damage,
                "damage_per_min": dpm,
                "boss_damage": boss_damage,
                "healing": healing,
                "damage_taken": damage_taken,
                "performance": perf,
                "souls_breakdown": souls_breakdown,
                "combat_extras": combat_extras,
                "damage_breakdown": dm_entry,
                "items": bought_items,
                "item_timeline": item_timeline,
                "death_log": death_log,
                "nw_series": personal_nw_series,
            }));
        }

        // Objective & Mid-Boss timeline events
        let objective_label = |oid: i64| -> &'static str {
            match oid {
                0 => "Patron",
                1..=4 => "Guardian",
                5..=8 => "Walker",
                9 | 10 => "Base Guardians",
                11 | 12 => "Shrine",
                13..=16 => "Base Defense",
                _ => "Objective",
            }
        };
        let mut match_events: Vec<Value> = Vec::new();
        let mut team_objectives_taken = [0i64, 0i64];
        let mut team_mid_bosses = [0i64, 0i64];

        if let Some(objs) = info.get("objectives").and_then(|v| v.as_array()) {
            for o in objs {
                let t_s = val_i64(o, "destroyed_time_s");
                if t_s <= 0 {
                    continue;
                }
                let lost_team = val_i64(o, "team");
                let taker_team = if lost_team == 0 { 1 } else { 0 };
                if taker_team == 0 || taker_team == 1 {
                    team_objectives_taken[taker_team as usize] += 1;
                }
                let oid = val_i64(o, "team_objective_id");
                let olabel = objective_label(oid);
                let taker_name = if taker_team == 0 { "Hidden King" } else { "Archmother" };
                let victim_name = if lost_team == 0 { "Hidden King" } else { "Archmother" };
                match_events.push(json!({
                    "time_s": t_s,
                    "minute": t_s / 60,
                    "kind": "objective",
                    "team": taker_team,
                    "title": format!("{taker_name} destroyed {victim_name} {olabel}"),
                    "detail": format!("{} obj dmg", val_i64(o, "player_damage") + val_i64(o, "creep_damage")),
                }));
            }
        }
        if let Some(mbs) = info.get("mid_boss").and_then(|v| v.as_array()) {
            for mb in mbs {
                let t_s = val_i64(mb, "destroyed_time_s");
                if t_s <= 0 {
                    continue;
                }
                let claimed = val_i64(mb, "team_claimed");
                let killed = val_i64(mb, "team_killed");
                if claimed == 0 || claimed == 1 {
                    team_mid_bosses[claimed as usize] += 1;
                }
                let claimer_name = if claimed == 0 { "Hidden King" } else { "Archmother" };
                let stolen = claimed != killed;
                match_events.push(json!({
                    "time_s": t_s,
                    "minute": t_s / 60,
                    "kind": "mid_boss",
                    "team": claimed,
                    "title": if stolen {
                        format!("{claimer_name} STOLE Rejuvenator (Mid-Boss)!")
                    } else {
                        format!("{claimer_name} claimed Mid-Boss Rejuvenator")
                    },
                    "detail": "Major teamfight objective",
                }));
            }
        }
        match_events.sort_by_key(|e| val_i64(e, "time_s"));

        // Focus player's top-level damage_breakdown (kept for backwards compatibility)
        let focus_player_opt = focus_account_id
            .and_then(|fid| parsed_players.iter().find(|p| val_u32(p, "account_id") == fid))
            .or_else(|| parsed_players.first());
        let damage_breakdown = focus_player_opt
            .and_then(|p| p.get("damage_breakdown"))
            .cloned()
            .unwrap_or(Value::Null);

        let mut lobby_ranks = serde_json::Map::new();
        if let Some(focus) = focus_account_id {
            for (field, label) in [
                ("net_worth", "souls_rank"),
                ("player_damage", "damage_rank"),
                ("boss_damage", "objective_rank"),
                ("kda", "kda_rank"),
                ("healing", "healing_rank"),
            ] {
                let mut sorted: Vec<&Value> = parsed_players.iter().collect();
                sorted.sort_by(|a, b| val_f64(b, field).partial_cmp(&val_f64(a, field)).unwrap_or(std::cmp::Ordering::Equal));
                if let Some(pos) = sorted.iter().position(|pl| val_u32(pl, "account_id") == focus) {
                    lobby_ranks.insert(label.into(), json!(pos + 1));
                }
            }
        }

        let mut team0: Vec<Value> = parsed_players.iter().filter(|p| val_i64(p, "team") == 0).cloned().collect();
        let mut team1: Vec<Value> = parsed_players.iter().filter(|p| val_i64(p, "team") == 1).cloned().collect();
        team0.sort_by_key(|p| std::cmp::Reverse(val_i64(p, "net_worth")));
        team1.sort_by_key(|p| std::cmp::Reverse(val_i64(p, "net_worth")));

        let sum_team = |players: &[Value], team_idx: usize| -> Value {
            json!({
                "kills": players.iter().map(|p| val_i64(p, "kills")).sum::<i64>(),
                "deaths": players.iter().map(|p| val_i64(p, "deaths")).sum::<i64>(),
                "assists": players.iter().map(|p| val_i64(p, "assists")).sum::<i64>(),
                "net_worth": players.iter().map(|p| val_i64(p, "net_worth")).sum::<i64>(),
                "player_damage": players.iter().map(|p| val_i64(p, "player_damage")).sum::<i64>(),
                "boss_damage": players.iter().map(|p| val_i64(p, "boss_damage")).sum::<i64>(),
                "healing": players.iter().map(|p| val_i64(p, "healing")).sum::<i64>(),
                "objectives": team_objectives_taken[team_idx],
                "mid_bosses": team_mid_bosses[team_idx],
            })
        };

        let team0_totals = sum_team(&team0, 0);
        let team1_totals = sum_team(&team1, 1);

        let timeline: Vec<Value> = team_nw_timeline
            .into_iter()
            .filter(|(_, vals)| vals[0] > 0 || vals[1] > 0)
            .map(|(ts, vals)| {
                let min = ts / 60;
                let avg_player_nw = lobby_nw_by_min
                    .get(&min)
                    .map(|(sum, cnt)| sum / (*cnt).max(1))
                    .unwrap_or(0);
                json!({
                    "minute": min,
                    "team0_nw": vals[0],
                    "team1_nw": vals[1],
                    "diff": vals[0] - vals[1],
                    "lobby_avg_nw": avg_player_nw,
                })
            })
            .collect();

        let winning_team = info.get("winning_team").and_then(|v| v.as_i64()).unwrap_or(-1);

        // Attach per-player Match Coach report so switching "Inspect Player" coaches anyone in the lobby
        for pl in &mut team0 {
            let coach = build_match_coach_report(
                pl,
                &parsed_players,
                &team0_totals,
                &team1_totals,
                &timeline,
                duration_s,
                winning_team == 0,
                &ranks_map,
            );
            if let Some(obj) = pl.as_object_mut() {
                obj.insert("coach".into(), coach);
            }
        }
        for pl in &mut team1 {
            let coach = build_match_coach_report(
                pl,
                &parsed_players,
                &team1_totals,
                &team0_totals,
                &timeline,
                duration_s,
                winning_team == 1,
                &ranks_map,
            );
            if let Some(obj) = pl.as_object_mut() {
                obj.insert("coach".into(), coach);
            }
        }

        let avg_team_rank = |official_field: &str, members: &[Value]| -> Option<DecodedRank> {
            if let Some(b) = info.get(official_field).and_then(|v| v.as_u64()).filter(|&b| b > 0) {
                return Some(decode_badge(b as u32, Some(&ranks_map)));
            }
            let srs: Vec<i64> = members
                .iter()
                .filter_map(|p| p.pointer("/rank/rating").and_then(|v| v.as_i64()))
                .filter(|&sr| sr > 0)
                .collect();
            if srs.is_empty() {
                return None;
            }
            let avg_sr = (srs.iter().sum::<i64>() as f64 / srs.len() as f64).round() as i64;
            let mut d = decode_badge(sr_to_badge(avg_sr), Some(&ranks_map));
            d.label = format!("~{} (Est.)", d.label);
            d.rating = Some(avg_sr);
            d.is_estimated = true;
            d.rating_source = "estimated_mmr".to_string();
            Some(d)
        };
        let b0 = avg_team_rank("average_badge_team0", &team0);
        let b1 = avg_team_rank("average_badge_team1", &team1);
        if let Some(focus_id) = focus_account_id {
            if let Some(fp) = parsed_players.iter().find(|pl| val_u32(pl, "account_id") == focus_id) {
                let entry = json!({
                    "match_id": match_id,
                    "start_time": val_i64(info, "start_time"),
                    "match_duration_s": duration_s,
                    "hero_id": val_u32(fp, "hero_id"),
                    "player_team": val_i64(fp, "team"),
                    "match_result": winning_team,
                    "player_kills": val_i64(fp, "kills"),
                    "player_deaths": val_i64(fp, "deaths"),
                    "player_assists": val_i64(fp, "assists"),
                    "net_worth": val_i64(fp, "net_worth"),
                    "last_hits": val_i64(fp, "last_hits"),
                    "denies": val_i64(fp, "denies"),
                    "hero_level": val_i64(fp, "level"),
                });
                self.db.upsert_local_match(focus_id, match_id, &entry);
            }
        }

        Ok(json!({
            "match_id": match_id,
            "start_time": info.get("start_time"),
            "duration_s": duration_s,
            "winning_team": info.get("winning_team"),
            "team0_avg_rank": b0,
            "team1_avg_rank": b1,
            "team0_totals": team0_totals,
            "team1_totals": team1_totals,
            "team0_players": team0,
            "team1_players": team1,
            "timeline": timeline,
            "events": match_events,
            "lobby_ranks": Value::Object(lobby_ranks),
            "damage_breakdown": damage_breakdown,
            "note": self.db.get_match_note(match_id),
        }))
    }

    /// Pull a specific finished match by Match Number into local session history immediately,
    /// triggering Deadlock API's Steam salt lookup if ClickHouse hasn't indexed it yet.
    pub async fn sync_match_for_account(
        &self,
        account_id: u32,
        match_id: u64,
    ) -> Result<Value, ApiError> {
        let detail = match self.build_match_detail(match_id, Some(account_id)).await {
            Ok(d) => d,
            Err(_) => {
                // Trigger Deadlock API's Steam salt fetch, then retry metadata
                let _ = self.api.get_match_salts(match_id).await;
                self.build_match_detail(match_id, Some(account_id)).await?
            }
        };
        let found_self = detail
            .get("team0_players")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .chain(
                detail
                    .get("team1_players")
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten(),
            )
            .any(|p| val_u32(p, "account_id") == account_id);

        Ok(json!({
            "ok": true,
            "match_id": match_id,
            "found_self": found_self,
        }))
    }

    // -- 6. Meta Tier List (Tracklock-style) ------------------------------

    pub async fn build_meta_tier_list(
        &self,
        min_tier: Option<u32>,
        max_tier: Option<u32>,
        days: i64,
    ) -> Result<Value, ApiError> {
        let min_ts = (now_unix_f64() as i64) - days * 86400;
        let min_b = min_tier.map(|t| badge_tier_bounds(t).0);
        let max_b = max_tier.map(|t| badge_tier_bounds(t).1);

        let (heroes_map, rows) = tokio::try_join!(
            self.api.get_heroes(),
            self.api.get_meta_hero_stats(min_b, max_b, Some(min_ts)),
        )?;

        let total_hero_games: i64 = rows.iter().map(|r| val_i64(r, "matches")).sum();
        let est_matches = ((total_hero_games as f64) / 12.0).max(1.0);

        let mut list = Vec::new();
        for r in &rows {
            let hid = val_u32(r, "hero_id");
            let hmeta = heroes_map.get(&hid);
            if hmeta.and_then(|v| v.get("active")).and_then(|v| v.as_bool()) == Some(false) {
                continue;
            }
            let matches = val_i64(r, "matches");
            if matches < 20 {
                continue;
            }
            let wins = val_i64(r, "wins");
            let wr = 100.0 * (wins as f64) / (matches as f64);
            let pick_rate = 100.0 * (matches as f64) / est_matches;
            let kills = val_i64(r, "total_kills") as f64;
            let deaths = val_i64(r, "total_deaths").max(1) as f64;
            let assists = val_i64(r, "total_assists") as f64;
            let kda = (kills + assists) / deaths;
            let avg_nw = (val_i64(r, "total_net_worth") as f64) / (matches as f64);
            let avg_dmg = (val_i64(r, "total_player_damage") as f64) / (matches as f64);
            let avg_obj = (val_i64(r, "total_boss_damage") as f64) / (matches as f64);
            let hits = val_i64(r, "total_shots_hit") as f64;
            let missed = val_i64(r, "total_shots_missed") as f64;
            let acc = if hits + missed > 0.0 {
                100.0 * hits / (hits + missed)
            } else {
                0.0
            };

            let meta_score = (wr - 50.0) * 2.4 + (pick_rate - 12.0).clamp(-6.0, 12.0) * 0.28;
            let (tier_letter, tier_tone) = if meta_score >= 5.2 {
                ("S", "good")
            } else if meta_score >= 2.0 {
                ("A", "amber")
            } else if meta_score >= -1.5 {
                ("B", "sapphire")
            } else if meta_score >= -4.5 {
                ("C", "muted")
            } else {
                ("D", "danger")
            };

            let hmeta = heroes_map.get(&hid);
            list.push(json!({
                "hero_id": hid,
                "hero_name": hmeta.and_then(|v| v.get("name")).and_then(|v| v.as_str()).unwrap_or("Hero"),
                "hero_icon": hmeta.and_then(|v| v.get("icon")).cloned().unwrap_or(Value::Null),
                "tier": tier_letter,
                "tier_tone": tier_tone,
                "meta_score": round2(meta_score),
                "matches": matches,
                "win_rate": round1(wr),
                "pick_rate": round1(pick_rate),
                "kda": round2(kda),
                "avg_net_worth": avg_nw.round() as i64,
                "avg_damage": avg_dmg.round() as i64,
                "avg_obj_damage": avg_obj.round() as i64,
                "accuracy": round1(acc),
            }));
        }

        list.sort_by(|a, b| {
            val_f64(b, "meta_score")
                .partial_cmp(&val_f64(a, "meta_score"))
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        Ok(json!({
            "days": days,
            "min_tier": min_tier,
            "max_tier": max_tier,
            "heroes": list,
        }))
    }

    // -- 7. Hero Meta Guide: Builds, Best Items (WPA), Ability Order, Counters & Synergies --

    pub async fn build_hero_meta_detail(
        &self,
        hero_id: u32,
        min_tier: Option<u32>,
        max_tier: Option<u32>,
        same_lane: bool,
        days: i64,
    ) -> Result<Value, ApiError> {
        let min_ts = (now_unix_f64() as i64) - days * 86400;
        let min_b = min_tier.map(|t| badge_tier_bounds(t).0);
        let max_b = max_tier.map(|t| badge_tier_bounds(t).1);

        let (heroes_map, items_map, item_stats, wpa_stats, ability_max, counters, synergies, builds) = tokio::try_join!(
            self.api.get_heroes(),
            self.api.get_items(),
            self.api.get_item_stats(hero_id, min_b, max_b, Some(min_ts)),
            self.api.get_item_wpa_stats(hero_id, min_b, max_b, Some(min_ts)),
            self.api.get_ability_max_first_stats(hero_id, min_b, max_b, Some(min_ts)),
            self.api.get_hero_counter_stats(min_b, max_b, Some(min_ts), same_lane),
            self.api.get_hero_synergy_stats(min_b, max_b, Some(min_ts), same_lane),
            self.api.get_hero_builds(hero_id, 6),
        )?;

        let mut wpa_by_item: HashMap<u32, &Value> = HashMap::new();
        for w in &wpa_stats {
            wpa_by_item.insert(val_u32(w, "item_id"), w);
        }

        let mut enriched_items = Vec::new();
        for it in &item_stats {
            let iid = val_u32(it, "item_id");
            let Some(imeta) = items_map.get(&iid) else { continue; };
            if imeta.get("type").and_then(|v| v.as_str()) != Some("upgrade") {
                continue;
            }
            let matches = val_i64(it, "matches");
            if matches < 40 {
                continue;
            }
            let wins = val_i64(it, "wins");
            let wr = round1(100.0 * (wins as f64) / (matches as f64));
            let wpa_entry = wpa_by_item.get(&iid);
            // Deadlock API `wpa` is already in percentage points (e.g. 1.68 = +1.68% WPA)
            let wpa_pct = wpa_entry.map(|w| round2(val_f64(w, "wpa")));
            let wpa_purchases = wpa_entry.map(|w| val_i64(w, "purchases")).unwrap_or(0);
            let wpa_grade = wpa_entry
                .and_then(|w| w.get("grade"))
                .and_then(|v| v.as_str())
                .unwrap_or("unclear");

            enriched_items.push(json!({
                "item_id": iid,
                "name": imeta.get("name"),
                "slot": imeta.get("item_slot_type"),
                "tier": imeta.get("item_tier"),
                "image": imeta.get("image"),
                "matches": matches,
                "win_rate": wr,
                "avg_buy_min": round1(val_f64(it, "avg_buy_time_s") / 60.0),
                "wpa_pct": wpa_pct,
                "wpa_grade": wpa_grade,
                "wpa_purchases": wpa_purchases,
            }));
        }

        let mut best_wpa_items: Vec<Value> = enriched_items
            .iter()
            .filter(|x| {
                x.get("wpa_pct").and_then(|v| v.as_f64()).is_some()
                    && (x.get("wpa_grade").and_then(|v| v.as_str()) != Some("unclear")
                        || val_i64(x, "wpa_purchases") >= 500)
            })
            .cloned()
            .collect();
        if best_wpa_items.is_empty() {
            best_wpa_items = enriched_items.clone();
        }
        best_wpa_items.sort_by(|a, b| {
            b.get("wpa_pct")
                .and_then(|v| v.as_f64())
                .unwrap_or(-99.0)
                .partial_cmp(&a.get("wpa_pct").and_then(|v| v.as_f64()).unwrap_or(-99.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        best_wpa_items.truncate(12);

        let mut core_popular_items = enriched_items;
        core_popular_items.sort_by_key(|x| std::cmp::Reverse(val_i64(x, "matches")));
        core_popular_items.truncate(12);

        let total_ab_matches: i64 = ability_max.iter().map(|a| val_i64(a, "matches")).sum::<i64>().max(1);
        let mut abilities: Vec<Value> = ability_max
            .iter()
            .filter_map(|a| {
                let aid = a.get("ability_id").and_then(|v| v.as_u64())? as u32;
                let m = val_i64(a, "matches");
                if m < 10 {
                    return None;
                }
                let w = val_i64(a, "wins");
                let imeta = items_map.get(&aid);
                Some(json!({
                    "ability_id": aid,
                    "name": imeta.and_then(|v| v.get("name")).and_then(|v| v.as_str()).unwrap_or("Ability"),
                    "image": imeta.and_then(|v| v.get("image")).cloned().unwrap_or(Value::Null),
                    "matches": m,
                    "pick_pct": round1(100.0 * (m as f64) / (total_ab_matches as f64)),
                    "win_rate": round1(100.0 * (w as f64) / (m as f64)),
                }))
            })
            .collect();
        abilities.sort_by(|a, b| {
            val_f64(b, "win_rate")
                .partial_cmp(&val_f64(a, "win_rate"))
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let mut matchups: Vec<Value> = counters
            .iter()
            .filter(|c| val_u32(c, "hero_id") == hero_id)
            .filter_map(|c| {
                let enemy_id = val_u32(c, "enemy_hero_id");
                let mp = val_i64(c, "matches_played");
                if mp < 40 || enemy_id == hero_id {
                    return None;
                }
                let wins = val_i64(c, "wins");
                let wr = round1(100.0 * (wins as f64) / (mp as f64));
                let emeta = heroes_map.get(&enemy_id);
                Some(json!({
                    "enemy_hero_id": enemy_id,
                    "hero_name": emeta.and_then(|v| v.get("name")).and_then(|v| v.as_str()).unwrap_or("Hero"),
                    "hero_icon": emeta.and_then(|v| v.get("icon")).cloned().unwrap_or(Value::Null),
                    "matches": mp,
                    "win_rate": wr,
                    "soul_diff": ((val_i64(c, "networth") - val_i64(c, "enemy_networth")) as f64 / (mp as f64)).round() as i64,
                }))
            })
            .collect();

        let mut hardest_counters = matchups.clone();
        hardest_counters.sort_by(|a, b| {
            val_f64(a, "win_rate")
                .partial_cmp(&val_f64(b, "win_rate"))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        hardest_counters.truncate(8);

        matchups.sort_by(|a, b| {
            val_f64(b, "win_rate")
                .partial_cmp(&val_f64(a, "win_rate"))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        matchups.truncate(8);

        let mut best_synergies: Vec<Value> = synergies
            .iter()
            .filter_map(|s| {
                let h1 = val_u32(s, "hero_id1");
                let h2 = val_u32(s, "hero_id2");
                let partner_id = if h1 == hero_id {
                    h2
                } else if h2 == hero_id {
                    h1
                } else {
                    return None;
                };
                let mp = val_i64(s, "matches_played");
                if mp < 40 || partner_id == hero_id {
                    return None;
                }
                let wins = val_i64(s, "wins");
                let wr = round1(100.0 * (wins as f64) / (mp as f64));
                let pmeta = heroes_map.get(&partner_id);
                Some(json!({
                    "partner_hero_id": partner_id,
                    "hero_name": pmeta.and_then(|v| v.get("name")).and_then(|v| v.as_str()).unwrap_or("Hero"),
                    "hero_icon": pmeta.and_then(|v| v.get("icon")).cloned().unwrap_or(Value::Null),
                    "matches": mp,
                    "win_rate": wr,
                }))
            })
            .collect();
        best_synergies.sort_by(|a, b| {
            val_f64(b, "win_rate")
                .partial_cmp(&val_f64(a, "win_rate"))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        best_synergies.truncate(8);

        let top_builds: Vec<Value> = builds
            .iter()
            .filter_map(|b| {
                let hb = b.get("hero_build")?;
                Some(json!({
                    "build_id": hb.get("hero_build_id"),
                    "name": hb.get("name").and_then(|v| v.as_str()).unwrap_or("Untitled Build"),
                    "description": hb.get("description").and_then(|v| v.as_str()).unwrap_or(""),
                    "author_account_id": hb.get("author_account_id"),
                    "weekly_favorites": b.get("num_weekly_favorites").and_then(|v| v.as_i64()).unwrap_or(0),
                    "favorites": b.get("num_favorites").and_then(|v| v.as_i64()).unwrap_or(0),
                    "updated_at": hb.get("last_updated_timestamp"),
                }))
            })
            .collect();

        let hero_meta = heroes_map
            .get(&hero_id)
            .cloned()
            .unwrap_or_else(|| json!({ "id": hero_id, "name": format!("Hero {hero_id}"), "icon": Value::Null }));

        Ok(json!({
            "hero": hero_meta,
            "same_lane": same_lane,
            "days": days,
            "best_wpa_items": best_wpa_items,
            "core_items": core_popular_items,
            "ability_max_first": abilities,
            "hardest_counters": hardest_counters,
            "best_matchups": matchups,
            "best_synergies": best_synergies,
            "top_builds": top_builds,
        }))
    }

    // -- 8. Teammates & Nemesis Tracker -----------------------------------

    pub async fn build_social_report(&self, account_id: u32, min_matches: u32) -> Result<Value, ApiError> {
        let (ranks_map, mut mates, mut enemies) = tokio::try_join!(
            self.api.get_ranks(),
            self.api.get_mate_stats(account_id, min_matches.max(2)),
            self.api.get_enemy_stats(account_id, min_matches.max(2)),
        )?;

        mates.sort_by_key(|r| std::cmp::Reverse(val_i64(r, "matches_played")));
        enemies.sort_by_key(|r| std::cmp::Reverse(val_i64(r, "matches_played")));
        mates.truncate(20);
        enemies.truncate(20);

        let mut all_ids: Vec<u32> = mates
            .iter()
            .map(|m| val_u32(m, "mate_id"))
            .chain(enemies.iter().map(|e| val_u32(e, "enemy_id")))
            .filter(|&id| id > 0 && id != account_id)
            .collect();
        all_ids.sort_unstable();
        all_ids.dedup();

        let (profiles, ranks) = tokio::try_join!(
            self.api.get_steam_profiles(&all_ids),
            self.api.get_player_ranks(&all_ids, false),
        )?;

        let enrich = |rows: &[Value], id_key: &str| -> Vec<Value> {
            rows.iter()
                .filter_map(|r| {
                    let aid = val_u32(r, id_key);
                    if aid == 0 || aid == account_id {
                        return None;
                    }
                    let mp = val_i64(r, "matches_played").max(1);
                    let wins = val_i64(r, "wins");
                    let wr = round1(100.0 * (wins as f64) / (mp as f64));
                    let prof = profiles.get(&aid);
                    let rk = ranks.get(&aid);
                    let badge = rk
                        .map(|x| val_u32(x, "badge"))
                        .filter(|&b| b > 0)
                        .or_else(|| prof.map(|p| val_u32(p, "last_team_avg_badge")))
                        .unwrap_or(0);
                    Some(json!({
                        "account_id": aid,
                        "personaname": prof.and_then(|p| p.get("personaname")).and_then(|v| v.as_str()).map(str::to_string).unwrap_or_else(|| format!("Player {aid}")),
                        "avatar": prof.and_then(|p| p.get("avatarmedium").or_else(|| p.get("avatar"))).cloned().unwrap_or(Value::Null),
                        "rank": decode_badge(badge, Some(&ranks_map)),
                        "matches_played": mp,
                        "wins": wins,
                        "losses": mp - wins,
                        "win_rate": wr,
                    }))
                })
                .collect()
        };

        let teammates = enrich(&mates, "mate_id");
        let opponents = enrich(&enemies, "enemy_id");

        let mut best_duos = teammates.clone();
        best_duos.sort_by(|a, b| {
            val_f64(b, "win_rate")
                .partial_cmp(&val_f64(a, "win_rate"))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| val_i64(b, "matches_played").cmp(&val_i64(a, "matches_played")))
        });

        let mut nemeses = opponents.clone();
        nemeses.sort_by(|a, b| {
            val_f64(a, "win_rate")
                .partial_cmp(&val_f64(b, "win_rate"))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| val_i64(b, "matches_played").cmp(&val_i64(a, "matches_played")))
        });

        Ok(json!({
            "account_id": account_id,
            "teammates": teammates,
            "best_duos": best_duos.into_iter().take(5).collect::<Vec<_>>(),
            "opponents": opponents,
            "nemeses": nemeses.into_iter().take(5).collect::<Vec<_>>(),
        }))
    }

    // -- 9. Regional & Hero Leaderboards ----------------------------------

    pub async fn build_leaderboard_report(
        &self,
        region: &str,
        hero_id: Option<u32>,
    ) -> Result<Value, ApiError> {
        let (heroes_map, lb) = tokio::try_join!(
            self.api.get_heroes(),
            self.api.get_leaderboard(region, hero_id),
        )?;

        let entries = lb
            .get("entries")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let rows: Vec<Value> = entries
            .iter()
            .take(100)
            .map(|e| {
                let top_heroes: Vec<Value> = e
                    .get("top_hero_ids")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|id| id.as_u64())
                            .take(3)
                            .map(|hid| {
                                let h = heroes_map.get(&(hid as u32));
                                json!({
                                    "hero_id": hid,
                                    "name": h.and_then(|v| v.get("name")).and_then(|v| v.as_str()).unwrap_or("Hero"),
                                    "icon": h.and_then(|v| v.get("icon")).cloned().unwrap_or(Value::Null),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let primary_id = e
                    .get("possible_account_ids")
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.first())
                    .and_then(|v| v.as_u64());
                json!({
                    "rank": e.get("rank"),
                    "account_name": e.get("account_name").and_then(|v| v.as_str()).unwrap_or("Unknown"),
                    "account_id": primary_id,
                    "top_heroes": top_heroes,
                })
            })
            .collect();

        let mut all_heroes: Vec<Value> = heroes_map
            .values()
            .filter(|h| h.get("active").and_then(|v| v.as_bool()) == Some(true))
            .cloned()
            .collect();
        all_heroes.sort_by(|a, b| {
            a.get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .cmp(b.get("name").and_then(|v| v.as_str()).unwrap_or(""))
        });

        Ok(json!({
            "region": region,
            "hero_id": hero_id.unwrap_or(0),
            "entries": rows,
            "heroes": all_heroes,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_math_both_directions() {
        let dist = json!({
            "percentile1": 500, "percentile5": 650, "percentile10": 750,
            "percentile25": 900, "percentile50": 1050, "percentile75": 1200,
            "percentile90": 1350, "percentile95": 1450, "percentile99": 1600
        });
        assert_eq!(estimate_percentile(1050.0, Some(&dist), false), Some(50.0));
        assert_eq!(estimate_percentile(1200.0, Some(&dist), false), Some(75.0));
        assert_eq!(estimate_percentile(900.0, Some(&dist), true), Some(75.0));
        assert_eq!(decode_live_upgrade_id("82e7349b00000000"), Some(2603935618));
    }
}
