<img src="https://raw.githubusercontent.com/Takaogahara/remlet/4c49e102941aad15bef37fc62a9fbac85fa265ea/icons/remlet.svg" width="200px" align="left" style="margin-right: 20px;">

<p align="left"> 
<br><br><br><br>
<h1>Remlet</h1>
<br><br>
</p>

Remlet is a small desktop stats companion for Deadlock on Ubuntu and Windows. It is written in Rust with Tauri v2 and talks to the community [Deadlock API](https://api.deadlock-api.com), so you do not need Python or Node.js installed to run it.

Remlet helps you scout live lobbies, track play-session telemetry, benchmark your performance against rank brackets, study hero meta/builds, and review post-match breakdowns with zero Python or Node.js required at runtime.

## What it does

- Scouts live matches using the Deadlock API, direct Valve SourceTV CDN fragments, or Deadlock's `-condebug` `console.log`. Shows both teams' ranks, hero win rates, KDA, souls/min, and the biggest threats in the lobby.
- Reads the in-game `TAB` scoreboard from a pasted or captured screenshot using `Windows.Media.Ocr` on Windows 10/11 or `tesseract` on Linux.
- Tracks your current play session (W/L, KDA, souls/min, damage, deaths per 10m, last hits/denies, and hero breakdown) with a one-click reset.
- Compares your numbers against your current rank bracket and the next tier up so you can spot what is holding you back.
- Pulls hero meta tier lists, item win-rate impact (WPA), matchups, lane synergies, and regional or hero leaderboards.
- Lets you compare players head-to-head, check similar-rating peers, and look at recurring teammates or opponents.
- Opens full 12-player post-match scoreboards with item builds, net worth graphs, and local match notes.
- Includes an always-on-top Mini-HUD window for a second monitor and both dark and light themes.
- Optionally reads Steam's local `appcache/httpcache` and sends anonymous replay salts (`match_id`, `cluster_id`, `metadata_salt`, `replay_salt`) to `deadlock-api.com` so your recent games get indexed sooner. You can switch this off in Settings.

## Download and install from a release tag

Pushing a version tag like `v0.1.0` triggers `.github/workflows/build.yml`, which builds packages for Ubuntu and Windows.

To grab a tagged build, open the [Releases](https://github.com/Takaogahara/remlet/releases) page and pick a version tag (or open the matching tag run under Actions and download the `remlet-windows` or `remlet-ubuntu` artifact zip).

### Windows

Run either the `.msi` or NSIS `.exe` installer if you want Start Menu integration, or just download `remlet.exe` and double-click it directly.

### Ubuntu / Linux

Install the `.deb` package:

```bash
sudo apt install ./remlet_*.deb
```

Or run the AppImage / standalone binary directly:

```bash
chmod +x remlet_*.AppImage
./remlet_*.AppImage
```

```bash
chmod +x remlet
./remlet
```

## Privacy and anti-cheat

Remlet only ever reads files and public APIs. It never reads game memory, injects DLLs, hooks processes, or touches Deadlock or Steam game files.

Everything local (settings, bookmarks, match notes, and cached API responses) sits in an SQLite database (`tracker.db`, created with `0600` permissions on Linux). The UI runs under a strict Content Security Policy, HTTP requests only follow same-host redirects, and SourceTV lookups are locked to Valve CDN domains. Replay salt uploads do not include any username or Steam account ID.

## Building from source

### Ubuntu / Linux

```bash
./scripts/build.sh
```

The script installs the WebKitGTK, GTK, and DBus dev libraries via `sudo apt-get` if they are missing, runs the tests, and outputs `target/release/remlet`.

To add a launcher to your Ubuntu Applications menu or dock:

```bash
./scripts/install-ubuntu-desktop.sh
```

If you want local scoreboard OCR on Linux, install Tesseract with `sudo apt install tesseract-ocr`.

### Windows

Install [Rust](https://rustup.rs/) and the Visual Studio C++ Build Tools, then run:

```powershell
scripts\build.bat
```

This produces `target\release\remlet.exe` as a windowed app without a console popup. If you want local `.msi` or NSIS `.exe` installers too, install `tauri-cli` (`cargo install tauri-cli --version "^2" --locked`) and run `cargo tauri build`.

## Tests

```bash
cargo test --workspace
```

## Disclaimer and license

Remlet is an unofficial community project and is not affiliated with Valve. Deadlock and Steam are trademarks of Valve Corporation.

Released under the [MIT](LICENSE) license.
