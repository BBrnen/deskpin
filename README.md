# Deskpin

Native Windows desktop shortcut launcher and icon organizer written in Rust, built for shared PCs and internet cafés.

Deskpin renders pinned shortcuts inside frameless desktop-layer containers ("Bentos") anchored behind normal application windows, while keeping configuration, PIN verification, and shortcut vaults owned by a companion Windows service.

## Overview

- **Two-process split:** `deskpin-service.exe` owns config persistence (`deskpin.toml`), the shortcut/icon vault, desktop directory watching, and a 1-second watchdog that launches and monitors `deskpin-ui.exe` in the active console session over a PID-authenticated local Named Pipe.
- **Desktop-layer containers:** Up to 8 permanent Bentos rendered with [Rune](https://github.com/anomalyco/rune) using frameless ownerless `WS_POPUP | WS_EX_TOOLWINDOW` windows. Desktop Z-order is maintained via out-of-context `SetWinEventHook` events and non-blocking `SWP_ASYNCWINDOWPOS` updates (avoiding cross-process `explorer.exe` ownership), keeping containers out of the Taskbar and `Alt+Tab`, behind normal/fullscreen windows, and intact across `Win+D` and `explorer.exe` restarts.
- **Customer and Admin modes:** Locked by default. Press `Ctrl+Shift+Alt+D` globally to set or enter a 4–12 digit Admin PIN (hashed with Argon2id, rate-limited after 5 failed attempts, configurable inactivity auto-relock).
- **Shortcut vault and uniform icons:** Pin `.lnk`, `.exe`, or `.url` files via drag-and-drop or file picker. Deskpin copies `.lnk`/`.url` files into its vault and normalizes extracted icons to 96x96 RGBA PNGs so tiles keep working even if the Windows desktop is cleared.
- **Launch cooldown:** Configurable per-shortcut cooldown (default 10 s, 0–60 s) with an inline circular progress ring and countdown over the clicked icon to prevent double-launches.
- **Desktop hygiene:** Optional toggle to hide Windows desktop icons, one-click desktop `.lnk`/`.url` cleanup (leaves folders and non-shortcut files alone), and an event-driven `ReadDirectoryChangesW` watcher that surfaces newly created session shortcuts in a temporary centered container and cleans up only those session-added shortcuts on exit.
- **Layout and appearance:** 16 px grid snapping with automatic collision resolution between containers, dark/light themes, 6 accent colors, and optional frosted wallpaper backdrops computed on a 1/4-resolution CPU-blurred slice to avoid per-window GPU blur pyramids.

## Workspace Layout

```text
crates/
  common/   Config schema, atomic TOML store, Argon2id PIN auth, icon normalization,
            layout/collision solver, desktop cleanup tracker, Named Pipe protocol
  service/  LocalSystem Windows service, console mode, 1s UI watchdog, desktop watcher
  ui/       Native Rune desktop UI, Win32 desktop-layer subclassing, settings/PIN windows
docs/
  architecture.md     Windowing, rendering, and memory notes
  windows-testing.md  Manual verification checklist on Windows
scripts/
  package-release.ps1 Release archive and SHA-256 checksum packager
  window-check.ps1    Automated Win32 style, responsiveness, and Win+D verification
```

## Download

Prebuilt Windows x64 archives and SHA-256 checksums are published on [GitHub Releases](https://github.com/BBrnen/deskpin/releases).

Verify the downloaded archive against `SHA256SUMS.txt` before running:

```powershell
Get-FileHash .\deskpin-v0.1.0-x86_64-pc-windows-msvc.zip -Algorithm SHA256
```

Extract the archive so `deskpin-service.exe` and `deskpin-ui.exe` stay in the same directory.

## Requirements

- Windows 10 or Windows 11 (x64)
- Rust toolchain pinned in [`rust-toolchain.toml`](rust-toolchain.toml) (`1.99.1`) with the MSVC target

## Build & Test

```powershell
# Build release binaries (target\release\deskpin-service.exe and deskpin-ui.exe)
cargo build --locked --release --workspace

# Run unit and integration tests
cargo test --locked --workspace

# Format and lint
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
```

`local-ci.bat` runs formatting, Clippy, workspace tests, release build, `scripts\window-check.ps1`, and the Lifeline watchdog smoke test (`run-deskpin-test.bat -SmokeTest`).

## Usage

Keep `deskpin-service.exe` and `deskpin-ui.exe` from the same build in the same directory.

### Portable console mode

Run `deskpin-service.exe` (or `deskpin-service.exe console`). Config, vault shortcuts, icons, and logs are stored next to the executable under `data\` and `logs\`. Press `Ctrl+C` to stop both processes cleanly.

### Windows service mode

From an elevated (Administrator) terminal:

```powershell
# Install and start DeskpinService (LocalSystem, automatic start, 1s/2s/5s SCM recovery)
.\deskpin-service.exe install

# Set or reset the Admin PIN (4-12 digits)
.\deskpin-service.exe set-pin 123456

# Stop and remove the service, and restore Windows desktop icons
.\deskpin-service.exe uninstall
```

In service mode, config and service logs live under `%ProgramData%\Deskpin\`. UI logs are written to `%LOCALAPPDATA%\Deskpin\logs\`.

## License

Code is licensed under the [MIT License](LICENSE).

Bundled variable fonts in `crates/ui/assets/` (`IBMPlexSans-Variable.ttf` and `GeistMono-Variable.ttf`) are licensed under the SIL Open Font License 1.1.
