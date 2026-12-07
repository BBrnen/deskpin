//! Atomic TOML configuration persistence and shortcut/icon vault storage.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};

use crate::config::{DeskpinConfig, ShortcutEntry, is_safe_filename, is_safe_id};
use crate::icon_norm::has_png_signature;

pub const CONFIG_FILE: &str = "deskpin.toml";
pub const SHORTCUTS_DIR: &str = "shortcuts";
pub const ICONS_DIR: &str = "icons";
pub const MAX_VAULT_BYTES: usize = 128 * 1024;
pub const MAX_ICON_PNG_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone)]
pub struct DeskpinStore {
    root: PathBuf,
}

impl DeskpinStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn config_path(&self) -> PathBuf {
        self.root.join(CONFIG_FILE)
    }

    pub fn shortcuts_dir(&self) -> PathBuf {
        self.root.join(SHORTCUTS_DIR)
    }

    pub fn icons_dir(&self) -> PathBuf {
        self.root.join(ICONS_DIR)
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        std::fs::create_dir_all(&self.root)
            .with_context(|| format!("creating data directory {}", self.root.display()))?;
        std::fs::create_dir_all(self.shortcuts_dir()).context("creating shortcuts directory")?;
        std::fs::create_dir_all(self.icons_dir()).context("creating icons directory")?;
        Ok(())
    }

    /// Loads `deskpin.toml` if present, or creates and atomically saves the default config.
    pub fn load_or_init(&self) -> Result<DeskpinConfig> {
        self.ensure_dirs()?;
        let path = self.config_path();
        if !path.is_file() {
            let mut cfg = DeskpinConfig::default();
            cfg.sanitize_and_validate()?;
            self.save(&cfg)?;
            return Ok(cfg);
        }
        let raw = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let text = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
        let mut cfg: DeskpinConfig =
            toml::from_str(text).with_context(|| format!("parsing {}", path.display()))?;
        cfg.sanitize_and_validate()?;
        Ok(cfg)
    }

    /// Atomically writes `deskpin.toml` via temp file + fsync + atomic replace.
    pub fn save(&self, cfg: &DeskpinConfig) -> Result<()> {
        self.ensure_dirs()?;
        let mut checked = cfg.clone();
        checked.sanitize_and_validate()?;
        let body = toml::to_string_pretty(&checked).context("serializing deskpin.toml")?;
        atomic_write(&self.config_path(), body.as_bytes())
    }

    /// Copies a `.lnk` or `.url` source file into `shortcuts/<id>.<ext>` so launching survives
    /// desktop cleanup or deletion of the original shortcut file.
    pub fn write_vault_file(&self, id: &str, ext: &str, bytes: &[u8]) -> Result<String> {
        if !is_safe_id(id) {
            bail!("invalid shortcut id {id:?}");
        }
        let ext_lower = ext.trim_start_matches('.').to_ascii_lowercase();
        if !matches!(ext_lower.as_str(), "lnk" | "url") {
            bail!("unsupported vault extension {ext:?}");
        }
        if bytes.is_empty() || bytes.len() > MAX_VAULT_BYTES {
            bail!("vault file size {} out of bounds", bytes.len());
        }
        self.ensure_dirs()?;
        let filename = format!("{id}.{ext_lower}");
        if !is_safe_filename(&filename) {
            bail!("unsafe vault filename {filename:?}");
        }
        atomic_write(&self.shortcuts_dir().join(&filename), bytes)?;
        Ok(filename)
    }

    /// Persists a normalized 128x128 PNG icon into `icons/<id>.png`.
    pub fn write_icon_png(&self, id: &str, png: &[u8]) -> Result<String> {
        if !is_safe_id(id) {
            bail!("invalid shortcut id {id:?}");
        }
        if png.len() > MAX_ICON_PNG_BYTES || !has_png_signature(png) {
            bail!("invalid PNG icon payload");
        }
        self.ensure_dirs()?;
        let filename = format!("{id}.png");
        if !is_safe_filename(&filename) {
            bail!("unsafe icon filename {filename:?}");
        }
        atomic_write(&self.icons_dir().join(&filename), png)?;
        Ok(filename)
    }

    pub fn icon_path(&self, icon_file: &str) -> Option<PathBuf> {
        is_safe_filename(icon_file).then(|| self.icons_dir().join(icon_file))
    }

    pub fn vault_path(&self, vault_file: &str) -> Option<PathBuf> {
        is_safe_filename(vault_file).then(|| self.shortcuts_dir().join(vault_file))
    }

    /// Deletes vault shortcut & icon files owned by a removed shortcut entry.
    pub fn delete_shortcut_assets(&self, entry: &ShortcutEntry) {
        if let Some(v) = &entry.vault_file
            && let Some(p) = self.vault_path(v)
        {
            let _ = std::fs::remove_file(p);
        }
        if let Some(i) = &entry.icon_file
            && let Some(p) = self.icon_path(i)
        {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Generates a unique lowercase alphanumeric ID (`<prefix>-<12hex>`).
pub fn fresh_id(prefix: &str) -> String {
    use std::hash::{BuildHasher, Hasher};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(seq);
    let rnd = h.finish() & 0xffff_ffff_ffff;
    format!("{prefix}-{rnd:012x}")
}

pub fn atomic_write(dest: &Path, bytes: &[u8]) -> Result<()> {
    let tmp_name = format!(
        ".{}.{}.tmp",
        dest.file_name().and_then(|s| s.to_str()).unwrap_or("file"),
        fresh_id("w")
    );
    let tmp = dest.with_file_name(tmp_name);
    {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .with_context(|| format!("creating temp file {}", tmp.display()))?;
        f.write_all(bytes)
            .with_context(|| format!("writing temp file {}", tmp.display()))?;
        f.sync_all()
            .with_context(|| format!("flushing temp file {}", tmp.display()))?;
    }
    replace_file(&tmp, dest).with_context(|| format!("replacing {}", dest.display()))?;
    Ok(())
}

#[cfg(windows)]
fn replace_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    use crate::pipe::windows::{check, wide};
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    let s = wide(src);
    let d = wide(dst);
    // SAFETY: NUL-terminated UTF-16 paths stay alive across MoveFileExW.
    let res = unsafe {
        check(MoveFileExW(
            s.as_ptr(),
            d.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        ))
    };
    if res.is_err() {
        let _ = std::fs::remove_file(src);
    }
    res
}

#[cfg(not(windows))]
fn replace_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    let res = std::fs::rename(src, dst);
    if res.is_err() {
        let _ = std::fs::remove_file(src);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icon_norm::normalize_rgba_to_png;

    #[test]
    fn store_initializes_saves_atomically_and_manages_vault_assets() {
        let tmp = tempfile::tempdir().unwrap();
        let store = DeskpinStore::new(tmp.path());
        let mut cfg = store.load_or_init().unwrap();
        assert_eq!(cfg.bentos.len(), 1);
        assert!(store.config_path().is_file());

        let id = fresh_id("sc");
        let vault = store.write_vault_file(&id, "lnk", b"LNKDATA").unwrap();
        let png = normalize_rgba_to_png(4, 4, &[255; 4 * 4 * 4]).unwrap();
        let icon = store.write_icon_png(&id, &png).unwrap();

        let entry = ShortcutEntry {
            id: id.clone(),
            title: "CS2".into(),
            target: "steam://rungameid/730".into(),
            args: String::new(),
            workdir: String::new(),
            vault_file: Some(vault.clone()),
            icon_file: Some(icon.clone()),
        };
        cfg.bentos[0].shortcuts.push(entry.clone());
        store.save(&cfg).unwrap();

        let reloaded = store.load_or_init().unwrap();
        assert_eq!(reloaded, cfg);
        assert!(store.vault_path(&vault).unwrap().is_file());
        assert!(store.icon_path(&icon).unwrap().is_file());

        store.delete_shortcut_assets(&entry);
        assert!(!store.vault_path(&vault).unwrap().exists());
        assert!(!store.icon_path(&icon).unwrap().exists());
    }

    #[test]
    fn store_rejects_bad_vault_extensions_and_fake_pngs() {
        let tmp = tempfile::tempdir().unwrap();
        let store = DeskpinStore::new(tmp.path());
        assert!(store.write_vault_file("sc-1", "exe", b"MZ").is_err());
        assert!(store.write_vault_file("../bad", "lnk", b"LNK").is_err());
        assert!(store.write_icon_png("sc-1", b"not-a-png").is_err());
    }

    #[test]
    fn store_loads_utf8_bom_prefixed_toml() {
        let tmp = tempfile::tempdir().unwrap();
        let store = DeskpinStore::new(tmp.path());
        store.ensure_dirs().unwrap();
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(b"version = 1\n[universal]\nhide_desktop_icons = false\n");
        std::fs::write(store.config_path(), bytes).unwrap();
        let cfg = store.load_or_init().unwrap();
        assert!(!cfg.universal.hide_desktop_icons);
        assert_eq!(cfg.bentos.len(), 1);
    }
}
