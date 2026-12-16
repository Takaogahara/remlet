# Remlet

A standalone, lightweight, cross-platform (**Ubuntu** & **Windows**) desktop stats companion for Valve's **Deadlock**, built with **Rust** and **Tauri v2**.

Powered by the open community [Deadlock API](https://api.deadlock-api.com), Remlet helps you scout live lobbies, track play-session telemetry, benchmark your performance against rank brackets, study hero meta/builds, and review post-match breakdowns — with zero Python or Node.js required at runtime.

---

## Features

- **Live Match Scouting**: Detects active matches via Deadlock API, direct Valve SourceTV CDN fragments, or local `-condebug` `console.log` parsing, showing both teams' ranks, hero mastery, win rates, KDA, souls/min, and threat badges.
- **Local Scoreboard OCR**: Paste or capture an in-game `TAB` scoreboard screenshot to extract live stats locally using built-in `Windows.Media.Ocr` (Windows 10/11) or `tesseract` (Linux/macOS).
- **Play-Session Tracker**: Tracks your current session (W/L, KDA, souls/min, hero & objective damage, deaths/10m, last hits/denies, hero breakdown, and match feed) with one-click session resets.
- **Improvement & Rank Benchmarks**: Compares your metrics against global percentiles for your current rank bracket and the next rank tier up, highlighting priority gaps and coaching tips.
- **Meta & Builds**: Explore hero tier lists, win/pick rates, item win-rate impact (WPA), counters, and lane synergies by rank bracket.
- **Compare & Duos**: Head-to-head player comparisons (overall or per-hero), similar-rating peer benchmarks, and recurring teammate/opponent stats.
- **Leaderboards & Post-Match Deep Dive**: Regional/hero leaderboards plus 12-player match scoreboards, item builds, net-worth timelines, and personal match notes.
- **Always-On-Top Mini-HUD & Adaptive Themes**: Native frameless overlay window for a second monitor plus Dark & Light UI themes with matching window icons.
- **Optional Steam HTTP Cache Ingest**: Safely scans Steam's local `appcache/httpcache` in read-only mode to anonymously submit match replay salts (`match_id`, `cluster_id`, `metadata_salt`, `replay_salt`) to `deadlock-api.com` so your matches appear faster (toggleable in **Settings**).

---

## Privacy & Anti-Cheat Safety

- **100% VAC-Safe & Read-Only**: Remlet never reads game memory, injects DLLs, hooks processes, or modifies Deadlock/Steam files.
- **Local-First Storage**: Settings, bookmarks, match notes, and API caches are stored locally in an embedded SQLite database (`tracker.db`, owner-only `0600` permissions on Unix).
- **Hardened WebView & Network Layer**: Enforces a strict Content Security Policy (CSP), same-host HTTP redirects, Valve CDN allowlisting for SourceTV URLs, bounded decompression/response sizes, and anonymous salt uploads with no username/account ID attached.

---

## Architecture

```text
.
├── crates/deadlock-core/   # Native Rust core (API client, SQLite, analytics, SourceTV, OCR, local log & Steam cache scanner)
├── src/                    # Tauri v2 desktop entrypoint, IPC commands, and Mini-HUD window management
├── frontend/               # Static HTML/CSS/JS UI bundled directly into the binary
├── capabilities/           # Minimal Tauri v2 window permissions
├── icons/                  # Cross-platform app & theme icons
├── scripts/                # Build and Ubuntu desktop launcher scripts
├── tauri.conf.json         # Tauri v2 configuration & CSP
└── Cargo.toml              # Rust workspace & release profile
```

---

## Building & Running

### Ubuntu / Linux

```bash
./scripts/build.sh
```

Installs required WebKitGTK/GTK/DBus dev libraries via `sudo apt-get` if missing, runs tests, and builds `target/release/remlet`.

Optional — install an Ubuntu Applications menu / dock shortcut:

```bash
./scripts/install-ubuntu-desktop.sh
```

*(Optional for local Linux scoreboard OCR: `sudo apt install tesseract-ocr`)*

### Windows

Install [Rust](https://rustup.rs/) and Visual Studio C++ Build Tools, then run:

```powershell
scripts\build.bat
```

Builds `target\release\remlet.exe` (windowed, no console popup). For `.msi` / NSIS `.exe` installers, install `tauri-cli` (`cargo install tauri-cli --version "^2" --locked`) and run `cargo tauri build`.

### Automated Installers (GitHub Actions)

Trigger [`.github/workflows/build.yml`](.github/workflows/build.yml) manually (`workflow_dispatch`) or push a version tag (e.g. `v0.1.0`) to build Ubuntu (`.deb`, `.AppImage`) and Windows (`.exe`, `.msi`) installers automatically.

---

## Development & Tests

```bash
cargo test --workspace
```

---

## Disclaimer

Remlet is an unofficial community project and is not affiliated with, endorsed by, or sponsored by Valve Corporation. Deadlock and Steam are trademarks of Valve Corporation.

## License

[MIT](LICENSE)
