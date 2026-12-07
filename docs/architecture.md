# Deskpin Architecture Notes

## Process Model

Deskpin splits privileged state ownership from desktop rendering across two native Windows executables:

- **`deskpin-service.exe`**: Runs either in portable console mode (storing data in `<exe_dir>\data\`) or as a `LocalSystem` Windows service (`DeskpinService`, storing data in `%ProgramData%\Deskpin\`). It owns `deskpin.toml`, the shortcut and icon vault, desktop icon visibility registry state, and the `ReadDirectoryChangesW` desktop watcher. A 1-second watchdog launches `deskpin-ui.exe` into the active interactive console session via `WTSQueryUserToken` + `CreateProcessAsUserW` and communicates over a PID-authenticated local Named Pipe.
- **`deskpin-ui.exe`**: Native Rust UI built on [Rune](https://github.com/anomalyco/rune). No browser runtime or WebView.

## Window Lifecycle & Memory

1. **Lazy window creation:** Only the anchor container (`bento-0`) is created at startup. Additional permanent containers (`bento-1..7`), the temporary newly-installed container (`bento-temp`), and the Settings/PIN window are opened on demand via `rune::open_window` and destroyed completely when closed.
2. **CPU-blurred wallpaper backdrop:** Instead of per-window GPU backdrop blur pyramids, `crates/ui/src/wallpaper.rs` downscales the active Windows wallpaper to 1/4 screen resolution (`<= 480 px` wide) and drops the full-resolution source buffer. Each frosted container crops its corresponding slice and runs a 3-pass separable box blur (`Subtle = 3`, `Medium = 5`, `Deep = 8`) before compositing under the theme tint and border.
3. **Working-set trimming:** Calls `SetProcessWorkingSetSize(GetCurrentProcess(), -1, -1)` after startup settle, after closing secondary windows, and on idle rest.

## Win32 Desktop-Layer Behavior (`crates/ui/src/win.rs`)

- Strips standard frame/caption styles (`WS_CAPTION | WS_BORDER | WS_DLGFRAME | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX`), applies `WS_POPUP | WS_EX_TOOLWINDOW`, handles `WM_NCCALCSIZE`, `WM_NCPAINT`, `WM_NCACTIVATE`, and guards `WM_STYLECHANGING` so clicking a container never flashes a classic Win32 titlebar.
- Keeps containers ownerless (`GW_OWNER == 0`, no cross-process `GWLP_HWNDPARENT` attachment to `explorer.exe`) to avoid cross-process input-queue deadlocks. Desktop Z-order and `Win+D` survival are driven by out-of-context `SetWinEventHook` hooks (`EVENT_SYSTEM_FOREGROUND`, `EVENT_SYSTEM_MINIMIZESTART`, `EVENT_SYSTEM_MINIMIZEEND`) and `TaskbarCreated`, coalesced into a non-blocking `PostMessageW` pass that applies `SetWindowPos(..., SWP_ASYNCWINDOWPOS)`.
- Registers global `Ctrl+Shift+Alt+D` via `RegisterHotKey`.

## Icon Normalization (`crates/common/src/icon_norm.rs`)

Pinned `.lnk`, `.exe`, and `.url` icons are extracted via `IShellItemImageFactory` (falling back to `ExtractIconExW` / `SHGetFileInfoW` with alpha-mask fixup), trimmed of transparent padding, and aspect-scaled (`CatmullRom` upscale for small icons, `Lanczos3` downscale for large icons) into an `82x82` active area centered on a `96x96` RGBA PNG (`data/icons/<id>.png`).

## Headless Preview Scenes

`deskpin-ui.exe` supports `--snap` / `--tree` / `--script` for headless visual checks without touching live config, desktop icons, or the singleton mutex:

| Window | Scene | Size | Covers |
|---|---|---|---|
| `bento-0` | `locked-dark` | `760x520` | Dark frosted surface, locked header, normalized icons |
| `bento-0` | `locked-light` | `760x520` | Light frosted surface and contrast |
| `bento-0` | `locked-solid` | `760x520` | Opaque card surface (glass off) |
| `bento-0` | `admin-dark` | `760x520` | Admin toolbar, selection bar, resize grip |
| `bento-0` | `drop-hover` | `760x520` | Drag-and-drop overlay |
| `bento-0` | `empty` | `760x520` | Empty container state |
| `bento-0` | `worst` | `760x520` | Stress test (36 items, short and long unbroken titles) |
| `bento-0` | `launching` | `760x520` | Inline cooldown ring, countdown, and re-click shake |
| `bento-0` | `temp-popup` | `520x340` | Ephemeral "Newly Installed" container and Admin actions |
| `settings` | `settings-universal` | `540x680` | Universal settings (dark) |
| `settings` | `settings-bento` | `540x680` | Per-container overrides |
| `settings` | `settings-light` | `540x680` | Universal settings (light) |
| `settings` | `pin-setup` | `420x380` | First-run PIN setup |
| `settings` | `pin-unlock` | `420x340` | PIN unlock and error banner |
