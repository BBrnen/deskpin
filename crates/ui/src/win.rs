//! Win32 desktop integration for `deskpin-ui.exe`:
//! - Strict CLI argument parsing (`--service-pid <pid> --pipe-key <16hex>` or empty for standalone)
//! - Single-instance per Windows session (`Local\Deskpin.UI.<session>` mutex + `Takeover` event)
//! - PID-authenticated Lifeline Named Pipe client
//! - Truly frameless `WS_POPUP | WS_EX_TOOLWINDOW` Bento style with `WM_NCCALCSIZE`, `WM_NCPAINT`,
//!   `WM_NCACTIVATE`, and `WM_STYLECHANGING` guards (zero classic Win32 titlebar bar on click!)
//! - Ownerless (zero cross-process `GWLP_HWNDPARENT`!) event-driven desktop Z-order & `Win+D`
//!   survival via non-blocking `PostMessageW(WM_APP_DESKTOP_ZORDER)` + `SWP_ASYNCWINDOWPOS`
//! - True system-wide `Ctrl+Shift+Alt+D` global hotkey via `RegisterHotKey`

use std::os::windows::io::{AsRawHandle, IntoRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use common::pipe::windows::{
    SecurityDescriptor, check, current_token, image_path, logon_sid, open_pipe, owned, pipe_name,
    session_id, wide,
};
use common::pipe::{self, ServiceMsg, UiMsg, VERSION};
use rune::WindowHandle;
use rune::raw_window_handle::RawWindowHandle;
use tokio::io::{AsyncRead, ReadHalf};
use tokio::net::windows::named_pipe::NamedPipeClient;
use tokio::sync::mpsc;
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_ABANDONED,
    WAIT_OBJECT_0, WPARAM,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, INFINITE, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    ReleaseMutex, ResetEvent, SetEvent, WaitForSingleObject,
};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EnumWindows,
    GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId, HWND_BOTTOM, HWND_TOP, IsIconic,
    IsWindow, IsWindowVisible, MB_ICONERROR, MB_OK, MessageBoxW, PostMessageW,
    RegisterWindowMessageW, SC_CLOSE, SC_MINIMIZE, SIZE_MINIMIZED, SM_CXSCREEN, SM_CYSCREEN,
    SPI_GETWORKAREA, SPI_SETDESKWALLPAPER, STYLESTRUCT, SW_HIDE, SW_RESTORE, SW_SHOWNA,
    SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, ShowWindowAsync, SystemParametersInfoW, WINDOWPOS, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_APP, WM_CLOSE, WM_HOTKEY, WM_NCACTIVATE, WM_NCCALCSIZE,
    WM_NCDESTROY, WM_NCPAINT, WM_SETTINGCHANGE, WM_SIZE, WM_STYLECHANGING, WM_SYSCOMMAND,
    WM_WINDOWPOSCHANGING, WS_BORDER, WS_CAPTION, WS_DLGFRAME, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
    WS_THICKFRAME,
};

const RETRY: Duration = Duration::from_secs(1);
const PIPE_IO_TIMEOUT: Duration = Duration::from_secs(5);
const GUARD_ID: usize = 0xD35C;
const HOTKEY_ADMIN_ID: i32 = 0xD35C;
const WM_APP_DESKTOP_ZORDER: u32 = WM_APP + 0x50;
const FRAME_BITS: u32 = WS_CAPTION
    | WS_BORDER
    | WS_DLGFRAME
    | WS_SYSMENU
    | WS_THICKFRAME
    | WS_MINIMIZEBOX
    | WS_MAXIMIZEBOX;

/// Global customer-locked state read lock-free inside `guard_proc` and `WM_APP_DESKTOP_ZORDER`.
static LOCKED_MODE: AtomicBool = AtomicBool::new(true);
/// True while Windows desktop (`Progman` / `WorkerW`) is active (e.g. `Win+D` Show Desktop).
static DESKTOP_FOREGROUND: AtomicBool = AtomicBool::new(false);
/// Coalesces rapid foreground/minimize/lock notifications into a single posted UI-thread pass.
static ZORDER_PENDING: AtomicBool = AtomicBool::new(false);
/// Re-entrancy guard preventing `WM_APP_DESKTOP_ZORDER` from ever triggering a message storm.
static IN_ZORDER_APPLY: AtomicBool = AtomicBool::new(false);
/// Anchor Bento HWND (`bento-0`) used as the lock-free `PostMessageW` target on the UI thread.
static ANCHOR_HWND: AtomicUsize = AtomicUsize::new(0);
/// Tracked live Bento HWNDs for UI-thread Z-order & Win+D synchronization.
static BENTO_HWNDS: OnceLock<Mutex<Vec<usize>>> = OnceLock::new();
type NotifyCb = Arc<dyn Fn() + Send + Sync>;
/// Lock-free callback notified when Windows changes the desktop wallpaper (`WM_SETTINGCHANGE`).
static WALLPAPER_NOTIFY: OnceLock<NotifyCb> = OnceLock::new();
/// Lock-free callback notified when `explorer.exe` restarts (`TaskbarCreated`).
static TASKBAR_CREATED_NOTIFY: OnceLock<NotifyCb> = OnceLock::new();
/// Lock-free callback notified when the global `Ctrl+Shift+Alt+D` hotkey fires (`WM_HOTKEY`).
static HOTKEY_NOTIFY: OnceLock<NotifyCb> = OnceLock::new();
static FOREGROUND_HOOK: AtomicUsize = AtomicUsize::new(0);
static MINIMIZE_HOOK: AtomicUsize = AtomicUsize::new(0);
static HOTKEY_HWND: AtomicUsize = AtomicUsize::new(0);
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

fn bento_hwnds() -> &'static Mutex<Vec<usize>> {
    BENTO_HWNDS.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn set_wallpaper_notify(cb: NotifyCb) {
    let _ = WALLPAPER_NOTIFY.set(cb);
}

pub fn set_taskbar_created_notify(cb: NotifyCb) {
    let _ = TASKBAR_CREATED_NOTIFY.set(cb);
}

pub fn set_hotkey_notify(cb: NotifyCb) {
    let _ = HOTKEY_NOTIFY.set(cb);
}

/// Parses `--service-pid <pid> --pipe-key <16hex>` (launched by `deskpin-service.exe`) or empty
/// args for standalone double-click testing.
pub fn service_arg(args: &[String]) -> Result<Option<(u32, u64)>> {
    match args {
        [] => Ok(None),
        [pid_flag, pid, key_flag, key]
            if pid_flag == "--service-pid" && key_flag == "--pipe-key" =>
        {
            let pid: u32 = pid.parse().context("--service-pid must be a process ID")?;
            if pid == 0 {
                bail!("--service-pid cannot be zero");
            }
            if key.len() != 16 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
                bail!("--pipe-key must be 16 hex digits");
            }
            Ok(Some((pid, u64::from_str_radix(key, 16)?)))
        }
        _ => bail!(
            "usage: deskpin-ui (standalone, or launched by deskpin-service with --service-pid and --pipe-key)"
        ),
    }
}

/// Pure style transformer tested by unit tests and applied to every Bento window.
pub fn bento_styles(style: u32, ex: u32) -> (u32, u32) {
    (
        (style & !FRAME_BITS) | WS_POPUP,
        (ex | WS_EX_TOOLWINDOW) & !(WS_EX_APPWINDOW | WS_EX_WINDOWEDGE | WS_EX_TOPMOST),
    )
}

/// Messages swallowed by the Bento close/minimize guard.
pub fn swallows_close_or_minimize(msg: u32, wparam: usize) -> bool {
    let sc = wparam & 0xFFF0;
    msg == WM_CLOSE
        || (msg == WM_SYSCOMMAND && (sc == SC_CLOSE as usize || sc == SC_MINIMIZE as usize))
}

/// Returns the direct Win32 `LRESULT` for non-client frame messages so Windows 10 NEVER paints a
/// classic white `"Deskpin"` caption bar when clicking or activating a Bento window.
pub fn nonclient_override(msg: u32, wparam: usize) -> Option<LRESULT> {
    match msg {
        WM_NCCALCSIZE if wparam != 0 => Some(0),
        WM_NCPAINT => Some(0),
        WM_NCACTIVATE => Some(1),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForegroundKind {
    Desktop,
    OwnProcess,
    Taskbar,
    OtherApp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZOrderAction {
    RaiseAboveDesktop,
    PushToBottom,
    LeaveUnchanged,
}

/// Pure desktop Z-order state transition tested by unit tests and applied inside `WM_APP_DESKTOP_ZORDER`.
pub fn resolve_zorder(
    fg: ForegroundKind,
    prev_desktop_fg: bool,
    locked: bool,
    force_lock_push: bool,
) -> (bool, ZOrderAction) {
    let next_desktop_fg = match fg {
        ForegroundKind::Desktop => true,
        ForegroundKind::OwnProcess | ForegroundKind::Taskbar => prev_desktop_fg,
        ForegroundKind::OtherApp => false,
    };
    let action = match (fg, next_desktop_fg, locked) {
        (ForegroundKind::Desktop, true, _) => ZOrderAction::RaiseAboveDesktop,
        (ForegroundKind::OtherApp, false, true) => ZOrderAction::PushToBottom,
        (_, false, true) if force_lock_push => ZOrderAction::PushToBottom,
        _ => ZOrderAction::LeaveUnchanged,
    };
    (next_desktop_fg, action)
}

/// Posts a coalesced, non-blocking `WM_APP_DESKTOP_ZORDER` to the anchor Bento HWND so Z-order
/// work ALWAYS runs on the UI thread (never inside a WinEvent hook or the pipe thread!).
fn post_desktop_zorder(force_lock_push: bool) {
    let anchor = ANCHOR_HWND.load(Ordering::Acquire);
    if anchor == 0 {
        return;
    }
    if !force_lock_push && ZORDER_PENDING.swap(true, Ordering::AcqRel) {
        return;
    }
    if force_lock_push {
        ZORDER_PENDING.store(true, Ordering::Release);
    }
    let ok = unsafe {
        PostMessageW(
            anchor as HWND,
            WM_APP_DESKTOP_ZORDER,
            usize::from(force_lock_push),
            0,
        )
    };
    if ok == 0 {
        ZORDER_PENDING.store(false, Ordering::Release);
    }
}

/// Updates customer lock mode and posts an asynchronous Z-order sync to the UI thread.
pub fn set_locked_mode(locked: bool) {
    let prev = LOCKED_MODE.swap(locked, Ordering::SeqCst);
    if prev != locked && locked {
        post_desktop_zorder(true);
    }
}

/// Installs the frameless tool-window style, non-client caption suppressor, close/minimize guard,
/// optional global `Ctrl+Shift+Alt+D` hotkey, and non-blocking event-driven Z-order hooks.
/// Deliberately NEVER sets cross-process `GWLP_HWNDPARENT` (which attaches input queues to
/// `explorer.exe` and causes intermittent 5s "Not Responding" deadlocks).
pub fn configure_bento_window(w: &WindowHandle, register_hotkey: bool) {
    install_desktop_hooks_once();
    let _ = w.with_raw_handle(|h| {
        if let RawWindowHandle::Win32(h) = h.as_raw() {
            let hwnd = h.hwnd.get() as HWND;
            register_bento_hwnd(hwnd as usize);
            if register_hotkey {
                ANCHOR_HWND.store(hwnd as usize, Ordering::Release);
            }
            unsafe {
                SetWindowSubclass(hwnd, Some(guard_proc), GUARD_ID, 0);
                let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
                let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
                let (ns, nex) = bento_styles(style, ex);
                if ns != style {
                    SetWindowLongPtrW(hwnd, GWL_STYLE, ns as isize);
                }
                if nex != ex {
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, nex as isize);
                }

                if register_hotkey && HOTKEY_HWND.load(Ordering::Relaxed) == 0 {
                    let ok = RegisterHotKey(
                        hwnd,
                        HOTKEY_ADMIN_ID,
                        MOD_CONTROL | MOD_SHIFT | MOD_ALT | MOD_NOREPEAT,
                        b'D' as u32,
                    );
                    if ok != 0 {
                        HOTKEY_HWND.store(hwnd as usize, Ordering::SeqCst);
                    } else {
                        tracing::warn!(
                            "RegisterHotKey(Ctrl+Shift+Alt+D) failed: {}",
                            std::io::Error::last_os_error()
                        );
                    }
                }

                // Force frame recalculation with WM_NCCALCSIZE=0 so client rect == window rect.
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_FRAMECHANGED
                        | SWP_NOMOVE
                        | SWP_NOSIZE
                        | SWP_NOZORDER
                        | SWP_NOACTIVATE
                        | SWP_NOOWNERZORDER,
                );
                let desktop_fg = DESKTOP_FOREGROUND.load(Ordering::Relaxed);
                let insert_after = if LOCKED_MODE.load(Ordering::Relaxed) && !desktop_fg {
                    HWND_BOTTOM
                } else {
                    HWND_TOP
                };
                SetWindowPos(
                    hwnd,
                    insert_after,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE
                        | SWP_NOSIZE
                        | SWP_NOACTIVATE
                        | SWP_NOOWNERZORDER
                        | SWP_ASYNCWINDOWPOS,
                );
                // Taskbar reads WS_EX_TOOLWINDOW on visibility transition if window was already shown.
                if nex != ex && IsWindowVisible(hwnd) != 0 {
                    ShowWindow(hwnd, SW_HIDE);
                    ShowWindow(hwnd, SW_SHOWNA);
                }
            }
        }
    });
}

/// Sets a Bento window's physical outer position and size directly without triggering animation lag.
pub fn set_window_rect(w: &WindowHandle, x: i32, y: i32, width: u32, height: u32) {
    let _ = w.with_raw_handle(|h| {
        if let RawWindowHandle::Win32(h) = h.as_raw() {
            let hwnd = h.hwnd.get() as HWND;
            unsafe {
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    x,
                    y,
                    width as i32,
                    height as i32,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
        }
    });
}

fn register_bento_hwnd(raw: usize) {
    if let Ok(mut list) = bento_hwnds().lock()
        && !list.contains(&raw)
    {
        list.push(raw);
    }
}

fn unregister_bento_hwnd(raw: usize) {
    if let Ok(mut list) = bento_hwnds().lock() {
        list.retain(|&h| h != raw);
    }
}

fn install_desktop_hooks_once() {
    if TASKBAR_CREATED_MSG.load(Ordering::Relaxed) == 0 {
        let msg_w = wide("TaskbarCreated");
        let id = unsafe { RegisterWindowMessageW(msg_w.as_ptr()) };
        if id != 0 {
            TASKBAR_CREATED_MSG.store(id, Ordering::Relaxed);
        }
    }
    if FOREGROUND_HOOK.load(Ordering::Relaxed) == 0 {
        unsafe {
            DESKTOP_FOREGROUND.store(
                classify_foreground(GetForegroundWindow()) == ForegroundKind::Desktop,
                Ordering::SeqCst,
            );
            let hook: HWINEVENTHOOK = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                null_mut(),
                Some(foreground_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            if !hook.is_null() {
                let prev = FOREGROUND_HOOK.swap(hook as usize, Ordering::SeqCst);
                if prev != 0 {
                    UnhookWinEvent(prev as HWINEVENTHOOK);
                }
            }
        }
    }
    if MINIMIZE_HOOK.load(Ordering::Relaxed) == 0 {
        unsafe {
            // Scope minimize hook to OUR OWN PID only (zero cross-process hook traffic!).
            let hook: HWINEVENTHOOK = SetWinEventHook(
                EVENT_SYSTEM_MINIMIZESTART,
                EVENT_SYSTEM_MINIMIZEEND,
                null_mut(),
                Some(minimize_event_proc),
                std::process::id(),
                0,
                WINEVENT_OUTOFCONTEXT,
            );
            if !hook.is_null() {
                let prev = MINIMIZE_HOOK.swap(hook as usize, Ordering::SeqCst);
                if prev != 0 {
                    UnhookWinEvent(prev as HWINEVENTHOOK);
                }
            }
        }
    }
}

pub fn uninstall_desktop_hooks() {
    let prev_fg = FOREGROUND_HOOK.swap(0, Ordering::SeqCst);
    if prev_fg != 0 {
        unsafe {
            UnhookWinEvent(prev_fg as HWINEVENTHOOK);
        }
    }
    let prev_min = MINIMIZE_HOOK.swap(0, Ordering::SeqCst);
    if prev_min != 0 {
        unsafe {
            UnhookWinEvent(prev_min as HWINEVENTHOOK);
        }
    }
    let hk = HOTKEY_HWND.swap(0, Ordering::SeqCst);
    if hk != 0 {
        unsafe {
            UnregisterHotKey(hk as HWND, HOTKEY_ADMIN_ID);
        }
    }
}

/// Classifies `hwnd` using fast kernel-side `GetClassNameW` / `GetWindowThreadProcessId` only
/// (NEVER sends a cross-process `SendMessage`!).
unsafe fn classify_foreground(hwnd: HWND) -> ForegroundKind {
    if hwnd.is_null() {
        return ForegroundKind::OtherApp;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid == std::process::id() {
        return ForegroundKind::OwnProcess;
    }
    let mut cls = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32) };
    if len <= 0 {
        return ForegroundKind::OtherApp;
    }
    let name = String::from_utf16_lossy(&cls[..len as usize]);
    match name.as_str() {
        "Progman" | "WorkerW" => ForegroundKind::Desktop,
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" => ForegroundKind::Taskbar,
        _ => ForegroundKind::OtherApp,
    }
}

unsafe extern "system" fn foreground_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    // Non-blocking, lock-free wakeup: actual Z-order runs in WM_APP_DESKTOP_ZORDER on UI thread.
    post_desktop_zorder(false);
}

unsafe extern "system" fn minimize_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    post_desktop_zorder(false);
}

struct ZOrderGuard;
impl Drop for ZOrderGuard {
    fn drop(&mut self) {
        IN_ZORDER_APPLY.store(false, Ordering::Release);
    }
}

fn apply_desktop_zorder_on_ui_thread(force_lock_push: bool) {
    ZORDER_PENDING.store(false, Ordering::Release);
    if IN_ZORDER_APPLY.swap(true, Ordering::AcqRel) {
        return;
    }
    let _guard = ZOrderGuard;

    let fg = unsafe { classify_foreground(GetForegroundWindow()) };
    let prev_desktop_fg = DESKTOP_FOREGROUND.load(Ordering::Relaxed);
    let locked = LOCKED_MODE.load(Ordering::Relaxed);
    let (next_desktop_fg, action) = resolve_zorder(fg, prev_desktop_fg, locked, force_lock_push);
    DESKTOP_FOREGROUND.store(next_desktop_fg, Ordering::SeqCst);

    let handles: Vec<usize> = bento_hwnds().lock().map(|g| g.clone()).unwrap_or_default();
    for raw in handles {
        let hwnd = raw as HWND;
        unsafe {
            if IsWindow(hwnd) == 0 {
                continue;
            }
            let was_iconic = IsIconic(hwnd) != 0;
            if was_iconic {
                ShowWindowAsync(hwnd, SW_RESTORE);
            }
            if IsWindowVisible(hwnd) == 0 && !was_iconic {
                continue;
            }
            match action {
                ZOrderAction::RaiseAboveDesktop => {
                    SetWindowPos(
                        hwnd,
                        HWND_TOP,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE
                            | SWP_NOSIZE
                            | SWP_NOACTIVATE
                            | SWP_SHOWWINDOW
                            | SWP_ASYNCWINDOWPOS,
                    );
                }
                ZOrderAction::PushToBottom => {
                    SetWindowPos(
                        hwnd,
                        HWND_BOTTOM,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                    );
                }
                ZOrderAction::LeaveUnchanged => {
                    if was_iconic && next_desktop_fg {
                        SetWindowPos(
                            hwnd,
                            HWND_TOP,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE
                                | SWP_NOSIZE
                                | SWP_NOACTIVATE
                                | SWP_SHOWWINDOW
                                | SWP_ASYNCWINDOWPOS,
                        );
                    }
                }
            }
        }
    }
}

unsafe extern "system" fn guard_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    unsafe {
        // 1. Suppress all non-client frame painting so clicking a Bento NEVER paints a classic
        //    Windows 10 white "Deskpin" titlebar!
        if let Some(res) = nonclient_override(msg, wparam) {
            return res;
        }
        // 2. Prevent anything (winit or Windows) from re-adding WS_CAPTION / WS_BORDER / WS_THICKFRAME.
        if msg == WM_STYLECHANGING && lparam != 0 {
            let ss = &mut *(lparam as *mut STYLESTRUCT);
            if wparam == GWL_STYLE as usize {
                ss.styleNew = (ss.styleNew & !FRAME_BITS) | WS_POPUP;
            } else if wparam == GWL_EXSTYLE as usize {
                ss.styleNew = (ss.styleNew | WS_EX_TOOLWINDOW)
                    & !(WS_EX_APPWINDOW | WS_EX_WINDOWEDGE | WS_EX_TOPMOST);
            }
        }
        // 3. Block close & minimize attempts (Alt+F4, WM_CLOSE, SC_CLOSE, SC_MINIMIZE).
        if swallows_close_or_minimize(msg, wparam) {
            return 0;
        }
        if msg == WM_SIZE && wparam == SIZE_MINIMIZED as usize {
            ShowWindowAsync(hwnd, SW_RESTORE);
            post_desktop_zorder(false);
            return 0;
        }
        // 4. Coalesced non-blocking desktop Z-order & Win+D pass on the UI thread.
        if msg == WM_APP_DESKTOP_ZORDER {
            apply_desktop_zorder_on_ui_thread(wparam != 0);
            return 0;
        }
        // 5. Global Ctrl+Shift+Alt+D Admin hotkey (lock-free callback dispatch).
        if msg == WM_HOTKEY && wparam == HOTKEY_ADMIN_ID as usize {
            if let Some(cb) = HOTKEY_NOTIFY.get() {
                cb();
            }
            return 0;
        }
        // 6. Keep locked Bentos cleanly behind normal apps/games (never fights Win+D HWND_TOP!).
        if msg == WM_WINDOWPOSCHANGING
            && LOCKED_MODE.load(Ordering::Relaxed)
            && !DESKTOP_FOREGROUND.load(Ordering::Relaxed)
            && !IN_ZORDER_APPLY.load(Ordering::Relaxed)
            && lparam != 0
        {
            let wp = &mut *(lparam as *mut WINDOWPOS);
            wp.hwndInsertAfter = HWND_BOTTOM;
            wp.flags &= !SWP_NOZORDER;
            wp.flags |= SWP_NOOWNERZORDER;
        }
        // 7. Refresh 1/4-res blurred wallpaper backdrop asynchronously once (anchor only) when Windows changes wallpaper.
        if msg == WM_SETTINGCHANGE
            && wparam == SPI_SETDESKWALLPAPER as usize
            && hwnd as usize == ANCHOR_HWND.load(Ordering::Relaxed)
            && let Some(cb) = WALLPAPER_NOTIFY.get()
        {
            cb();
        }
        // 8. Explorer restart recovery (`TaskbarCreated`): return 0 here so winit's WndProc NEVER
        //    calls synchronous `ITaskbarList::AddTab()` back into a restarting `explorer.exe`
        //    (which both deadlocks the UI thread during Explorer restarts AND adds our
        //    WS_EX_TOOLWINDOW Bentos to the taskbar!). Re-sync Z-order and HideIcons asynchronously.
        let tb_msg = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
        if tb_msg != 0 && msg == tb_msg {
            post_desktop_zorder(false);
            if hwnd as usize == ANCHOR_HWND.load(Ordering::Relaxed)
                && let Some(cb) = TASKBAR_CREATED_NOTIFY.get()
            {
                cb();
            }
            return 0;
        }
        if msg == WM_NCDESTROY {
            let raw = hwnd as usize;
            let _ = ANCHOR_HWND.compare_exchange(raw, 0, Ordering::SeqCst, Ordering::Relaxed);
            if HOTKEY_HWND
                .compare_exchange(raw, 0, Ordering::SeqCst, Ordering::Relaxed)
                .is_ok()
            {
                UnregisterHotKey(hwnd, HOTKEY_ADMIN_ID);
            }
            unregister_bento_hwnd(raw);
            RemoveWindowSubclass(hwnd, Some(guard_proc), GUARD_ID);
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}

/// Primary monitor's work area `(left, top, right, bottom)` in physical pixels.
pub fn work_area() -> (i32, i32, i32, i32) {
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut r as *mut RECT).cast(), 0) };
    if ok != 0 && r.right > r.left && r.bottom > r.top {
        (r.left, r.top, r.right, r.bottom)
    } else {
        let (w, h) = primary_screen_size();
        (0, 0, w as i32, h as i32)
    }
}

pub fn primary_screen_size() -> (u32, u32) {
    unsafe {
        let w = GetSystemMetrics(SM_CXSCREEN).max(640) as u32;
        let h = GetSystemMetrics(SM_CYSCREEN).max(480) as u32;
        (w, h)
    }
}

pub fn cursor_pos() -> Option<(i32, i32)> {
    let mut pt = POINT { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut pt) } != 0).then_some((pt.x, pt.y))
}

pub fn init_logs(session: u32) -> Result<tracing_appender::non_blocking::WorkerGuard> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA missing")?)
        .join("Deskpin")
        .join("logs");
    std::fs::create_dir_all(&dir).context("creating Deskpin UI log directory")?;
    let file = tracing_appender::rolling::daily(dir, format!("deskpin-ui-{session}.log"));
    let (writer, guard) = tracing_appender::non_blocking(file);
    tracing_subscriber::fmt()
        .with_writer(writer)
        .try_init()
        .map_err(|e| anyhow!("starting UI log: {e}"))?;
    Ok(guard)
}

pub fn show_error(message: &str) {
    let text = wide(format!("{message}\n\nDeskpin UI could not start."));
    let title = wide("Deskpin");
    unsafe {
        MessageBoxW(
            null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// Per-session singleton mutex + Takeover event.
pub struct Instance {
    mutex: OwnedHandle,
    takeover: Arc<OwnedHandle>,
}

impl Instance {
    pub fn acquire(session: u32, managed: bool) -> Result<Option<Self>> {
        let sid = logon_sid(&current_token()?)?;
        let security = SecurityDescriptor::for_logon(&sid, false)?;
        let attrs = security.attributes();
        let tag = instance_tag();
        let mutex_name = match &tag {
            Some(t) => wide(format!(r"Local\Deskpin.UI.{session}.{t}")),
            None => wide(format!(r"Local\Deskpin.UI.{session}")),
        };
        let event_name = match &tag {
            Some(t) => wide(format!(r"Local\Deskpin.UI.Takeover.{session}.{t}")),
            None => wide(format!(r"Local\Deskpin.UI.Takeover.{session}")),
        };
        let raw = unsafe { CreateMutexW(&attrs, 1, mutex_name.as_ptr()) };
        let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let mutex = unsafe { owned(raw)? };
        let takeover = Arc::new(unsafe { owned(CreateEventW(&attrs, 0, 0, event_name.as_ptr()))? });
        if existed {
            if !managed {
                focus_existing(session);
                return Ok(None);
            }
            unsafe {
                check(SetEvent(takeover.as_raw_handle()))?;
            }
            match unsafe { WaitForSingleObject(mutex.as_raw_handle(), 5000) } {
                WAIT_OBJECT_0 | WAIT_ABANDONED => {}
                _ => bail!("existing deskpin-ui did not release its session lock"),
            }
        }
        unsafe {
            check(ResetEvent(takeover.as_raw_handle()))?;
        }
        Ok(Some(Self { mutex, takeover }))
    }

    pub fn listen(
        &self,
        on_takeover: impl FnOnce() + Send + 'static,
    ) -> Result<std::thread::JoinHandle<()>> {
        let event = self.takeover.clone();
        std::thread::Builder::new()
            .name("deskpin-singleton".into())
            .spawn(move || {
                if unsafe { WaitForSingleObject(event.as_raw_handle(), INFINITE) } == WAIT_OBJECT_0
                {
                    on_takeover();
                }
            })
            .context("starting singleton listener")
    }

    pub fn signal_exit(&self) {
        unsafe {
            let _ = SetEvent(self.takeover.as_raw_handle());
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.mutex.as_raw_handle());
        }
    }
}

/// Optional isolated instance tag for CI/smoke tests so an installed Windows service does not
/// fight a temporary test process over the per-session singleton mutex.
fn instance_tag() -> Option<String> {
    let raw = std::env::var("DESKPIN_INSTANCE_TAG").ok()?;
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(24)
        .collect();
    (!clean.is_empty()).then_some(clean)
}

fn same_exe(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

fn focus_existing(session: u32) {
    struct Focus {
        session: u32,
        exe: PathBuf,
    }
    unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> i32 {
        let f = unsafe { &*(data as *const Focus) };
        if unsafe { IsWindowVisible(window) } == 0 {
            return 1;
        }
        let mut title = [0u16; 128];
        let len = unsafe { GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32) };
        let title = String::from_utf16_lossy(&title[..len.max(0) as usize]);
        if !title.starts_with("Deskpin") {
            return 1;
        }
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(window, &mut pid);
        }
        if session_id(pid).ok() != Some(f.session) {
            return 1;
        }
        let Ok(proc_h) = (unsafe { owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid)) })
        else {
            return 1;
        };
        if !image_path(&proc_h).is_ok_and(|p| same_exe(&p, &f.exe)) {
            return 1;
        }
        unsafe {
            ShowWindow(window, SW_RESTORE);
            SetForegroundWindow(window);
        }
        0
    }
    if let Ok(exe) = std::env::current_exe() {
        let focus = Focus { session, exe };
        unsafe {
            EnumWindows(Some(visit), (&focus as *const Focus) as LPARAM);
        }
    }
}

/// Runs the background Lifeline Named Pipe client, verifying `GetNamedPipeServerProcessId == service_pid`.
pub async fn run_pipe_client(
    service_pid: u32,
    session: u32,
    pipe_key: u64,
    mut requests: mpsc::UnboundedReceiver<UiMsg>,
    on_msg: Arc<dyn Fn(ServiceMsg) + Send + Sync>,
    mut stop: tokio::sync::oneshot::Receiver<()>,
) {
    let name = pipe_name(session, pipe_key);
    loop {
        tokio::select! {
            _ = &mut stop => return,
            res = connect_once(service_pid, &name, &mut requests, &on_msg) => {
                if let Err(e) = res {
                    tracing::warn!("Lifeline pipe disconnected (retrying in 1 s): {e:#}");
                }
            }
        }
        tokio::select! {
            _ = &mut stop => return,
            _ = tokio::time::sleep(RETRY) => {}
        }
    }
}

async fn connect_once(
    service_pid: u32,
    name: &str,
    requests: &mut mpsc::UnboundedReceiver<UiMsg>,
    on_msg: &Arc<dyn Fn(ServiceMsg) + Send + Sync>,
) -> Result<()> {
    let raw = open_pipe(name)?;
    let mut peer = 0;
    unsafe { check(GetNamedPipeServerProcessId(raw.as_raw_handle(), &mut peer))? };
    if peer != service_pid {
        bail!("pipe server PID {peer} does not match launching deskpin-service PID {service_pid}");
    }
    let pipe_client = unsafe { NamedPipeClient::from_raw_handle(raw.into_raw_handle())? };
    let (mut reader, mut writer) = tokio::io::split(pipe_client);
    let first = tokio::time::timeout(PIPE_IO_TIMEOUT, async {
        pipe::write(&mut writer, &UiMsg::Hello { protocol: VERSION }).await?;
        let msg: ServiceMsg = pipe::read(&mut reader).await?;
        Ok::<_, std::io::Error>(msg)
    })
    .await??;
    on_msg(first);
    while requests.try_recv().is_ok() {}
    let reads = read_loop(&mut reader, on_msg);
    tokio::pin!(reads);
    loop {
        tokio::select! {
            res = &mut reads => return res,
            Some(req) = requests.recv() => {
                tokio::time::timeout(PIPE_IO_TIMEOUT, pipe::write(&mut writer, &req)).await??;
            }
        }
    }
}

async fn read_loop<R: AsyncRead>(
    reader: &mut ReadHalf<R>,
    on_msg: &Arc<dyn Fn(ServiceMsg) + Send + Sync>,
) -> Result<()> {
    loop {
        let msg: ServiceMsg = pipe::read(reader).await?;
        on_msg(msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_service_cli_args() {
        let full = |pid: &str, key: &str| -> Vec<String> {
            ["--service-pid", pid, "--pipe-key", key]
                .map(String::from)
                .to_vec()
        };
        assert_eq!(service_arg(&[]).unwrap(), None);
        assert_eq!(
            service_arg(&full("404", "00000000000000fF")).unwrap(),
            Some((404, 0xff))
        );
        for bad in [
            full("0", "00000000000000ab"),
            full("-5", "00000000000000ab"),
            full("abc", "00000000000000ab"),
            full("12", "ab"),
            full("12", "000000000000000z"),
            vec!["--service-pid".into(), "12".into()],
            vec!["--unknown".into()],
        ] {
            assert!(service_arg(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn bento_styles_strip_frame_and_suppress_nonclient_caption_painting() {
        let style = WS_CAPTION
            | WS_BORDER
            | WS_DLGFRAME
            | WS_SYSMENU
            | WS_THICKFRAME
            | WS_MINIMIZEBOX
            | WS_MAXIMIZEBOX;
        let ex = WS_EX_APPWINDOW | WS_EX_WINDOWEDGE | WS_EX_TOPMOST;
        let (s, e) = bento_styles(style, ex);
        assert_eq!(s, WS_POPUP);
        assert_eq!(e, WS_EX_TOOLWINDOW);
        assert_eq!(bento_styles(s, e), (s, e));

        assert_eq!(nonclient_override(WM_NCCALCSIZE, 1), Some(0));
        assert_eq!(nonclient_override(WM_NCCALCSIZE, 0), None);
        assert_eq!(nonclient_override(WM_NCPAINT, 0), Some(0));
        assert_eq!(nonclient_override(WM_NCACTIVATE, 1), Some(1));
        assert_eq!(nonclient_override(WM_NCACTIVATE, 0), Some(1));
        assert_eq!(nonclient_override(WM_CLOSE, 0), None);

        assert!(swallows_close_or_minimize(WM_CLOSE, 0));
        assert!(swallows_close_or_minimize(WM_SYSCOMMAND, SC_CLOSE as usize));
        assert!(swallows_close_or_minimize(
            WM_SYSCOMMAND,
            SC_CLOSE as usize | 0x3
        ));
        assert!(swallows_close_or_minimize(
            WM_SYSCOMMAND,
            SC_MINIMIZE as usize
        ));
        assert!(!swallows_close_or_minimize(WM_SYSCOMMAND, 0xF010)); // SC_MOVE allowed
    }

    #[test]
    fn desktop_zorder_preserves_win_d_visibility_and_pushes_behind_apps() {
        // Win+D focuses Progman/WorkerW -> raise Bentos above desktop and mark desktop_fg = true.
        assert_eq!(
            resolve_zorder(ForegroundKind::Desktop, false, true, false),
            (true, ZOrderAction::RaiseAboveDesktop)
        );
        // Clicking Bento or opening Settings or clicking Taskbar during Win+D keeps desktop_fg
        // true without pushing Bentos behind WorkerW or jumping Bentos over Settings.
        assert_eq!(
            resolve_zorder(ForegroundKind::OwnProcess, true, true, false),
            (true, ZOrderAction::LeaveUnchanged)
        );
        assert_eq!(
            resolve_zorder(ForegroundKind::Taskbar, true, true, false),
            (true, ZOrderAction::LeaveUnchanged)
        );
        // Switching back to Chrome/game (or second Win+D) pushes locked Bentos to desktop layer.
        assert_eq!(
            resolve_zorder(ForegroundKind::OtherApp, true, true, false),
            (false, ZOrderAction::PushToBottom)
        );
        // Admin Mode unlocked: never fight Admin window z-order.
        assert_eq!(
            resolve_zorder(ForegroundKind::OtherApp, false, false, false),
            (false, ZOrderAction::LeaveUnchanged)
        );
        // Re-locking Admin Mode while OwnProcess is focused forces Bentos back to desktop layer.
        assert_eq!(
            resolve_zorder(ForegroundKind::OwnProcess, false, true, true),
            (false, ZOrderAction::PushToBottom)
        );
    }
}
