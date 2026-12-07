//! Windows Desktop icon visibility (`HideIcons` registry + live `SHELLDLL_DefView` refresh)
//! and per-user Desktop folder lookup (works from both Session-0 LocalSystem and console mode).

#[cfg(not(windows))]
use std::path::PathBuf;

#[cfg(windows)]
pub use win::{desktop_dirs_for_token, restore_desktop_icons_now, set_hide_desktop_icons_registry};

#[cfg(not(windows))]
pub fn desktop_dirs_for_token(_token: Option<&()>) -> Vec<PathBuf> {
    common::desktop_clean::default_desktop_dirs()
}

#[cfg(not(windows))]
pub fn set_hide_desktop_icons_registry(
    _user_sid: Option<&str>,
    _hide: bool,
) -> std::io::Result<()> {
    Ok(())
}

#[cfg(not(windows))]
pub fn restore_desktop_icons_now(_user_sid: Option<&str>) {}

#[cfg(windows)]
mod win {
    use std::io;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::{AsRawHandle, OwnedHandle};
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};

    use common::pipe::windows::wide;
    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, WIN32_ERROR};
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_USERS, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE,
        RegCloseKey, RegCreateKeyExW, RegSetValueExW,
    };
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_PublicDesktop, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify,
        SHGetKnownFolderPath,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, FindWindowExW, FindWindowW, IsWindowVisible, SMTO_ABORTIFHUNG,
        SendMessageTimeoutW, WM_COMMAND,
    };

    const EXPLORER_ADV: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
    const HIDE_ICONS_VALUE: &str = "HideIcons";
    const IDM_TOGGLE_DESKTOP_ICONS: usize = 0x7402;

    fn win32(code: WIN32_ERROR) -> io::Result<()> {
        if code == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(code as i32))
        }
    }

    struct RegKey(HKEY);
    impl Drop for RegKey {
        fn drop(&mut self) {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }

    fn write_hide_icons(root: HKEY, subkey: &str, hide: bool) -> io::Result<()> {
        let key_w = wide(subkey);
        let val_w = wide(HIDE_ICONS_VALUE);
        let mut hkey = null_mut();
        unsafe {
            win32(RegCreateKeyExW(
                root,
                key_w.as_ptr(),
                0,
                null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                null(),
                &mut hkey,
                null_mut(),
            ))?;
            let hkey = RegKey(hkey);
            let dword: u32 = u32::from(hide);
            let bytes = dword.to_le_bytes();
            win32(RegSetValueExW(
                hkey.0,
                val_w.as_ptr(),
                0,
                REG_DWORD,
                bytes.as_ptr(),
                4,
            ))
        }
    }

    /// Writes `HideIcons` DWORD (`1` = hidden, `0` = visible) to `HKEY_USERS\<sid>\...` when a
    /// target user SID is known (Session-0 service), else `HKEY_CURRENT_USER`.
    pub fn set_hide_desktop_icons_registry(user_sid: Option<&str>, hide: bool) -> io::Result<()> {
        match user_sid {
            Some(sid) => write_hide_icons(HKEY_USERS, &format!(r"{sid}\{EXPLORER_ADV}"), hide),
            None => write_hide_icons(HKEY_CURRENT_USER, EXPLORER_ADV, hide),
        }
    }

    /// Finds `(SHELLDLL_DefView, SysListView32)` on the current interactive desktop.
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

    /// Used by `deskpin-service uninstall` (which runs in an interactive admin terminal) to
    /// guarantee Windows desktop icons are immediately restored cleanly.
    pub fn restore_desktop_icons_now(user_sid: Option<&str>) {
        let _ = set_hide_desktop_icons_registry(None, false);
        if let Some(sid) = user_sid {
            let _ = set_hide_desktop_icons_registry(Some(sid), false);
        }
        if let Some((defview, listview)) = find_desktop_views() {
            unsafe {
                let visible = IsWindowVisible(listview) != 0;
                if !visible {
                    let mut result = 0usize;
                    SendMessageTimeoutW(
                        defview,
                        WM_COMMAND,
                        IDM_TOGGLE_DESKTOP_ICONS,
                        0,
                        SMTO_ABORTIFHUNG,
                        1500,
                        &mut result,
                    );
                }
            }
        }
        unsafe {
            SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, null(), null());
        }
    }

    fn known_folder(
        rfid: *const windows_sys::core::GUID,
        token: Option<&OwnedHandle>,
    ) -> Option<PathBuf> {
        let mut raw = null_mut();
        let htoken = token.map_or(null_mut(), |t| t.as_raw_handle());
        let hr = unsafe { SHGetKnownFolderPath(rfid, 0, htoken, &mut raw) };
        if hr != 0 || raw.is_null() {
            return None;
        }
        let path = unsafe {
            let mut len = 0;
            while *raw.add(len) != 0 {
                len += 1;
            }
            let s = std::ffi::OsString::from_wide(std::slice::from_raw_parts(raw, len));
            CoTaskMemFree(raw.cast());
            PathBuf::from(s)
        };
        path.is_dir().then_some(path)
    }

    /// Returns the interactive user's Desktop + Public Desktop folders (works from Session 0!).
    pub fn desktop_dirs_for_token(token: Option<&OwnedHandle>) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(p) = known_folder(&FOLDERID_Desktop, token) {
            dirs.push(p);
        }
        if let Some(p) = known_folder(&FOLDERID_PublicDesktop, None)
            && !dirs.iter().any(|d| {
                d.to_string_lossy()
                    .eq_ignore_ascii_case(&p.to_string_lossy())
            })
        {
            dirs.push(p);
        }
        if dirs.is_empty() {
            common::desktop_clean::default_desktop_dirs()
        } else {
            dirs
        }
    }
}
