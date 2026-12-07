# Manual Windows Testing Checklist

Running `local-ci.bat` executes all automated checks (`cargo fmt`, `cargo clippy`, `cargo test`, release build, `scripts\window-check.ps1`, and `run-deskpin-test.bat -SmokeTest`) and copies matching `deskpin-service.exe` and `deskpin-ui.exe` binaries plus `BUILD-INFO.txt` into a timestamped folder under `for manual windows testing\`.

## Preparation

1. Copy both `deskpin-service.exe` and `deskpin-ui.exe` from the same build into a single directory on the test machine (for example `C:\Deskpin\`).
2. Keep Task Manager accessible during testing. Running `deskpin-service.exe uninstall` from an elevated terminal stops the service and restores Windows desktop icon visibility.

## Part A: Portable Console Mode

Run `deskpin-service.exe` (or `deskpin-service.exe console`) in `C:\Deskpin\`. Data is stored in `C:\Deskpin\data\`.

1. **Desktop layer, frameless window, and `Win+D`:**
   - Confirm the initial "Games" container appears on the desktop without showing in the Taskbar or `Alt+Tab`.
   - Click the container repeatedly and confirm no classic Win32 titlebar appears.
   - Open a browser or fullscreen app, click the container, and confirm it remains behind normal windows.
   - Press `Win+D` and confirm containers remain visible; press `Win+D` again and confirm normal windows return in front.
   - Press `Alt+F4` while focused on a container and confirm it does not close.
2. **Idle resource usage and responsiveness:**
   - Leave 2 containers idle for 30–60 seconds and check Task Manager: both `deskpin-ui.exe` and `deskpin-service.exe` should sit near `0%` CPU.
   - Rapidly switch windows, press `Win+D`, restart `explorer.exe`, and launch shortcuts; confirm there are no hangs or taskbar leaks.
3. **Global hotkey, PIN setup, and rate limiting:**
   - From another focused application, press `Ctrl+Shift+Alt+D` to open the Admin PIN dialog.
   - Set a 4–12 digit PIN and verify Admin Mode unlocks; press `Ctrl+Shift+Alt+D` again to relock.
   - Enter 5 wrong PINs and confirm the 60-second lockout triggers.
4. **Pinning and icon normalization:**
   - In Admin Mode, drag a mix of `.lnk`, `.url`, and `.exe` files onto a container and verify the drop overlay appears and all icons normalize to uniform square dimensions.
   - Test **Add file** via the native file dialog.
5. **Vault persistence and launch cooldown:**
   - Lock back to Customer Mode and launch a pinned shortcut.
   - Confirm the inline circular cooldown ring and countdown render over the icon without blocking the label, and that re-clicking during cooldown blocks duplicate launches and triggers the tile shake (when enabled).
   - Delete a disposable source `.lnk` from the Windows Desktop and confirm the pinned tile still launches from `data\shortcuts\`.
6. **Grid snapping, collision avoidance, and settings inheritance:**
   - Create a second container and drag/resize one container into another; confirm 16 px snapping and automatic non-overlapping placement.
   - Change icon size, theme, accent, snap grid, and frosted glass in **Universal (All Bentos)** and confirm all containers following Universal update live.
   - Turn **Follow Universal settings** off under **This Bento** and confirm overrides stay scoped to that container until reset.
7. **Session watcher for newly added desktop shortcuts:**
   - With auto-capture and shutdown cleanup enabled, create a disposable `.lnk` or `.url` on the Desktop.
   - Confirm the temporary "Newly Installed" container appears without overlapping existing containers.
   - Test Admin **Pin to ...** and **Dismiss**.
   - Stop Deskpin and confirm only the session-created shortcut file is cleaned up, leaving pre-existing shortcuts, documents, and folders untouched.
8. **Desktop icon toggle, desktop cleanup, and watchdog:**
   - Toggle desktop icon visibility in the Admin toolbar and confirm icons hide/show immediately.
   - Test **Clean Desktop shortcuts** with a disposable `.lnk` and a `.txt` file on the Desktop; confirm only `.lnk`/`.url` files are removed.
   - Kill `deskpin-ui.exe` in Task Manager and confirm the watchdog relaunches it within ~1–2 seconds.
   - Press `Ctrl+C` in the service console and confirm both processes exit cleanly.

## Part B: Windows Service Mode

From an elevated (Administrator) terminal in `C:\Deskpin\`:

9. **Install:** Run `deskpin-service.exe install` and confirm `DeskpinService` is registered as Automatic / Running (`LocalSystem`) with SCM failure recovery, and containers appear on the interactive desktop.
10. **Force-kill recovery:** End `deskpin-ui.exe` (restarts via watchdog in ~1–2 s) and end `deskpin-service.exe` (restarts via SCM in ~1–5 s and restores containers).
11. **Sign-out / reboot:** Sign out and sign back in, and reboot the PC; confirm permanent containers, positions, icons, and desktop-icon state persist while temporary session containers do not.
12. **Admin auto-relock:** Set auto-relock to `1m`, leave Admin Mode idle for 1 minute, and confirm it relocks automatically; also test `Off`.
13. **CLI PIN reset and uninstall:** Run `deskpin-service.exe set-pin <new-pin>` and verify the new PIN works. Run `deskpin-service.exe uninstall` and confirm the service is removed, containers close, and Windows desktop icons are restored.

## Log Locations

- Service logs: `C:\ProgramData\Deskpin\logs\deskpin-service.log.YYYY-MM-DD` (or `<exe_dir>\logs\` in console mode)
- UI logs: `%LOCALAPPDATA%\Deskpin\logs\deskpin-ui-<session>.log.YYYY-MM-DD`
