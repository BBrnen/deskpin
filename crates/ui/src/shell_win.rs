//! Windows Shell integration for Deskpin UI:
//! - `.lnk` resolution via Win32 COM (`IShellLinkW` + `IPersistFile`)
//! - Uniform 128x128 RGBA PNG icon extraction (`IShellItemImageFactory` + `ExtractIconExW` / `SHGetFileInfoW` fallback)
//! - `ShellExecuteW` shortcut launcher (uses vault copy when present so desktop cleanup never breaks pins!)
//! - `GetOpenFileNameW` shortcut file picker (`OFN_NODEREFERENCELINKS`)
//! - Live interactive Desktop icon visibility sync (`HideIcons` + `SHELLDLL_DefView` `WM_COMMAND 0x7402`)

use std::path::Path;
#[cfg(not(windows))]
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
#[cfg(not(windows))]
use common::config::ShortcutEntry;
use common::shortcut_parse::{DropKind, classify_drop_path, parse_url_shortcut, title_from_path};
use common::store::MAX_VAULT_BYTES;

#[derive(Debug, Clone)]
pub struct PreparedShortcut {
    pub title: String,
    pub target: String,
    pub args: String,
    pub workdir: String,
    pub vault_ext: Option<String>,
    pub vault_bytes: Option<Vec<u8>>,
    pub icon_png: Option<Vec<u8>>,
}

/// Parses a dropped or picked `.lnk`, `.url`, or `.exe` path and extracts a uniform 128x128 PNG icon.
pub fn prepare_import(path: &Path) -> Result<PreparedShortcut> {
    let Some(kind) = classify_drop_path(path) else {
        bail!("only .lnk, .exe, and .url files can be pinned");
    };
    if !path.is_file() {
        bail!("file not found: {}", path.display());
    }
    let title = title_from_path(path);
    match kind {
        DropKind::Exe => {
            let target = path.to_string_lossy().into_owned();
            let workdir = path
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let icon_png = extract_icon_png(path, None, 0);
            Ok(PreparedShortcut {
                title,
                target,
                args: String::new(),
                workdir,
                vault_ext: None,
                vault_bytes: None,
                icon_png,
            })
        }
        DropKind::Url => {
            let bytes =
                std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
            let text = String::from_utf8_lossy(&bytes);
            let parsed = parse_url_shortcut(&text)?;
            let icon_png = parsed
                .icon_file
                .as_deref()
                .and_then(|f| extract_icon_from_location(f, parsed.icon_index))
                .or_else(|| extract_icon_png(path, None, 0));
            let vault_bytes = (bytes.len() <= MAX_VAULT_BYTES).then_some(bytes);
            Ok(PreparedShortcut {
                title,
                target: parsed.url,
                args: String::new(),
                workdir: String::new(),
                vault_ext: vault_bytes.as_ref().map(|_| "url".into()),
                vault_bytes,
                icon_png,
            })
        }
        DropKind::Lnk => {
            let bytes =
                std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
            let resolved = resolve_lnk(path).unwrap_or_else(|_| ResolvedLnk {
                target: path.to_string_lossy().into_owned(),
                args: String::new(),
                workdir: String::new(),
                icon_file: None,
                icon_index: 0,
            });
            let icon_png =
                extract_icon_png(path, resolved.icon_file.as_deref(), resolved.icon_index).or_else(
                    || {
                        let target_path = Path::new(&resolved.target);
                        target_path
                            .is_file()
                            .then(|| extract_icon_png(target_path, None, 0))
                            .flatten()
                    },
                );
            let vault_bytes = (bytes.len() <= MAX_VAULT_BYTES).then_some(bytes);
            Ok(PreparedShortcut {
                title,
                target: if resolved.target.trim().is_empty() {
                    path.to_string_lossy().into_owned()
                } else {
                    resolved.target
                },
                args: resolved.args,
                workdir: resolved.workdir,
                vault_ext: vault_bytes.as_ref().map(|_| "lnk".into()),
                vault_bytes,
                icon_png,
            })
        }
    }
}

#[derive(Debug, Clone)]
struct ResolvedLnk {
    target: String,
    args: String,
    workdir: String,
    icon_file: Option<String>,
    icon_index: i32,
}

#[cfg(windows)]
pub use win_impl::{launch_path, launch_shortcut, pick_shortcut_file, sync_desktop_icons};

#[cfg(windows)]
use win_impl::{extract_icon_from_location, extract_icon_png, resolve_lnk};

#[cfg(not(windows))]
fn resolve_lnk(_path: &Path) -> Result<ResolvedLnk> {
    bail!("COM .lnk resolution requires Windows")
}

#[cfg(not(windows))]
fn extract_icon_png(_path: &Path, _icon_file: Option<&str>, _icon_index: i32) -> Option<Vec<u8>> {
    None
}

#[cfg(not(windows))]
fn extract_icon_from_location(_file: &str, _index: i32) -> Option<Vec<u8>> {
    None
}

#[cfg(not(windows))]
pub fn launch_shortcut(_data_dir: &Path, _entry: &ShortcutEntry) -> Result<()> {
    bail!("ShellExecuteW requires Windows")
}

#[cfg(not(windows))]
pub fn launch_path(_path: &Path, _title: &str) -> Result<()> {
    bail!("ShellExecuteW requires Windows")
}

#[cfg(not(windows))]
pub fn pick_shortcut_file() -> Option<PathBuf> {
    None
}

#[cfg(not(windows))]
pub fn sync_desktop_icons(_hide: bool) {}

#[cfg(windows)]
mod win_impl {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};

    use anyhow::{Context, Result, bail};
    use common::config::ShortcutEntry;
    use common::icon_norm::{
        NORM_SIZE, bgra_to_rgba_with_mask, normalize_encoded_to_png, normalize_rgba_to_png,
    };
    use common::pipe::windows::wide;
    use common::store::DeskpinStore;
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, GetDIBits, GetObjectW, HBITMAP, HGDIOBJ,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoUninitialize, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, IShellLinkW, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK,
        SIIGBF_ICONONLY, ShellLink,
    };
    use windows::core::{Interface, PCWSTR};
    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM};
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE, RegCloseKey,
        RegCreateKeyExW, RegSetValueExW,
    };
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR,
        OFN_NODEREFERENCELINKS, OPENFILENAMEW,
    };
    use windows_sys::Win32::UI::Shell::{
        ExtractIconExW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, SHFILEINFOW, SHGFI_ICON,
        SHGFI_LARGEICON, SHGetFileInfoW, ShellExecuteW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, EnumWindows, FindWindowExW, FindWindowW, GetIconInfo, HICON, ICONINFO,
        IsWindowVisible, SMTO_ABORTIFHUNG, SW_SHOWNORMAL, SendMessageTimeoutW, WM_COMMAND,
    };

    use super::ResolvedLnk;

    struct ComGuard(bool);
    impl ComGuard {
        fn init() -> Self {
            // SAFETY: balanced CoUninitialize when CoInitializeEx succeeded on this thread.
            let hr =
                unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
            Self(hr.is_ok())
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn utf16_z(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        OsString::from_wide(&buf[..len])
            .to_string_lossy()
            .into_owned()
    }

    pub(super) fn resolve_lnk(path: &Path) -> Result<ResolvedLnk> {
        let _com = ComGuard::init();
        let path_w = wide(path);
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .context("creating ShellLink COM object")?;
            let persist: IPersistFile = link.cast().context("casting ShellLink to IPersistFile")?;
            persist
                .Load(PCWSTR(path_w.as_ptr()), STGM_READ)
                .context("loading .lnk file")?;

            let mut target_buf = [0u16; 1024];
            let _ = link.GetPath(&mut target_buf, null_mut(), 0);
            let mut args_buf = [0u16; 1024];
            let _ = link.GetArguments(&mut args_buf);
            let mut dir_buf = [0u16; 1024];
            let _ = link.GetWorkingDirectory(&mut dir_buf);
            let mut icon_buf = [0u16; 1024];
            let mut icon_idx = 0i32;
            let _ = link.GetIconLocation(&mut icon_buf, &mut icon_idx);

            let icon_s = utf16_z(&icon_buf);
            Ok(ResolvedLnk {
                target: utf16_z(&target_buf),
                args: utf16_z(&args_buf),
                workdir: utf16_z(&dir_buf),
                icon_file: (!icon_s.trim().is_empty()).then_some(icon_s),
                icon_index: icon_idx,
            })
        }
    }

    /// Extracts an icon from `path` (or explicit `icon_file`/`icon_index`) and normalizes it to a
    /// uniform 128x128 RGBA PNG.
    pub(super) fn extract_icon_png(
        path: &Path,
        icon_file: Option<&str>,
        icon_index: i32,
    ) -> Option<Vec<u8>> {
        if let Some(png) = extract_via_shell_item_image_factory(path) {
            return Some(png);
        }
        if let Some(loc) = icon_file
            && let Some(png) = extract_icon_from_location(loc, icon_index)
        {
            return Some(png);
        }
        extract_via_shgetfileinfo(path)
    }

    pub(super) fn extract_icon_from_location(file: &str, index: i32) -> Option<Vec<u8>> {
        let expanded = expand_env_vars(file);
        let p = Path::new(&expanded);
        if !p.is_file() {
            return None;
        }
        if let Some(ext) = p.extension().and_then(|e| e.to_str())
            && (ext.eq_ignore_ascii_case("ico")
                || ext.eq_ignore_ascii_case("png")
                || ext.eq_ignore_ascii_case("bmp"))
            && let Ok(bytes) = std::fs::read(p)
            && let Ok(png) = normalize_encoded_to_png(&bytes)
        {
            return Some(png);
        }
        let path_w = wide(p);
        let mut large: HICON = null_mut();
        let count = unsafe { ExtractIconExW(path_w.as_ptr(), index, &mut large, null_mut(), 1) };
        if count == 0 || large.is_null() {
            return extract_via_shell_item_image_factory(p);
        }
        let png = hicon_to_normalized_png(large);
        unsafe {
            DestroyIcon(large);
        }
        png
    }

    fn expand_env_vars(input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        let mut rest = input;
        while let Some(start) = rest.find('%') {
            out.push_str(&rest[..start]);
            let after = &rest[start + 1..];
            if let Some(end) = after.find('%') {
                let var = &after[..end];
                if !var.is_empty()
                    && let Ok(val) = std::env::var(var)
                {
                    out.push_str(&val);
                } else {
                    out.push('%');
                    out.push_str(var);
                    out.push('%');
                }
                rest = &after[end + 1..];
            } else {
                out.push_str(&rest[start..]);
                return out;
            }
        }
        out.push_str(rest);
        out
    }

    fn extract_via_shell_item_image_factory(path: &Path) -> Option<Vec<u8>> {
        let _com = ComGuard::init();
        let path_w = wide(path);
        unsafe {
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(PCWSTR(path_w.as_ptr()), None).ok()?;
            let hbmp = factory
                .GetImage(
                    SIZE {
                        cx: NORM_SIZE as i32,
                        cy: NORM_SIZE as i32,
                    },
                    SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
                )
                .ok()?;
            let result = hbitmap_to_normalized_png(hbmp, None);
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
            result
        }
    }

    fn extract_via_shgetfileinfo(path: &Path) -> Option<Vec<u8>> {
        let path_w = wide(path);
        let mut info: SHFILEINFOW = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            SHGetFileInfoW(
                path_w.as_ptr(),
                0,
                &mut info,
                size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON,
            )
        };
        if ok == 0 || info.hIcon.is_null() {
            return None;
        }
        let png = hicon_to_normalized_png(info.hIcon);
        unsafe {
            DestroyIcon(info.hIcon);
        }
        png
    }

    fn hicon_to_normalized_png(hicon: HICON) -> Option<Vec<u8>> {
        let mut ii: ICONINFO = unsafe { std::mem::zeroed() };
        if unsafe { GetIconInfo(hicon, &mut ii) } == 0 {
            return None;
        }
        let res = if !ii.hbmColor.is_null() {
            let mask_opt = (!ii.hbmMask.is_null()).then_some(HBITMAP(ii.hbmMask));
            hbitmap_to_normalized_png(HBITMAP(ii.hbmColor), mask_opt)
        } else {
            None
        };
        unsafe {
            if !ii.hbmColor.is_null() {
                let _ = DeleteObject(HGDIOBJ(ii.hbmColor));
            }
            if !ii.hbmMask.is_null() {
                let _ = DeleteObject(HGDIOBJ(ii.hbmMask));
            }
        }
        res
    }

    fn read_dib_bgra(hbmp: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
        unsafe {
            let mut bm: BITMAP = std::mem::zeroed();
            if GetObjectW(
                HGDIOBJ(hbmp.0),
                size_of::<BITMAP>() as i32,
                Some((&mut bm as *mut BITMAP).cast()),
            ) == 0
            {
                return None;
            }
            let w = u32::try_from(bm.bmWidth).ok()?;
            let h = bm.bmHeight.unsigned_abs();
            if w == 0 || h == 0 || w > 2048 || h > 2048 {
                return None;
            }
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    // Negative height requests top-down DIB rows.
                    biHeight: -(h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let lines = GetDIBits(
                dc,
                hbmp,
                0,
                h,
                Some(buf.as_mut_ptr().cast()),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(dc);
            (lines != 0).then_some((w, h, buf))
        }
    }

    fn hbitmap_to_normalized_png(color: HBITMAP, mask: Option<HBITMAP>) -> Option<Vec<u8>> {
        let (w, h, color_bgra) = read_dib_bgra(color)?;
        let mask_bgra = mask
            .and_then(read_dib_bgra)
            .filter(|(mw, mh, _)| *mw == w && *mh == h)
            .map(|(_, _, b)| b);
        let rgba = bgra_to_rgba_with_mask(&color_bgra, mask_bgra.as_deref()).ok()?;
        normalize_rgba_to_png(w, h, &rgba).ok()
    }

    /// Launches a pinned shortcut via `ShellExecuteW`, preferring the protected vault copy when
    /// available so deleting the original Desktop `.lnk`/`.url` never breaks launching.
    pub fn launch_shortcut(data_dir: &Path, entry: &ShortcutEntry) -> Result<()> {
        // Microsoft requires STA COM initialization on worker threads calling ShellExecuteW.
        let _com = ComGuard::init();
        let store = DeskpinStore::new(data_dir);
        let verb = wide("open");
        if let Some(vault_name) = &entry.vault_file
            && let Some(vault_path) = store.vault_path(vault_name)
            && vault_path.is_file()
        {
            let file_w = wide(&vault_path);
            let dir_w = (!entry.workdir.trim().is_empty()).then(|| wide(&entry.workdir));
            let res = unsafe {
                ShellExecuteW(
                    null_mut(),
                    verb.as_ptr(),
                    file_w.as_ptr(),
                    null(),
                    dir_w.as_ref().map_or(null(), |d| d.as_ptr()),
                    SW_SHOWNORMAL,
                )
            } as isize;
            if res > 32 {
                return Ok(());
            }
        }

        let target_w = wide(entry.target.trim());
        let args_w = (!entry.args.trim().is_empty()).then(|| wide(&entry.args));
        let dir_w = (!entry.workdir.trim().is_empty()).then(|| wide(&entry.workdir));
        let res = unsafe {
            ShellExecuteW(
                null_mut(),
                verb.as_ptr(),
                target_w.as_ptr(),
                args_w.as_ref().map_or(null(), |a| a.as_ptr()),
                dir_w.as_ref().map_or(null(), |d| d.as_ptr()),
                SW_SHOWNORMAL,
            )
        } as isize;
        if res <= 32 {
            bail!(
                "Windows could not launch \"{}\" (ShellExecute code {res})",
                entry.title
            );
        }
        Ok(())
    }

    /// Launches a temporary newly-installed desktop `.lnk` / `.url` directly via `ShellExecuteW`.
    pub fn launch_path(path: &Path, title: &str) -> Result<()> {
        let _com = ComGuard::init();
        let verb = wide("open");
        let file_w = wide(path);
        let res = unsafe {
            ShellExecuteW(
                null_mut(),
                verb.as_ptr(),
                file_w.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        } as isize;
        if res <= 32 {
            bail!("Windows could not launch \"{title}\" (ShellExecute code {res})");
        }
        Ok(())
    }

    /// Native Win32 `GetOpenFileNameW` picker (`OFN_NODEREFERENCELINKS` keeps `.lnk` metadata intact!).
    /// Deliberately runs unowned (`hwndOwner = null`) on its dedicated worker thread so it NEVER
    /// attaches input queues to or blocks the Bento UI thread!
    pub fn pick_shortcut_file() -> Option<PathBuf> {
        let _com = ComGuard::init();
        let filter: Vec<u16> =
            "Shortcuts & Apps (*.lnk;*.exe;*.url)\0*.lnk;*.exe;*.url\0All Files (*.*)\0*.*\0\0"
                .encode_utf16()
                .collect();
        let title = wide("Pin shortcut or application");
        let mut file_buf = vec![0u16; 1024];
        let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
        ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = null_mut();
        ofn.lpstrFilter = filter.as_ptr();
        ofn.lpstrFile = file_buf.as_mut_ptr();
        ofn.nMaxFile = file_buf.len() as u32;
        ofn.lpstrTitle = title.as_ptr();
        ofn.Flags = OFN_FILEMUSTEXIST | OFN_HIDEREADONLY | OFN_NODEREFERENCELINKS | OFN_NOCHANGEDIR;

        let ok = unsafe { GetOpenFileNameW(&mut ofn) };
        if ok == 0 {
            return None;
        }
        let len = file_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(file_buf.len());
        (len > 0).then(|| PathBuf::from(OsString::from_wide(&file_buf[..len])))
    }

    /// Synchronizes Windows desktop icon visibility immediately on the live interactive desktop
    /// (checking `SysListView32` visibility first so `WM_COMMAND 0x7402` is idempotent!).
    pub fn sync_desktop_icons(hide: bool) {
        const EXPLORER_ADV: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
        const IDM_TOGGLE_DESKTOP_ICONS: usize = 0x7402;

        // Persist HKCU HideIcons DWORD.
        let key_w = wide(EXPLORER_ADV);
        let val_w = wide("HideIcons");
        let mut hkey = null_mut();
        unsafe {
            if RegCreateKeyExW(
                HKEY_CURRENT_USER,
                key_w.as_ptr(),
                0,
                null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                null(),
                &mut hkey,
                null_mut(),
            ) == ERROR_SUCCESS
            {
                let dword: u32 = u32::from(hide);
                let _ = RegSetValueExW(
                    hkey,
                    val_w.as_ptr(),
                    0,
                    REG_DWORD,
                    dword.to_le_bytes().as_ptr(),
                    4,
                );
                let _ = RegCloseKey(hkey);
            }
        }

        // Check actual live Explorer icon list visibility before toggling (500 ms abort-if-hung).
        let mut toggled = false;
        if let Some((defview, listview)) = find_desktop_views() {
            unsafe {
                let currently_visible = IsWindowVisible(listview) != 0;
                let want_visible = !hide;
                if currently_visible != want_visible {
                    let mut result = 0usize;
                    SendMessageTimeoutW(
                        defview,
                        WM_COMMAND,
                        IDM_TOGGLE_DESKTOP_ICONS,
                        0,
                        SMTO_ABORTIFHUNG,
                        500,
                        &mut result,
                    );
                    toggled = true;
                }
            }
        }
        if toggled {
            unsafe {
                SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, null(), null());
            }
        }
    }

    fn find_desktop_views() -> Option<(HWND, HWND)> {
        let progman_w = wide("Progman");
        let defview_w = wide("SHELLDLL_DefView");
        let listview_w = wide("SysListView32");
        unsafe {
            let progman = FindWindowW(progman_w.as_ptr(), null());
            if !progman.is_null() {
                let defview = FindWindowExW(progman, null_mut(), defview_w.as_ptr(), null());
                if !defview.is_null() {
                    let list = FindWindowExW(defview, null_mut(), listview_w.as_ptr(), null());
                    if !list.is_null() {
                        return Some((defview, list));
                    }
                }
            }
            struct Search {
                defview_w: Vec<u16>,
                listview_w: Vec<u16>,
                found: Option<(HWND, HWND)>,
            }
            unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
                let s = unsafe { &mut *(lparam as *mut Search) };
                let defview =
                    unsafe { FindWindowExW(hwnd, null_mut(), s.defview_w.as_ptr(), null()) };
                if !defview.is_null() {
                    let list = unsafe {
                        FindWindowExW(defview, null_mut(), s.listview_w.as_ptr(), null())
                    };
                    if !list.is_null() {
                        s.found = Some((defview, list));
                        return 0;
                    }
                }
                1
            }
            let mut search = Search {
                defview_w,
                listview_w,
                found: None,
            };
            EnumWindows(Some(enum_proc), (&mut search as *mut Search) as LPARAM);
            search.found
        }
    }
}
