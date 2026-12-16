@echo off
setlocal
cd /d "%~dp0\.."

echo Running Rust core tests...
cargo test -p deadlock-core
if errorlevel 1 exit /b 1

echo Building release Windows executable...
cargo build --release
if errorlevel 1 exit /b 1

echo.
echo Built standalone Windows executable: %CD%\target\release\remlet.exe
echo Optional: run 'cargo tauri build' to generate .msi and .exe installers.
