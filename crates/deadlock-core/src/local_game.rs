//! Read-only, VAC-safe local Deadlock match detector via Source 2 `console.log` (`-condebug`).
//!
//! Deadlock API's `/v1/matches/active` only exposes the top 200 Watch-tab matches worldwide.
//! By reading `Deadlock/game/citadel/console.log` (when the user sets `-condebug` in Steam
//! Launch Options), we can detect live matches at ANY rank and automatically scout any
//! lobby SteamIDs printed by the engine or the in-game `status` command.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::UNIX_EPOCH;

use crate::config::normalize_account_id;
use crate::steam_ingest::detect_steam_dir;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusPlayer {
    pub slot: u32,
    pub name: String,
    pub is_bot: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalGameState {
    pub deadlock_dir: Option<String>,
    pub console_log_path: Option<String>,
    pub console_log_found: bool,
    pub log_recently_updated: bool,
    pub in_match: bool,
    pub state_label: String,
    pub map_name: Option<String>,
    pub match_id: Option<u64>,
    pub self_slot: Option<u32>,
    pub detected_player_ids: Vec<u32>,
    pub detected_player_names: Vec<String>,
    pub detected_status_players: Vec<StatusPlayer>,
    pub last_modified_unix: Option<f64>,
}

/// Parse Steam's `steamapps/libraryfolders.vdf` to find all Steam library roots (Ubuntu & Windows).
pub fn find_steam_library_folders(steam_dir: &Path) -> Vec<PathBuf> {
    let mut libs = vec![steam_dir.to_path_buf()];
    let vdf_path = steam_dir.join("steamapps").join("libraryfolders.vdf");
    let Ok(text) = fs::read_to_string(&vdf_path) else {
        return libs;
    };

    static PATH_RE: OnceLock<Regex> = OnceLock::new();
    let re = PATH_RE.get_or_init(|| Regex::new(r#"(?i)"path"\s+"([^"]+)""#).unwrap());
    for cap in re.captures_iter(&text) {
        if let Some(m) = cap.get(1) {
            // Unescape Windows double backslashes in VDF
            let raw = m.as_str().replace("\\\\", "\\");
            let p = PathBuf::from(raw);
            if p.is_dir() && !libs.contains(&p) {
                libs.push(p);
            }
        }
    }
    libs
}

/// Locate the Deadlock installation directory (`.../steamapps/common/Deadlock`).
pub fn detect_deadlock_dir(custom_steam_path: Option<&str>) -> Option<PathBuf> {
    let steam_dir = detect_steam_dir(custom_steam_path)?;
    for lib in find_steam_library_folders(&steam_dir) {
        let candidate = lib.join("steamapps").join("common").join("Deadlock");
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    None
}

/// Extract all SteamID3 account IDs from free-form text (e.g. `console.log`, `status` output, pasted IDs).
pub fn extract_account_ids_from_text(text: &str) -> Vec<u32> {
    static BRACKET_RE: OnceLock<Regex> = OnceLock::new();
    static STEAM64_RE: OnceLock<Regex> = OnceLock::new();
    static STEAM2_RE: OnceLock<Regex> = OnceLock::new();

    let bracket_re = BRACKET_RE.get_or_init(|| Regex::new(r"(?i)\[U:1:(\d+)\]").unwrap());
    let steam64_re = STEAM64_RE.get_or_init(|| Regex::new(r"\b(7656119\d{10})\b").unwrap());
    let steam2_re = STEAM2_RE.get_or_init(|| Regex::new(r"(?i)STEAM_[01]:([01]):(\d+)").unwrap());

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut push = |id: u32| {
        if id > 0 && seen.insert(id) {
            out.push(id);
        }
    };

    for cap in bracket_re.captures_iter(text) {
        if let Some(id) = cap.get(1).and_then(|m| m.as_str().parse::<u32>().ok()) {
            push(id);
        }
    }
    for cap in steam64_re.captures_iter(text) {
        if let Some(id) = cap.get(1).and_then(|m| normalize_account_id(m.as_str())) {
            push(id);
        }
    }
    for cap in steam2_re.captures_iter(text) {
        if let (Some(y), Some(z)) = (
            cap.get(1).and_then(|m| m.as_str().parse::<u32>().ok()),
            cap.get(2).and_then(|m| m.as_str().parse::<u32>().ok()),
        ) {
            push(z.saturating_mul(2).saturating_add(y));
        }
    }
    out
}

/// Extract human and BOT players plus local player slot from Deadlock's `status` console output.
/// Example human line: `[Client]    8    00:51   42    0     active 786432 'PlayerOne'`
/// Example bot line:   `[Client]   12      BOT    0    0     active      0 'DemoRecorder'`
pub fn extract_status_players_from_text(text: &str) -> (Option<u32>, Vec<StatusPlayer>) {
    static SLOT_RE: OnceLock<Regex> = OnceLock::new();
    static PLAYER_RE: OnceLock<Regex> = OnceLock::new();

    let slot_re = SLOT_RE.get_or_init(|| Regex::new(r"(?i)source\s*:\s*slot\s+(\d+)").unwrap());
    let player_re = PLAYER_RE.get_or_init(|| {
        Regex::new(
            r"(?mi)^\s*(?:\[Client\]\s*)?(\d+)\s+(BOT|\d+:\d+)\s+\d+\s+\d+\s+\w+\s+\d+\s+'(.+)'\s*$",
        )
        .unwrap()
    });

    let mut self_slot = None;
    for cap in slot_re.captures_iter(text) {
        if let Some(s) = cap.get(1).and_then(|m| m.as_str().parse::<u32>().ok()) {
            self_slot = Some(s);
        }
    }

    // If `status` was run multiple times in console.log, only keep the LATEST `---------players--------` block
    let slice = match text.rfind("---------players--------") {
        Some(idx) => &text[idx..],
        None => text,
    };
    let slice = match slice.find("#end") {
        Some(end_idx) => &slice[..end_idx],
        None => slice,
    };

    let mut seen = HashSet::new();
    let mut players = Vec::new();
    for cap in player_re.captures_iter(slice) {
        let Some(slot) = cap.get(1).and_then(|m| m.as_str().parse::<u32>().ok()) else {
            continue;
        };
        let is_bot = cap[2].eq_ignore_ascii_case("BOT");
        let name = cap[3].trim().to_string();
        if name.is_empty() {
            continue;
        }
        let key = format!("{}:{}", slot, name.to_lowercase());
        if seen.insert(key) {
            players.push(StatusPlayer { slot, name, is_bot });
        }
    }
    (self_slot, players)
}

fn is_non_match_map(map: Option<&str>) -> bool {
    matches!(
        map,
        Some(
            "dl_hideout"
                | "citadel_hideout"
                | "hero_testing"
                | "dl_sandbox"
                | "new_player_basics"
                | "tutorial"
        )
    )
}

/// Parse the trailing content of Deadlock's `game/citadel/console.log` to determine live match state.
pub fn parse_console_log_tail(
    tail: &str,
) -> (
    bool,
    String,
    Option<String>,
    Option<u64>,
    Option<u32>,
    Vec<u32>,
    Vec<StatusPlayer>,
) {
    static MAP_RE: OnceLock<Regex> = OnceLock::new();
    static MATCH_ID_RE: OnceLock<Regex> = OnceLock::new();

    let map_re = MAP_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(dl_midtown|street_test|dl_streets|citadel_map|dl_hideout|citadel_hideout|hero_testing|dl_sandbox|new_player_basics|tutorial)\b",
        )
        .unwrap()
    });
    let match_id_re = MATCH_ID_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:match_?id|match)\s*(?:[:=#]\s*|\s+)(\d{7,12})\b").unwrap()
    });

    let mut in_match = false;
    let mut in_non_match_map = false;
    let mut state_label = "In Hideout / Menu".to_string();
    let mut current_map: Option<String> = None;
    let mut match_id: Option<u64> = None;
    let mut tracked_self_slot: Option<u32> = None;
    let mut current_session_lines: Vec<&str> = Vec::new();

    static SLOT_LINE_RE: OnceLock<Regex> = OnceLock::new();
    let slot_line_re =
        SLOT_LINE_RE.get_or_init(|| Regex::new(r"(?i)source\s*:\s*slot\s+(\d+)").unwrap());

    for line in tail.lines() {
        let lower = line.to_lowercase();

        if let Some(cap) = slot_line_re.captures(line) {
            if let Some(s) = cap.get(1).and_then(|m| m.as_str().parse::<u32>().ok()) {
                tracked_self_slot = Some(s);
            }
        }

        // Detect transition into hideout / sandbox / tutorial / menu / disconnect / post-game
        let line_non_match_map = if lower.contains("dl_hideout") || lower.contains("citadel_hideout") {
            Some("dl_hideout")
        } else if lower.contains("hero_testing") {
            Some("hero_testing")
        } else if lower.contains("dl_sandbox") {
            Some("dl_sandbox")
        } else if lower.contains("new_player_basics") {
            Some("new_player_basics")
        } else if lower.contains("changelevel to tutorial") || lower.contains(": tutorial |") {
            Some("tutorial")
        } else {
            None
        };

        if line_non_match_map.is_some()
            || lower.contains("disconnecting from server")
            || lower.contains("cl:  cgameclient::disconnect")
            || lower.contains("signonstate_none")
            || lower.contains("loopmode: mainmenu")
            || lower.contains("returning to hideout")
            || lower.contains("(postgame)")
        {
            in_match = false;
            in_non_match_map = true;
            state_label = match line_non_match_map {
                Some("hero_testing" | "dl_sandbox" | "new_player_basics" | "tutorial") => {
                    "In Sandbox / Practice".to_string()
                }
                _ => "In Hideout / Menu".to_string(),
            };
            current_map = Some(line_non_match_map.unwrap_or("dl_hideout").to_string());
            match_id = None;
            tracked_self_slot = None;
            current_session_lines.clear();
            continue;
        }

        // Strong match-entry signals: real match maps or remote Valve/SDR match server
        let strong_match_signal = lower.contains("dl_midtown")
            || lower.contains("street_test")
            || lower.contains("dl_streets")
            || lower.contains("citadel_map")
            || lower.contains("official valve server")
            || lower.contains("received match")
            || (lower.contains("connecting to")
                && (lower.contains("valve") || lower.contains("sdr") || lower.contains("match")));

        // Ambiguous signals (also printed inside local dl_hideout/sandbox listen servers!)
        // Only count as in-match if we are NOT in a hideout/sandbox map.
        let secondary_match_signal = !in_non_match_map
            && !is_non_match_map(current_map.as_deref())
            && (lower.contains("(gameinprogress)")
                || lower.contains("(pregamewait)")
                || lower.contains("(waitingforplayerstojoin)")
                || lower.contains("(heroselection)"));

        if strong_match_signal || secondary_match_signal {
            if !in_match {
                current_session_lines.clear();
                if strong_match_signal {
                    // Clear hideout map name when transitioning to a real match
                    if is_non_match_map(current_map.as_deref()) {
                        current_map = None;
                    }
                }
            }
            in_non_match_map = false;
            in_match = true;
            state_label = "In Match (Local Log)".to_string();
        }

        if let Some(cap) = map_re.captures(line) {
            let m = cap[1].to_lowercase();
            if !is_non_match_map(Some(m.as_str())) {
                current_map = Some(m);
            }
        }

        if let Some(cap) = match_id_re.captures(line) {
            if let Ok(mid) = cap[1].parse::<u64>() {
                match_id = Some(mid);
            }
        }

        if in_match {
            current_session_lines.push(line);
        }
    }

    // Safety guard: never report in_match while on Hideout or Sandbox maps
    if is_non_match_map(current_map.as_deref()) {
        in_match = false;
    }

    let (self_slot, player_ids, status_players, final_match_id) = if in_match {
        let joined = current_session_lines.join("\n");
        let ids = extract_account_ids_from_text(&joined);
        let (slot, status_players) = extract_status_players_from_text(&joined);
        (slot.or(tracked_self_slot), ids, status_players, match_id)
    } else {
        (None, Vec::new(), Vec::new(), None)
    };

    (
        in_match,
        state_label,
        current_map,
        final_match_id,
        self_slot,
        player_ids,
        status_players,
    )
}

pub fn inspect_local_game(custom_steam_path: Option<&str>) -> LocalGameState {
    let deadlock_dir = detect_deadlock_dir(custom_steam_path);
    let console_log = deadlock_dir
        .as_ref()
        .map(|d| d.join("game").join("citadel").join("console.log"));

    let Some(log_path) = console_log.filter(|p| p.is_file()) else {
        return LocalGameState {
            deadlock_dir: deadlock_dir.as_ref().map(|d| d.display().to_string()),
            console_log_path: deadlock_dir
                .as_ref()
                .map(|d| d.join("game/citadel/console.log").display().to_string()),
            console_log_found: false,
            log_recently_updated: false,
            in_match: false,
            state_label: "Add -condebug to Steam Launch Options for local detection".to_string(),
            map_name: None,
            match_id: None,
            self_slot: None,
            detected_player_ids: Vec::new(),
            detected_player_names: Vec::new(),
            detected_status_players: Vec::new(),
            last_modified_unix: None,
        };
    };

    let mtime = fs::metadata(&log_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64());

    let now = crate::db::now_unix_f64();
    // Consider log active if updated within the last 75 minutes
    let recent = mtime.map(|t| (now - t) <= 4500.0).unwrap_or(false);

    // Read only the last 256 KB (strictly capped) so huge/fast-growing console.log files stay instant and low-RAM
    let mut buf = Vec::new();
    if let Ok(mut file) = File::open(&log_path) {
        if let Ok(len) = file.metadata().map(|m| m.len()) {
            let start = len.saturating_sub(256 * 1024);
            let _ = file.seek(SeekFrom::Start(start));
            let _ = file.take(256 * 1024 + 4096).read_to_end(&mut buf);
        }
    }
    let tail = String::from_utf8_lossy(&buf);
    let (parsed_in_match, mut label, map_name, match_id, self_slot, player_ids, status_players) =
        parse_console_log_tail(&tail);

    let in_match = parsed_in_match && recent;
    if parsed_in_match && !recent {
        label = "Last logged match ended (stale console.log)".to_string();
    }

    let player_names = status_players
        .iter()
        .filter(|p| !p.is_bot)
        .map(|p| p.name.clone())
        .collect();
    LocalGameState {
        deadlock_dir: deadlock_dir.map(|d| d.display().to_string()),
        console_log_path: Some(log_path.display().to_string()),
        console_log_found: true,
        log_recently_updated: recent,
        in_match,
        state_label: label,
        map_name,
        match_id,
        self_slot,
        detected_player_ids: player_ids,
        detected_player_names: player_names,
        detected_status_players: status_players,
        last_modified_unix: mtime,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_console_transitions_and_status_ids() {
        let sample = "\
[Client] Changelevel to dl_hideout
[Client] source   : slot 8
[Client] loaded spawngroup(  2)  : SV:  [2: dl_midtown | main lump | mapload]
[Client] ---------players--------
[Client]   id     time ping loss      state   rate name
[Client]    0    00:51    6    0     active 786432 'Shadow_kill_zone'
[Client]    1    00:51   13    0     active 786432 'The Real Rock 'n' Rolla'
[Client]    8    00:51   42    0     active 786432 'PlayerOne'
[Client]   12      BOT    0    0     active      0 'DemoRecorder'
[Client] Game State: 7 (GameInProgress)
[Client] #end
";
        let (in_match, _lbl, map, _mid, self_slot, _ids, status_players) =
            parse_console_log_tail(sample);
        assert!(in_match);
        assert_eq!(map.as_deref(), Some("dl_midtown"));
        assert_eq!(self_slot, Some(8));
        assert_eq!(
            status_players,
            vec![
                StatusPlayer { slot: 0, name: "Shadow_kill_zone".to_string(), is_bot: false },
                StatusPlayer { slot: 1, name: "The Real Rock 'n' Rolla".to_string(), is_bot: false },
                StatusPlayer { slot: 8, name: "PlayerOne".to_string(), is_bot: false },
                StatusPlayer { slot: 12, name: "DemoRecorder".to_string(), is_bot: true },
            ]
        );

        let after_dc = format!("{sample}\n[Client] Disconnecting from server\n[Client] Loading dl_hideout\n[Client] SIGNONSTATE_FULL\n[Client] Game State: 7 (GameInProgress)\n");
        let (in_match2, lbl2, map2, mid2, _, ids2, names2) = parse_console_log_tail(&after_dc);
        assert!(!in_match2);
        assert_eq!(lbl2, "In Hideout / Menu");
        assert_eq!(map2.as_deref(), Some("dl_hideout"));
        assert_eq!(mid2, None);
        assert!(ids2.is_empty());
        assert!(names2.is_empty());
    }

    #[test]
    fn hideout_and_sandbox_never_trigger_in_match() {
        let hideout_log = "\
[Client] loaded spawngroup(  2)  : SV:  [2: dl_hideout | main lump | mapload]
[Client] CL:  SignonState_Full
[Client] Game State: 7 (GameInProgress)
[Client] ---------players--------
[Client]    0    01:12    0    0     active 786432 'PlayerOne'
[Client] #end
";
        let (in_match, lbl, map, mid, _, ids, players) = parse_console_log_tail(hideout_log);
        assert!(!in_match);
        assert_eq!(lbl, "In Hideout / Menu");
        assert_eq!(map.as_deref(), Some("dl_hideout"));
        assert_eq!(mid, None);
        assert!(ids.is_empty());
        assert!(players.is_empty());

        let sandbox_log = "\
[Client] Changelevel to hero_testing
[Client] CL:  SignonState_Full
[Client] Game State: 7 (GameInProgress)
";
        let (in_match_sb, lbl_sb, map_sb, _, _, _, _) = parse_console_log_tail(sandbox_log);
        assert!(!in_match_sb);
        assert_eq!(lbl_sb, "In Sandbox / Practice");
        assert_eq!(map_sb.as_deref(), Some("hero_testing"));
    }
}
