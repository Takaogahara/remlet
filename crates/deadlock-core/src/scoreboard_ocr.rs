//! Local, 100% VAC-safe Deadlock `TAB` scoreboard screenshot OCR & row parser.
//!
//! - On Windows 10/11: uses built-in `Windows.Media.Ocr` via PowerShell (zero installs needed),
//!   falling back to `tesseract` if present.
//! - On Ubuntu/Linux/macOS: uses `tesseract` (`sudo apt install tesseract-ocr`) if installed.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::Write;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_IMAGE_BYTES: usize = 12 * 1024 * 1024;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ParsedScoreboardRow {
    pub minutes: Option<f64>,
    pub souls: Option<i64>,
    pub kills: Option<i64>,
    pub deaths: Option<i64>,
    pub assists: Option<i64>,
    pub hero_damage: Option<i64>,
    pub obj_damage: Option<i64>,
    pub healing: Option<i64>,
    pub matched_line: Option<String>,
    pub raw_text_preview: String,
    pub ocr_engine: String,
}

/// Minimal standard base64 decoder with strict size cap (zero external crate needed).
pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let cleaned = match input.find(',') {
        Some(idx) if input[..idx].contains("base64") => &input[idx + 1..],
        _ => input,
    };
    if cleaned.len() > (MAX_IMAGE_BYTES * 4 / 3) + 1024 {
        return Err("Screenshot exceeds 12 MB safety limit".to_string());
    }
    let mut out = Vec::with_capacity((cleaned.len() * 3 / 4).min(MAX_IMAGE_BYTES));
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in cleaned.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return Err("Invalid base64 image payload".to_string()),
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            if out.len() >= MAX_IMAGE_BYTES {
                return Err("Screenshot exceeds 12 MB safety limit".to_string());
            }
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    if out.is_empty() {
        return Err("Empty image payload".to_string());
    }
    Ok(out)
}

/// Validate magic header bytes so only real raster images (PNG/JPEG/WebP/BMP) are ever written to temp disk.
pub fn detect_valid_image_ext(bytes: &[u8]) -> Result<&'static str, String> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Ok("png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Ok("jpg")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Ok("webp")
    } else if bytes.starts_with(b"BM") {
        Ok("bmp")
    } else {
        Err("Unsupported or invalid image format (expected PNG, JPEG, WebP, or BMP)".to_string())
    }
}

fn parse_compact_num(tok: &str) -> Option<i64> {
    let s = tok.trim().replace(',', "").to_lowercase();
    if let Some(prefix) = s.strip_suffix('k') {
        let n: f64 = prefix.parse().ok()?;
        Some((n * 1000.0).round() as i64)
    } else {
        let n: f64 = s.parse().ok()?;
        Some(n.round() as i64)
    }
}

/// Parse Deadlock's `TAB` scoreboard OCR text for match time (`MM:SS`) and the target player's stats.
/// Deadlock TAB column order: `SOULS | K | D | A | PLYR DMG | OBJ DMG | HEALING`
pub fn parse_scoreboard_text(raw_text: &str, player_name: Option<&str>, engine: &str) -> ParsedScoreboardRow {
    static TIME_RE: OnceLock<Regex> = OnceLock::new();
    static ROW_RE: OnceLock<Regex> = OnceLock::new();

    let time_re = TIME_RE.get_or_init(|| Regex::new(r"\b(\d{1,2}):([0-5]\d)\b").unwrap());
    // Matches: Souls(e.g. 40k / 18.4k / 950)  K  D  A  HeroDmg  ObjDmg  [Healing]
    let row_re = ROW_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(\d{1,3}(?:\.\d+)?k|\d{3,6})\s+(\d{1,2})\s+(\d{1,2})\s+(\d{1,2})\s+(\d{1,3}(?:\.\d+)?k|\d{2,6})\s+(\d{1,3}(?:\.\d+)?k|\d{1,6})(?:\s+(\d{1,3}(?:\.\d+)?k|\d{1,6}))?\b",
        )
        .unwrap()
    });

    let mut minutes: Option<f64> = None;
    for cap in time_re.captures_iter(raw_text) {
        if let (Ok(m), Ok(s)) = (cap[1].parse::<u32>(), cap[2].parse::<u32>()) {
            // Skip clock timestamps like 12:30 PM if there's an actual match duration (1..90m)
            if m >= 1 && m <= 90 {
                minutes = Some(((m as f64) + (s as f64) / 60.0).max(1.0));
            }
        }
    }

    let lines: Vec<&str> = raw_text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let target = player_name.map(|s| s.trim().to_lowercase()).filter(|s| s.len() >= 2);

    // Search line containing player_name (or the next line if name wrapped), else first matching scoreboard row
    let mut best_line: Option<String> = None;
    let mut best_cap: Option<(i64, i64, i64, i64, i64, i64, Option<i64>)> = None;

    if let Some(ref needle) = target {
        for (i, line) in lines.iter().enumerate() {
            if line.to_lowercase().contains(needle) {
                let combined = if i + 1 < lines.len() {
                    format!("{} {}", line, lines[i + 1])
                } else {
                    (*line).to_string()
                };
                if let Some(cap) = row_re.captures(&combined) {
                    if let (Some(souls), Ok(k), Ok(d), Ok(a), Some(dmg), Some(obj)) = (
                        parse_compact_num(&cap[1]),
                        cap[2].parse::<i64>(),
                        cap[3].parse::<i64>(),
                        cap[4].parse::<i64>(),
                        parse_compact_num(&cap[5]),
                        parse_compact_num(&cap[6]),
                    ) {
                        let heal = cap.get(7).and_then(|m| parse_compact_num(m.as_str()));
                        best_line = Some((*line).to_string());
                        best_cap = Some((souls, k, d, a, dmg, obj, heal));
                        break;
                    }
                }
            }
        }
    }

    if best_cap.is_none() {
        for line in &lines {
            if let Some(cap) = row_re.captures(line) {
                if let (Some(souls), Ok(k), Ok(d), Ok(a), Some(dmg), Some(obj)) = (
                    parse_compact_num(&cap[1]),
                    cap[2].parse::<i64>(),
                    cap[3].parse::<i64>(),
                    cap[4].parse::<i64>(),
                    parse_compact_num(&cap[5]),
                    parse_compact_num(&cap[6]),
                ) {
                    let heal = cap.get(7).and_then(|m| parse_compact_num(m.as_str()));
                    best_line = Some((*line).to_string());
                    best_cap = Some((souls, k, d, a, dmg, obj, heal));
                    break;
                }
            }
        }
    }

    let preview: String = raw_text.chars().take(260).collect();
    if let Some((souls, k, d, a, dmg, obj, heal)) = best_cap {
        ParsedScoreboardRow {
            minutes: minutes.map(|m| (m * 10.0).round() / 10.0),
            souls: Some(souls),
            kills: Some(k),
            deaths: Some(d),
            assists: Some(a),
            hero_damage: Some(dmg),
            obj_damage: Some(obj),
            healing: heal,
            matched_line: best_line,
            raw_text_preview: preview,
            ocr_engine: engine.to_string(),
        }
    } else {
        ParsedScoreboardRow {
            minutes: minutes.map(|m| (m * 10.0).round() / 10.0),
            raw_text_preview: preview,
            ocr_engine: engine.to_string(),
            ..Default::default()
        }
    }
}

/// Run local OS OCR on a PNG/JPEG/WebP/BMP scoreboard image and parse the player's live stats.
pub fn ocr_scoreboard_image(image_base64: &str, player_name: Option<&str>) -> Result<ParsedScoreboardRow, String> {
    let bytes = decode_base64(image_base64)?;
    let ext = detect_valid_image_ext(&bytes)?;

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = std::env::temp_dir().join(format!(
        "deadlock_tab_ocr_{}_{}_{}.{}",
        std::process::id(),
        nanos,
        seq,
        ext
    ));

    // Safely create exclusive owner-only temp file (prevents CWE-377 symlink/race attacks in /tmp)
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(&tmp_path)
        .map_err(|e| format!("Failed to stage screenshot securely: {e}"))?;
    file.write_all(&bytes)
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            format!("Failed to write screenshot: {e}")
        })?;
    drop(file);

    let result = run_os_ocr(&tmp_path);
    let _ = std::fs::remove_file(&tmp_path);

    let (engine, text) = result?;
    Ok(parse_scoreboard_text(&text, player_name, &engine))
}

fn run_tesseract(path: &std::path::Path) -> Option<String> {
    let out = Command::new("tesseract")
        .arg(path)
        .arg("stdout")
        .arg("--psm")
        .arg("6")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

#[cfg(windows)]
fn run_os_ocr(path: &std::path::Path) -> Result<(String, String), String> {
    // 1. Try Windows 10/11 built-in WinRT OCR (zero installs required).
    // Path is passed via env var ($env:DL_OCR_PATH) so shell/script injection is impossible.
    let script = r#"
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | ? { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
Function Await($WinRtTask, $ResultType) {
  $asTask = $asTaskGeneric.MakeGenericMethod($ResultType)
  $netTask = $asTask.Invoke($null, @($WinRtTask))
  $netTask.Wait(-1) | Out-Null
  $netTask.Result
}
[Windows.Storage.StorageFile,Windows.Storage,ContentType=WindowsRuntime] | Out-Null
[Windows.Graphics.Imaging.BitmapDecoder,Windows.Graphics.Imaging,ContentType=WindowsRuntime] | Out-Null
[Windows.Media.Ocr.OcrEngine,Windows.Media.Ocr,ContentType=WindowsRuntime] | Out-Null
$file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($env:DL_OCR_PATH)) ([Windows.Storage.StorageFile])
$stream = Await ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
$decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
$bitmap = Await ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
$engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
$res = Await ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
foreach ($l in $res.Lines) { Write-Output $l.Text }
"#;
    if let Ok(out) = Command::new("powershell")
        .env("DL_OCR_PATH", path)
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
    {
        if out.status.success() {
            let txt = String::from_utf8_lossy(&out.stdout).to_string();
            if !txt.trim().is_empty() {
                return Ok(("Windows.Media.Ocr".to_string(), txt));
            }
        }
    }
    if let Some(txt) = run_tesseract(path) {
        return Ok(("tesseract".to_string(), txt));
    }
    Err("Windows OCR failed and tesseract is not installed. Enter stats manually in the Quick Check-In bar.".to_string())
}

#[cfg(not(windows))]
fn run_os_ocr(path: &std::path::Path) -> Result<(String, String), String> {
    if let Some(txt) = run_tesseract(path) {
        return Ok(("tesseract".to_string(), txt));
    }
    Err("Screenshot OCR requires tesseract-ocr on Linux (install with: sudo apt install tesseract-ocr). You can still use the 3-second Quick Check-In inputs directly!".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_deadlock_tab_scoreboard_row() {
        let sample = "\
HIDDEN KING                 SOULS  K  D  A  PLYR DMG  OBJ DMG  HEALING   12/16/2026 38:17
PlayerOne Bebop             40k    6  7  14   25k      1.2k     2.8k
King Arg Warden             39k   10 11  17   56k      3.2k     21k
";
        let parsed = parse_scoreboard_text(sample, Some("PlayerOne"), "test");
        assert_eq!(parsed.minutes, Some(38.3));
        assert_eq!(parsed.souls, Some(40_000));
        assert_eq!(parsed.kills, Some(6));
        assert_eq!(parsed.deaths, Some(7));
        assert_eq!(parsed.assists, Some(14));
        assert_eq!(parsed.hero_damage, Some(25_000));
        assert_eq!(parsed.obj_damage, Some(1_200));
        assert_eq!(parsed.healing, Some(2_800));
    }

    #[test]
    fn base64_decoder_roundtrip() {
        let out = decode_base64("data:image/png;base64,SGVsbG8=").unwrap();
        assert_eq!(out, b"Hello");
    }

    #[test]
    fn rejects_non_image_magic_bytes() {
        assert!(detect_valid_image_ext(b"<script>alert(1)</script>").is_err());
        assert_eq!(
            detect_valid_image_ext(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0]).unwrap(),
            "png"
        );
        assert_eq!(detect_valid_image_ext(&[0xFF, 0xD8, 0xFF, 0xE0]).unwrap(), "jpg");
    }
}
