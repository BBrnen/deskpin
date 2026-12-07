# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-12-07

### Added

- Two-process Windows x64 architecture splitting privileged state ownership (`deskpin-service.exe`) from desktop rendering (`deskpin-ui.exe`) over a PID-authenticated local Named Pipe (protocol v2).
- Portable console mode (`<exe_dir>\data\`) and `LocalSystem` Windows service mode (`%ProgramData%\Deskpin\`) with `install`, `uninstall`, and `set-pin` subcommands, SCM failure recovery (`1s/2s/5s`), and a 1-second interactive-session UI watchdog.
- Frameless, ownerless desktop-layer Bento containers (`WS_POPUP | WS_EX_TOOLWINDOW`, up to 8 permanent containers) rendered with Rune, supporting 16 px grid snapping, collision resolution, dark/light themes, 6 accent colors, and 1/4-resolution CPU-blurred wallpaper backdrops.
- Customer/Admin mode separation behind global hotkey `Ctrl+Shift+Alt+D` with Argon2id PIN hashing (4–12 digits), 5-attempt lockout rate limiting, and configurable inactivity auto-relock.
- Shortcut vault (`.lnk`, `.exe`, `.url`) via drag-and-drop or file picker with 96x96 RGBA PNG icon normalization and configurable per-shortcut launch cooldown (0–60 s) with inline countdown ring.
- Desktop icon visibility toggle, one-click desktop `.lnk`/`.url` cleanup, and event-driven `ReadDirectoryChangesW` watcher that surfaces newly created session shortcuts in a temporary container and cleans up only session-added shortcuts on exit.
- Automated Win32 style/responsiveness/Win+D test harness (`scripts/window-check.ps1`), Lifeline watchdog smoke test (`run-deskpin-test.bat -SmokeTest`), and reproducible release packager (`scripts/package-release.ps1`).
