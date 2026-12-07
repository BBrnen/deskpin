//! Admin-only Desktop shortcut clutter scanner and cleaner.
//! Strictly targets `.lnk` and `.url` files only — never deletes folders, documents, or executables.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CleanReport {
    pub removed: usize,
    pub failed: usize,
}

/// Normalizes a filesystem path into a case-folded key for Windows baseline/dedup matching.
pub fn path_key(path: &Path) -> String {
    path.to_string_lossy().to_ascii_lowercase()
}

/// Session-only tracker for newly added desktop shortcuts:
/// - Snapshots existing `.lnk`/`.url` files at startup as baseline (never popped up, never deleted).
/// - Diffs newly added `.lnk`/`.url` files created during this session.
/// - On shutdown/exit, removes ONLY session-captured `.lnk`/`.url` files (when enabled) so
///   baseline shortcuts, documents, folders, and executables are NEVER touched.
#[derive(Debug, Default)]
pub struct SessionDesktopTracker {
    baseline: HashSet<String>,
    captured_order: Vec<PathBuf>,
    captured_set: HashSet<String>,
    dismissed: HashSet<String>,
    /// All `.lnk`/`.url` files newly captured during this session (retained even after UI dismiss
    /// or permanent pinning so shutdown cleanup still sweeps them cleanly without touching baseline).
    cleanup_targets: Vec<PathBuf>,
    cleanup_set: HashSet<String>,
}

impl SessionDesktopTracker {
    pub fn from_baseline_dirs(dirs: &[PathBuf]) -> Self {
        let baseline = scan_desktop_shortcuts(dirs)
            .into_iter()
            .map(|p| path_key(&p))
            .collect();
        Self {
            baseline,
            captured_order: Vec::new(),
            captured_set: HashSet::new(),
            dismissed: HashSet::new(),
            cleanup_targets: Vec::new(),
            cleanup_set: HashSet::new(),
        }
    }

    /// Considers a candidate newly created desktop file. Returns `true` if it is a brand-new
    /// regular `.lnk`/`.url` file not in the startup baseline, not dismissed, and not already captured.
    pub fn record_candidate(&mut self, path: &Path) -> bool {
        if !is_cleanable_desktop_shortcut(path) {
            return false;
        }
        let key = path_key(path);
        if self.baseline.contains(&key)
            || self.dismissed.contains(&key)
            || self.captured_set.contains(&key)
        {
            return false;
        }
        if self.cleanup_set.insert(key.clone()) {
            self.cleanup_targets.push(path.to_path_buf());
        }
        self.captured_set.insert(key);
        self.captured_order.push(path.to_path_buf());
        true
    }

    /// Scans `dirs` and records any newly appeared `.lnk`/`.url` files since the startup baseline.
    /// Also prunes any previously captured files that no longer exist on disk.
    /// Returns `true` if the live captured list changed.
    pub fn sync_dirs(&mut self, dirs: &[PathBuf]) -> bool {
        let mut changed = false;
        let before = self.captured_order.len();
        self.captured_order.retain(|p| {
            let alive = is_cleanable_desktop_shortcut(p);
            if !alive {
                self.captured_set.remove(&path_key(p));
            }
            alive
        });
        if self.captured_order.len() != before {
            changed = true;
        }
        for path in scan_desktop_shortcuts(dirs) {
            if self.record_candidate(&path) {
                changed = true;
            }
        }
        changed
    }

    /// Marks a captured path dismissed for the remainder of this session so it does not re-popup.
    pub fn dismiss_path(&mut self, path: &Path) -> bool {
        let key = path_key(path);
        self.dismissed.insert(key.clone());
        self.captured_set.remove(&key);
        let before = self.captured_order.len();
        self.captured_order.retain(|p| path_key(p) != key);
        self.captured_order.len() != before
    }

    pub fn dismiss_all(&mut self) -> bool {
        if self.captured_order.is_empty() {
            return false;
        }
        for p in self.captured_order.drain(..) {
            let key = path_key(&p);
            self.captured_set.remove(&key);
            self.dismissed.insert(key);
        }
        true
    }

    pub fn captured_paths(&self) -> &[PathBuf] {
        &self.captured_order
    }

    /// Removes ONLY `.lnk`/`.url` files captured during this session (never baseline files, docs, or folders).
    pub fn cleanup_captured_files(&self) -> CleanReport {
        let mut report = CleanReport::default();
        for path in &self.cleanup_targets {
            if !is_cleanable_desktop_shortcut(path) {
                continue;
            }
            match std::fs::remove_file(path) {
                Ok(()) => report.removed += 1,
                Err(_) => report.failed += 1,
            }
        }
        report
    }
}

/// Returns `true` ONLY for regular `.lnk` or `.url` files (never directories, documents, or exes).
pub fn is_cleanable_desktop_shortcut(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_file() {
        return false;
    }
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk") || ext.eq_ignore_ascii_case("url"))
}

/// Scans the given Desktop directories for `.lnk` and `.url` shortcut files.
pub fn scan_desktop_shortcuts(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if is_cleanable_desktop_shortcut(&path) {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// Deletes ONLY `.lnk` and `.url` shortcut files in the given Desktop directories.
pub fn clean_desktop_shortcuts(dirs: &[PathBuf]) -> CleanReport {
    let mut report = CleanReport::default();
    for path in scan_desktop_shortcuts(dirs) {
        match std::fs::remove_file(&path) {
            Ok(()) => report.removed += 1,
            Err(_) => report.failed += 1,
        }
    }
    report
}

/// User Desktop + Public Desktop paths on Windows (deduplicated).
pub fn default_desktop_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let p = PathBuf::from(profile).join("Desktop");
        if p.is_dir() {
            dirs.push(p);
        }
    }
    if let Some(public) = std::env::var_os("PUBLIC") {
        let p = PathBuf::from(public).join("Desktop");
        if p.is_dir() && !dirs.iter().any(|d| d.eq_ignore_ascii_case_path(&p)) {
            dirs.push(p);
        }
    }
    dirs
}

trait PathEqIgnoreCase {
    fn eq_ignore_ascii_case_path(&self, other: &Path) -> bool;
}

impl PathEqIgnoreCase for PathBuf {
    fn eq_ignore_ascii_case_path(&self, other: &Path) -> bool {
        self.to_string_lossy()
            .eq_ignore_ascii_case(&other.to_string_lossy())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_cleaner_only_matches_lnk_and_url_and_never_touches_docs_or_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        std::fs::write(d.join("Valorant.lnk"), b"lnk").unwrap();
        std::fs::write(
            d.join("SteamGame.URL"),
            b"[InternetShortcut]\nURL=steam://1",
        )
        .unwrap();
        std::fs::write(d.join("Report.docx"), b"important").unwrap();
        std::fs::write(d.join("Notes.txt"), b"keep me").unwrap();
        std::fs::write(d.join("Installer.exe"), b"MZ").unwrap();
        std::fs::create_dir(d.join("MyFolder.lnk")).unwrap();

        let scanned = scan_desktop_shortcuts(&[d.to_path_buf()]);
        assert_eq!(scanned.len(), 2);
        assert!(scanned.iter().any(|p| p.ends_with("Valorant.lnk")));
        assert!(scanned.iter().any(|p| p.ends_with("SteamGame.URL")));

        let report = clean_desktop_shortcuts(&[d.to_path_buf()]);
        assert_eq!(
            report,
            CleanReport {
                removed: 2,
                failed: 0
            }
        );
        assert!(!d.join("Valorant.lnk").exists());
        assert!(!d.join("SteamGame.URL").exists());
        assert!(d.join("Report.docx").exists());
        assert!(d.join("Notes.txt").exists());
        assert!(d.join("Installer.exe").exists());
        assert!(d.join("MyFolder.lnk").is_dir());
    }

    #[test]
    fn session_tracker_diffs_new_lnk_url_only_and_never_deletes_baseline_or_docs() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        std::fs::write(d.join("ExistingGame.lnk"), b"baseline").unwrap();
        std::fs::write(d.join("Notes.txt"), b"doc").unwrap();

        let mut tracker = SessionDesktopTracker::from_baseline_dirs(&[d.to_path_buf()]);
        assert!(tracker.captured_paths().is_empty());

        // Customer installs a new game + drops a doc + creates a folder.
        std::fs::write(d.join("NewGame.lnk"), b"new-lnk").unwrap();
        std::fs::write(
            d.join("NewSteam.url"),
            b"[InternetShortcut]\nURL=steam://rungameid/570\n",
        )
        .unwrap();
        std::fs::write(d.join("Homework.pdf"), b"keep").unwrap();
        std::fs::create_dir(d.join("Folder.lnk")).unwrap();

        assert!(tracker.sync_dirs(&[d.to_path_buf()]));
        assert_eq!(tracker.captured_paths().len(), 2);
        assert!(
            tracker
                .captured_paths()
                .iter()
                .any(|p| p.ends_with("NewGame.lnk"))
        );
        assert!(
            tracker
                .captured_paths()
                .iter()
                .any(|p| p.ends_with("NewSteam.url"))
        );
        // Second sync without changes returns false.
        assert!(!tracker.sync_dirs(&[d.to_path_buf()]));

        // Dismissing from the UI hides it from the popup, yet shutdown cleanup STILL sweeps it.
        assert!(tracker.dismiss_path(&d.join("NewSteam.url")));
        assert_eq!(tracker.captured_paths().len(), 1);
        assert!(!tracker.sync_dirs(&[d.to_path_buf()]));

        // Cleanup removes ONLY newly captured .lnk/.url files, never ExistingGame.lnk or Homework.pdf.
        let rep = tracker.cleanup_captured_files();
        assert_eq!(
            rep,
            CleanReport {
                removed: 2,
                failed: 0
            }
        );
        assert!(d.join("ExistingGame.lnk").exists());
        assert!(d.join("Notes.txt").exists());
        assert!(d.join("Homework.pdf").exists());
        assert!(d.join("Folder.lnk").is_dir());
        assert!(!d.join("NewGame.lnk").exists());
        assert!(!d.join("NewSteam.url").exists());
    }
}
