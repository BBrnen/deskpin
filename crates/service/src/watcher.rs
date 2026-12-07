//! Event-driven Windows Desktop watcher (`ReadDirectoryChangesW`):
//! detects newly installed `.lnk` / `.url` shortcuts in `%USERPROFILE%\Desktop` and
//! `C:\Users\Public\Desktop`, debounces ~350 ms so installers finish writing, and exposes clean
//! session-only tracking & exit cleanup (never touching pre-existing shortcuts, docs, or folders).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::desktop_clean::{SessionDesktopTracker, path_key};
use common::engine::Engine;
use common::pipe::TempShortcut;
use common::shortcut_parse::{DropKind, classify_drop_path, parse_url_shortcut, title_from_path};
use common::store::fresh_id;
use tokio::sync::mpsc;

pub const DEBOUNCE_DELAY: Duration = Duration::from_millis(350);

/// Holds the active interactive user's Desktop baseline, captured session shortcuts, and OS watcher threads.
pub struct SessionDesktopWatch {
    dirs: Vec<PathBuf>,
    tracker: SessionDesktopTracker,
    ids: HashMap<String, String>,
    #[cfg(windows)]
    stop_handle: Option<win::WatchGroup>,
}

impl SessionDesktopWatch {
    pub fn start(dirs: Vec<PathBuf>, notify: mpsc::UnboundedSender<()>) -> Self {
        let tracker = SessionDesktopTracker::from_baseline_dirs(&dirs);
        #[cfg(windows)]
        let stop_handle = Some(win::WatchGroup::spawn(&dirs, notify));
        #[cfg(not(windows))]
        let _ = notify;
        Self {
            dirs,
            tracker,
            ids: HashMap::new(),
            #[cfg(windows)]
            stop_handle,
        }
    }

    pub fn dirs(&self) -> &[PathBuf] {
        &self.dirs
    }

    /// Scans watched Desktop dirs after a filesystem notification (or setting toggle) and updates
    /// `engine`'s volatile in-memory temporary shortcuts list. Returns `true` if state changed.
    pub fn sync_into_engine(&mut self, engine: &mut Engine) -> bool {
        if !engine.auto_capture_enabled() {
            return engine.set_temp_shortcuts(Vec::new());
        }
        let _ = self.tracker.sync_dirs(&self.dirs);
        let mut next = Vec::new();
        for path in self.tracker.captured_paths() {
            let Some(sc) = build_temp_shortcut(&mut self.ids, path, engine) else {
                continue;
            };
            next.push(sc);
        }
        engine.set_temp_shortcuts(next)
    }

    pub fn dismiss_path(&mut self, path: &Path) {
        self.tracker.dismiss_path(path);
    }

    pub fn dismiss_all(&mut self) {
        self.tracker.dismiss_all();
    }

    /// Removes ONLY `.lnk` and `.url` files captured during this session when `clean == true`.
    pub fn shutdown_cleanup(&mut self, clean: bool) {
        #[cfg(windows)]
        if let Some(mut g) = self.stop_handle.take() {
            g.stop();
        }
        if clean {
            let report = self.tracker.cleanup_captured_files();
            if report.removed > 0 || report.failed > 0 {
                tracing::info!(
                    "Cleaned {} session-captured temporary desktop shortcuts ({} failed)",
                    report.removed,
                    report.failed
                );
            }
        }
    }
}

fn build_temp_shortcut(
    ids: &mut HashMap<String, String>,
    path: &Path,
    engine: &Engine,
) -> Option<TempShortcut> {
    let kind = classify_drop_path(path)?;
    if !matches!(kind, DropKind::Lnk | DropKind::Url) {
        return None;
    }
    let title = title_from_path(path);
    let target = if kind == DropKind::Url {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| parse_url_shortcut(&s).ok())
            .map(|p| p.url)
            .unwrap_or_default()
    } else {
        String::new()
    };
    if engine.is_already_pinned(&title, &target) {
        return None;
    }
    let key = path_key(path);
    let id = ids.entry(key).or_insert_with(|| fresh_id("tmp")).clone();
    Some(TempShortcut {
        id,
        title,
        source_path: path.to_string_lossy().into_owned(),
        target,
        args: String::new(),
        workdir: String::new(),
    })
}

impl Drop for SessionDesktopWatch {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(mut g) = self.stop_handle.take() {
            g.stop();
        }
    }
}

#[cfg(windows)]
mod win {
    use std::os::windows::io::{AsRawHandle, OwnedHandle};
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};
    use std::sync::Arc;
    use std::thread::JoinHandle;

    use common::pipe::windows::{owned, wide};
    use tokio::sync::mpsc;
    use windows_sys::Win32::Foundation::{ERROR_IO_PENDING, GetLastError, WAIT_OBJECT_0};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
        FILE_NOTIFY_CHANGE_FILE_NAME, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING, ReadDirectoryChangesW,
    };
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects,
    };

    pub struct WatchGroup {
        stop_event: Arc<OwnedHandle>,
        threads: Vec<JoinHandle<()>>,
    }

    impl WatchGroup {
        pub fn spawn(dirs: &[PathBuf], notify: mpsc::UnboundedSender<()>) -> Self {
            let stop_raw = unsafe { CreateEventW(null(), 1, 0, null()) };
            let Ok(stop_event) = (unsafe { owned(stop_raw) }) else {
                return Self {
                    stop_event: Arc::new(
                        unsafe { owned(CreateEventW(null(), 1, 1, null())) }.unwrap(),
                    ),
                    threads: Vec::new(),
                };
            };
            let stop_event = Arc::new(stop_event);
            let mut threads = Vec::new();
            for dir in dirs {
                if !dir.is_dir() {
                    continue;
                }
                let dir_c = dir.clone();
                let stop_c = stop_event.clone();
                let tx_c = notify.clone();
                if let Ok(handle) = std::thread::Builder::new()
                    .name("deskpin-watch".into())
                    .spawn(move || watch_dir_loop(dir_c, stop_c, tx_c))
                {
                    threads.push(handle);
                }
            }
            Self {
                stop_event,
                threads,
            }
        }

        pub fn stop(&mut self) {
            unsafe {
                let _ = SetEvent(self.stop_event.as_raw_handle());
            }
            for th in self.threads.drain(..) {
                let _ = th.join();
            }
        }
    }

    fn watch_dir_loop(
        dir: PathBuf,
        stop_event: Arc<OwnedHandle>,
        notify: mpsc::UnboundedSender<()>,
    ) {
        let dir_w = wide(&dir);
        let dir_handle = unsafe {
            owned(CreateFileW(
                dir_w.as_ptr(),
                FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                null_mut(),
            ))
        };
        let Ok(dir_handle) = dir_handle else {
            tracing::warn!(
                "desktop watcher could not open {}: {}",
                dir.display(),
                std::io::Error::last_os_error()
            );
            return;
        };
        let Ok(io_event) = (unsafe { owned(CreateEventW(null(), 1, 0, null())) }) else {
            return;
        };

        let mut buf = vec![0u32; 2048];
        let handles = [stop_event.as_raw_handle(), io_event.as_raw_handle()];

        loop {
            unsafe {
                let _ = ResetEvent(io_event.as_raw_handle());
            }
            let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = io_event.as_raw_handle();
            let mut returned = 0u32;
            let ok = unsafe {
                ReadDirectoryChangesW(
                    dir_handle.as_raw_handle(),
                    buf.as_mut_ptr().cast(),
                    (buf.len() * size_of::<u32>()) as u32,
                    0, // non-recursive: top-level Desktop only
                    FILE_NOTIFY_CHANGE_FILE_NAME,
                    &mut returned,
                    &mut ov,
                    None,
                )
            };
            if ok == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
                tracing::warn!(
                    "ReadDirectoryChangesW ended on {}: {}",
                    dir.display(),
                    std::io::Error::last_os_error()
                );
                return;
            }

            let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
            if wait == WAIT_OBJECT_0 {
                // Stop requested: cancel pending overlapped I/O before dropping `buf` and `ov`!
                unsafe {
                    let _ = CancelIoEx(dir_handle.as_raw_handle(), &ov);
                    let mut ignored = 0u32;
                    let _ = GetOverlappedResult(dir_handle.as_raw_handle(), &ov, &mut ignored, 1);
                }
                return;
            }
            if wait != WAIT_OBJECT_0 + 1 {
                unsafe {
                    let _ = CancelIoEx(dir_handle.as_raw_handle(), &ov);
                    let mut ignored = 0u32;
                    let _ = GetOverlappedResult(dir_handle.as_raw_handle(), &ov, &mut ignored, 1);
                }
                return;
            }

            let mut bytes = 0u32;
            if unsafe { GetOverlappedResult(dir_handle.as_raw_handle(), &ov, &mut bytes, 0) } != 0 {
                let _ = notify.send(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use common::store::DeskpinStore;

    #[test]
    fn watcher_detects_new_desktop_shortcut_via_os_event_and_cleans_only_session_files() {
        let tmp_data = tempfile::tempdir().unwrap();
        let tmp_desk = tempfile::tempdir().unwrap();
        let desk = tmp_desk.path().to_path_buf();

        std::fs::write(desk.join("PreExisting.lnk"), b"keep").unwrap();
        std::fs::write(desk.join("Doc.txt"), b"keep").unwrap();

        let mut engine = Engine::new(DeskpinStore::new(tmp_data.path())).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut watch = SessionDesktopWatch::start(vec![desk.clone()], tx);

        // Give the watcher thread a moment to enter ReadDirectoryChangesW.
        std::thread::sleep(Duration::from_millis(80));
        std::fs::write(
            desk.join("FreshGame.url"),
            b"[InternetShortcut]\nURL=steam://rungameid/730\n",
        )
        .unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let mut notified = false;
        while std::time::Instant::now() < deadline {
            if rx.try_recv().is_ok() {
                notified = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(notified, "ReadDirectoryChangesW did not fire on new .url");

        assert!(watch.sync_into_engine(&mut engine));
        let temps = engine.snapshot().temp_shortcuts;
        assert_eq!(temps.len(), 1);
        assert_eq!(temps[0].title, "FreshGame");
        assert_eq!(temps[0].target, "steam://rungameid/730");

        // Shutdown cleanup removes ONLY FreshGame.url, never PreExisting.lnk or Doc.txt.
        watch.shutdown_cleanup(true);
        assert!(!desk.join("FreshGame.url").exists());
        assert!(desk.join("PreExisting.lnk").exists());
        assert!(desk.join("Doc.txt").exists());
    }
}
