//! Core Deskpin state machine shared by the service daemon (and unit tests).
//! Enforces Argon2id Admin PIN verification, 5-try/60s rate limiting, 5-minute auto-relock,
//! and admin authorization for every config/shortcut mutation.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::auth::{PinTries, hash_pin, pin_ok, unix_now, verify_pin};
use crate::b64;
use crate::config::{
    BentoConfig, DeskpinConfig, DeskpinConfigPublic, MAX_BENTOS, MAX_SHORTCUTS_PER_BENTO,
    MAX_TITLE_CHARS, ShortcutEntry, check_len,
};
use crate::desktop_clean;
use crate::pipe::{MAX_TEMP_SHORTCUTS, TempShortcut, UiMsg};
use crate::store::{DeskpinStore, fresh_id};

/// Latest state snapshot broadcast from the service to the UI over the Named Pipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub config: DeskpinConfigPublic,
    pub data_dir: String,
    pub has_pin: bool,
    pub admin_unlocked: bool,
    pub effective_hide_desktop_icons: bool,
    pub temp_shortcuts: Vec<TempShortcut>,
    pub notice: Option<(u64, bool, String)>,
    pub pin_error: Option<(u64, String)>,
    pub clutter_count: Option<(u64, usize)>,
}

pub struct Engine {
    store: DeskpinStore,
    config: DeskpinConfig,
    admin_unlocked: bool,
    admin_deadline: Option<Instant>,
    pin_tries: PinTries,
    /// Ephemeral session-only shortcuts (never persisted to `deskpin.toml`).
    temp_shortcuts: Vec<TempShortcut>,
    notice_seq: u64,
    pin_error_seq: u64,
    clutter_seq: u64,
    last_notice: Option<(u64, bool, String)>,
    last_pin_error: Option<(u64, String)>,
    last_clutter: Option<(u64, usize)>,
}

impl Engine {
    pub fn new(store: DeskpinStore) -> anyhow::Result<Self> {
        let config = store.load_or_init()?;
        Ok(Self {
            store,
            config,
            admin_unlocked: false,
            admin_deadline: None,
            pin_tries: PinTries::default(),
            temp_shortcuts: Vec::new(),
            notice_seq: 0,
            pin_error_seq: 0,
            clutter_seq: 0,
            last_notice: None,
            last_pin_error: None,
            last_clutter: None,
        })
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            config: self.config.to_public(),
            data_dir: self.store.root().to_string_lossy().into_owned(),
            has_pin: self.config.admin_pin_hash.is_some(),
            admin_unlocked: self.admin_unlocked,
            effective_hide_desktop_icons: self.config.universal.hide_desktop_icons,
            temp_shortcuts: self.temp_shortcuts.clone(),
            notice: self.last_notice.clone(),
            pin_error: self.last_pin_error.clone(),
            clutter_count: self.last_clutter,
        }
    }

    pub fn auto_capture_enabled(&self) -> bool {
        self.config.universal.auto_capture_desktop
    }

    pub fn clean_temp_on_exit(&self) -> bool {
        self.config.universal.clean_temp_shortcuts_on_exit
    }

    /// Checks whether a candidate title or target is already pinned in any permanent Bento.
    pub fn is_already_pinned(&self, title: &str, target: &str) -> bool {
        self.config.bentos.iter().any(|b| {
            b.shortcuts.iter().any(|sc| {
                (!target.is_empty() && sc.target.eq_ignore_ascii_case(target))
                    || sc.title.eq_ignore_ascii_case(title)
            })
        })
    }

    /// Replaces the in-memory-only temporary shortcuts list (never written to `deskpin.toml`).
    pub fn set_temp_shortcuts(&mut self, mut shortcuts: Vec<TempShortcut>) -> bool {
        shortcuts.truncate(MAX_TEMP_SHORTCUTS);
        if self.temp_shortcuts == shortcuts {
            return false;
        }
        self.temp_shortcuts = shortcuts;
        true
    }

    /// Removes one temporary shortcut by ID and returns its source path (so the desktop tracker can mark it dismissed).
    pub fn take_temp_shortcut_path(&mut self, temp_id: &str) -> Option<PathBuf> {
        let pos = self.temp_shortcuts.iter().position(|s| s.id == temp_id)?;
        let removed = self.temp_shortcuts.remove(pos);
        Some(PathBuf::from(removed.source_path))
    }

    pub fn clear_temp_shortcuts(&mut self) -> Vec<PathBuf> {
        self.temp_shortcuts
            .drain(..)
            .map(|s| PathBuf::from(s.source_path))
            .collect()
    }

    pub fn admin_deadline(&self) -> Option<Instant> {
        self.admin_unlocked.then_some(self.admin_deadline).flatten()
    }

    /// Relocks Admin Mode if the configured inactivity deadline has elapsed. Returns true if state changed.
    pub fn check_idle_relock(&mut self, now: Instant) -> bool {
        if self.admin_unlocked && self.admin_deadline.is_some_and(|deadline| now >= deadline) {
            self.admin_unlocked = false;
            self.admin_deadline = None;
            let mins = self.config.universal.admin_relock_mins;
            let msg = if mins == 1 {
                "Admin Mode locked after 1 minute of inactivity.".to_owned()
            } else {
                format!("Admin Mode locked after {mins} minutes of inactivity.")
            };
            self.push_notice(false, msg);
            return true;
        }
        false
    }

    /// Handles one validated `UiMsg` from the authenticated UI process.
    /// `desktop_dirs` supplies the signed-in user's Desktop + Public Desktop for clutter scanning.
    pub fn handle(&mut self, msg: UiMsg, desktop_dirs: &[PathBuf], now_instant: Instant) {
        self.handle_at(msg, desktop_dirs, now_instant, unix_now());
    }

    pub fn handle_at(
        &mut self,
        msg: UiMsg,
        desktop_dirs: &[PathBuf],
        now_instant: Instant,
        now_unix: i64,
    ) {
        match msg {
            UiMsg::Hello { .. } => {}
            UiMsg::SetInitialPin { pin, .. } => {
                if self.config.admin_pin_hash.is_some() {
                    self.push_pin_error("Admin PIN is already configured.");
                    return;
                }
                if !pin_ok(&pin) {
                    self.push_pin_error("PIN must be 4 to 12 digits.");
                    return;
                }
                match hash_pin(&pin) {
                    Ok(hash) => {
                        self.config.admin_pin_hash = Some(hash);
                        if let Err(e) = self.store.save(&self.config) {
                            self.config.admin_pin_hash = None;
                            self.push_pin_error(format!("Could not save PIN: {e}"));
                            return;
                        }
                        self.pin_tries.reset();
                        self.admin_unlocked = true;
                        self.bump_admin_deadline(now_instant);
                        self.push_notice(false, "Admin PIN set. Admin Mode unlocked.");
                    }
                    Err(e) => self.push_pin_error(format!("Could not hash PIN: {e}")),
                }
            }
            UiMsg::UnlockAdmin { pin, .. } => {
                if let Some(wait) = self.pin_tries.wait_left(now_unix) {
                    self.push_pin_error(format!("Too many wrong PINs. Try again in {wait} s."));
                    return;
                }
                let Some(hash) = self.config.admin_pin_hash.as_deref() else {
                    self.push_pin_error("No Admin PIN configured yet.");
                    return;
                };
                if !verify_pin(hash, &pin) {
                    if self.pin_tries.record_wrong(now_unix) {
                        self.push_pin_error("Too many wrong PINs. Try again in 60 s.");
                    } else {
                        let rem = self.pin_tries.remaining_before_lockout();
                        self.push_pin_error(format!("Wrong PIN. {rem} tries left."));
                    }
                    return;
                }
                self.pin_tries.reset();
                self.admin_unlocked = true;
                self.bump_admin_deadline(now_instant);
            }
            UiMsg::LockAdmin { .. } => {
                self.admin_unlocked = false;
                self.admin_deadline = None;
            }
            UiMsg::AdminActivity { .. } => {
                if self.admin_unlocked {
                    self.bump_admin_deadline(now_instant);
                }
            }
            UiMsg::UpdateUniversal { mut universal, .. } => {
                if !self.require_admin(now_instant) {
                    return;
                }
                universal.sanitize();
                let prev = self.config.universal;
                self.config.universal = universal;
                if let Err(e) = self.store.save(&self.config) {
                    self.config.universal = prev;
                    self.push_notice(true, format!("Could not save universal settings: {e}"));
                } else {
                    self.bump_admin_deadline(now_instant);
                    if !self.config.universal.auto_capture_desktop {
                        self.temp_shortcuts.clear();
                    }
                }
            }
            UiMsg::ResetAllToUniversal { .. } => {
                if !self.require_admin(now_instant) {
                    return;
                }
                let prev = self.config.bentos.clone();
                let style = self.config.universal.style();
                for b in &mut self.config.bentos {
                    b.use_universal = true;
                    b.overrides = style;
                }
                if let Err(e) = self.store.save(&self.config) {
                    self.config.bentos = prev;
                    self.push_notice(true, format!("Could not reset Bentos: {e}"));
                } else {
                    self.push_notice(false, "All Bentos now follow Universal settings.");
                }
            }
            UiMsg::CreateBento {
                title,
                x,
                y,
                width,
                height,
                ..
            } => {
                if !self.require_admin(now_instant) {
                    return;
                }
                if self.config.bentos.len() >= MAX_BENTOS {
                    self.push_notice(true, format!("Maximum of {MAX_BENTOS} Bentos reached."));
                    return;
                }
                let title = title.trim().to_owned();
                if let Err(e) = check_len("bento title", &title, 1, MAX_TITLE_CHARS) {
                    self.push_notice(true, format!("Invalid Bento title: {e}"));
                    return;
                }
                let mut bento = BentoConfig {
                    id: fresh_id("bento"),
                    title,
                    x,
                    y,
                    width,
                    height,
                    use_universal: true,
                    overrides: self.config.universal.style(),
                    shortcuts: Vec::new(),
                };
                bento.clamp_geometry();
                self.config.bentos.push(bento);
                if let Err(e) = self.store.save(&self.config) {
                    self.config.bentos.pop();
                    self.push_notice(true, format!("Could not create Bento: {e}"));
                }
            }
            UiMsg::UpdateBento {
                bento_id,
                title,
                use_universal,
                mut overrides,
                ..
            } => {
                if !self.require_admin(now_instant) {
                    return;
                }
                let Some(idx) = self.config.bentos.iter().position(|b| b.id == bento_id) else {
                    self.push_notice(true, "Bento not found.");
                    return;
                };
                let trimmed_title = title.trim().to_owned();
                if let Err(e) = check_len("bento title", &trimmed_title, 1, MAX_TITLE_CHARS) {
                    self.push_notice(true, format!("Invalid Bento title: {e}"));
                    return;
                }
                overrides.sanitize();
                let prev = self.config.bentos[idx].clone();
                self.config.bentos[idx].title = trimmed_title;
                self.config.bentos[idx].use_universal = use_universal;
                self.config.bentos[idx].overrides = overrides;
                if let Err(e) = self.store.save(&self.config) {
                    self.config.bentos[idx] = prev;
                    self.push_notice(true, format!("Could not save Bento settings: {e}"));
                }
            }
            UiMsg::SaveBentoGeometry {
                bento_id,
                x,
                y,
                width,
                height,
                ..
            } => {
                if !self.require_admin(now_instant) {
                    return;
                }
                let Some(idx) = self.config.bentos.iter().position(|b| b.id == bento_id) else {
                    return;
                };
                let prev = self.config.bentos[idx].clone();
                let b = &mut self.config.bentos[idx];
                b.x = x;
                b.y = y;
                b.width = width;
                b.height = height;
                b.clamp_geometry();
                if let Err(e) = self.store.save(&self.config) {
                    self.config.bentos[idx] = prev;
                    self.push_notice(true, format!("Could not save Bento position: {e}"));
                }
            }
            UiMsg::SaveBentoLayout { layouts, .. } => {
                if !self.require_admin(now_instant) {
                    return;
                }
                let prev = self.config.bentos.clone();
                let mut changed = false;
                for g in layouts {
                    if let Some(b) = self.config.bentos.iter_mut().find(|b| b.id == g.bento_id) {
                        b.x = g.x;
                        b.y = g.y;
                        b.width = g.width;
                        b.height = g.height;
                        b.clamp_geometry();
                        changed = true;
                    }
                }
                if changed && let Err(e) = self.store.save(&self.config) {
                    self.config.bentos = prev;
                    self.push_notice(true, format!("Could not save Bento layout: {e}"));
                }
            }
            UiMsg::DeleteBento { bento_id, .. } => {
                if !self.require_admin(now_instant) {
                    return;
                }
                if self.config.bentos.len() <= 1 {
                    self.push_notice(true, "Cannot delete the last remaining Bento.");
                    return;
                }
                let Some(idx) = self.config.bentos.iter().position(|b| b.id == bento_id) else {
                    return;
                };
                let removed = self.config.bentos.remove(idx);
                if let Err(e) = self.store.save(&self.config) {
                    self.config.bentos.insert(idx, removed);
                    self.push_notice(true, format!("Could not delete Bento: {e}"));
                    return;
                }
                for s in &removed.shortcuts {
                    self.store.delete_shortcut_assets(s);
                }
                self.push_notice(false, format!("Deleted Bento \"{}\".", removed.title));
            }
            UiMsg::DismissTempShortcut { temp_id, .. } => {
                if !self.require_admin(now_instant) {
                    return;
                }
                self.temp_shortcuts.retain(|s| s.id != temp_id);
            }
            UiMsg::DismissAllTempShortcuts { .. } => {
                if !self.require_admin(now_instant) {
                    return;
                }
                self.temp_shortcuts.clear();
            }
            UiMsg::ImportShortcut {
                bento_id,
                title,
                target,
                args,
                workdir,
                vault_ext,
                vault_b64,
                icon_png_b64,
                ..
            } => {
                if !self.require_admin(now_instant) {
                    return;
                }
                let Some(idx) = self.config.bentos.iter().position(|b| b.id == bento_id) else {
                    self.push_notice(true, "Target Bento not found.");
                    return;
                };
                if self.config.bentos[idx].shortcuts.len() >= MAX_SHORTCUTS_PER_BENTO {
                    self.push_notice(true, "This Bento is full.");
                    return;
                }
                let id = fresh_id("sc");
                let vault_file = match (vault_ext, vault_b64) {
                    (Some(ext), Some(encoded)) => match b64::decode(&encoded) {
                        Some(bytes) => match self.store.write_vault_file(&id, &ext, &bytes) {
                            Ok(f) => Some(f),
                            Err(e) => {
                                self.push_notice(true, format!("Vault copy skipped: {e}"));
                                None
                            }
                        },
                        None => None,
                    },
                    _ => None,
                };
                let icon_file = match icon_png_b64 {
                    Some(encoded) => match b64::decode(&encoded) {
                        Some(png) => self.store.write_icon_png(&id, &png).ok(),
                        None => None,
                    },
                    None => None,
                };
                let entry = ShortcutEntry {
                    id,
                    title: title.trim().to_owned(),
                    target: target.trim().to_owned(),
                    args,
                    workdir,
                    vault_file,
                    icon_file,
                };
                if let Err(e) = entry.validate() {
                    self.store.delete_shortcut_assets(&entry);
                    self.push_notice(true, format!("Invalid shortcut: {e}"));
                    return;
                }
                self.config.bentos[idx].shortcuts.push(entry.clone());
                if let Err(e) = self.store.save(&self.config) {
                    self.config.bentos[idx].shortcuts.pop();
                    self.store.delete_shortcut_assets(&entry);
                    self.push_notice(true, format!("Could not save shortcut: {e}"));
                } else {
                    self.push_notice(false, format!("Pinned \"{}\".", entry.title));
                }
            }
            UiMsg::EditShortcut {
                from_bento_id,
                to_bento_id,
                shortcut_id,
                title,
                target,
                args,
                workdir,
                ..
            } => {
                if !self.require_admin(now_instant) {
                    return;
                }
                let Some(from_idx) = self
                    .config
                    .bentos
                    .iter()
                    .position(|b| b.id == from_bento_id)
                else {
                    return;
                };
                let Some(to_idx) = self.config.bentos.iter().position(|b| b.id == to_bento_id)
                else {
                    return;
                };
                let Some(sc_idx) = self.config.bentos[from_idx]
                    .shortcuts
                    .iter()
                    .position(|s| s.id == shortcut_id)
                else {
                    return;
                };
                if from_idx != to_idx
                    && self.config.bentos[to_idx].shortcuts.len() >= MAX_SHORTCUTS_PER_BENTO
                {
                    self.push_notice(true, "Destination Bento is full.");
                    return;
                }
                let prev = self.config.bentos.clone();
                let mut entry = self.config.bentos[from_idx].shortcuts.remove(sc_idx);
                let new_target = target.trim().to_owned();
                let launch_changed =
                    entry.target != new_target || entry.args != args || entry.workdir != workdir;
                let stale_vault = if launch_changed {
                    entry.vault_file.take()
                } else {
                    None
                };
                entry.title = title.trim().to_owned();
                entry.target = new_target;
                entry.args = args;
                entry.workdir = workdir;
                if let Err(e) = entry.validate() {
                    self.config.bentos = prev;
                    self.push_notice(true, format!("Invalid shortcut edit: {e}"));
                    return;
                }
                if from_idx == to_idx {
                    self.config.bentos[from_idx].shortcuts.insert(sc_idx, entry);
                } else {
                    self.config.bentos[to_idx].shortcuts.push(entry);
                }
                if let Err(e) = self.store.save(&self.config) {
                    self.config.bentos = prev;
                    self.push_notice(true, format!("Could not save shortcut edit: {e}"));
                } else if let Some(vault_file) = stale_vault
                    && let Some(p) = self.store.vault_path(&vault_file)
                {
                    let _ = std::fs::remove_file(p);
                }
            }
            UiMsg::MoveShortcut {
                bento_id,
                shortcut_id,
                delta,
                ..
            } => {
                if !self.require_admin(now_instant) {
                    return;
                }
                let Some(b_idx) = self.config.bentos.iter().position(|b| b.id == bento_id) else {
                    return;
                };
                let list = &mut self.config.bentos[b_idx].shortcuts;
                let Some(pos) = list.iter().position(|s| s.id == shortcut_id) else {
                    return;
                };
                let target_pos = if delta < 0 {
                    pos.saturating_sub(1)
                } else {
                    (pos + 1).min(list.len().saturating_sub(1))
                };
                if target_pos == pos {
                    return;
                }
                list.swap(pos, target_pos);
                if let Err(e) = self.store.save(&self.config) {
                    self.config.bentos[b_idx].shortcuts.swap(pos, target_pos);
                    self.push_notice(true, format!("Could not reorder shortcut: {e}"));
                }
            }
            UiMsg::RemoveShortcut {
                bento_id,
                shortcut_id,
                ..
            } => {
                if !self.require_admin(now_instant) {
                    return;
                }
                let Some(b_idx) = self.config.bentos.iter().position(|b| b.id == bento_id) else {
                    return;
                };
                let Some(pos) = self.config.bentos[b_idx]
                    .shortcuts
                    .iter()
                    .position(|s| s.id == shortcut_id)
                else {
                    return;
                };
                let removed = self.config.bentos[b_idx].shortcuts.remove(pos);
                if let Err(e) = self.store.save(&self.config) {
                    self.config.bentos[b_idx].shortcuts.insert(pos, removed);
                    self.push_notice(true, format!("Could not remove shortcut: {e}"));
                    return;
                }
                self.store.delete_shortcut_assets(&removed);
            }
            UiMsg::ToggleDesktopIcons { hide, .. } => {
                if !self.require_admin(now_instant) {
                    return;
                }
                let prev = self.config.universal.hide_desktop_icons;
                self.config.universal.hide_desktop_icons = hide;
                if let Err(e) = self.store.save(&self.config) {
                    self.config.universal.hide_desktop_icons = prev;
                    self.push_notice(true, format!("Could not save desktop icon setting: {e}"));
                }
            }
            UiMsg::ScanDesktopClutter { .. } => {
                if !self.require_admin(now_instant) {
                    return;
                }
                let count = desktop_clean::scan_desktop_shortcuts(desktop_dirs).len();
                self.clutter_seq += 1;
                self.last_clutter = Some((self.clutter_seq, count));
            }
            UiMsg::CleanDesktopClutter { .. } => {
                if !self.require_admin(now_instant) {
                    return;
                }
                let report = desktop_clean::clean_desktop_shortcuts(desktop_dirs);
                let msg = if report.failed == 0 {
                    if report.removed == 1 {
                        "Removed 1 desktop shortcut.".to_owned()
                    } else {
                        format!("Removed {} desktop shortcuts.", report.removed)
                    }
                } else {
                    format!(
                        "Removed {} shortcuts ({} could not be removed).",
                        report.removed, report.failed
                    )
                };
                self.push_notice(report.failed > 0, msg);
            }
        }
    }

    fn require_admin(&mut self, now: Instant) -> bool {
        if !self.admin_unlocked {
            self.push_notice(true, "Unlock Admin Mode first.");
            return false;
        }
        self.bump_admin_deadline(now);
        true
    }

    fn bump_admin_deadline(&mut self, now: Instant) {
        let mins = self.config.universal.admin_relock_mins;
        if mins == 0 {
            self.admin_deadline = None;
        } else {
            self.admin_deadline = now.checked_add(Duration::from_secs(u64::from(mins) * 60));
        }
    }

    fn push_notice(&mut self, error: bool, text: impl Into<String>) {
        self.notice_seq += 1;
        self.last_notice = Some((self.notice_seq, error, text.into()));
    }

    fn push_pin_error(&mut self, reason: impl Into<String>) {
        self.pin_error_seq += 1;
        self.last_pin_error = Some((self.pin_error_seq, reason.into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::UniversalSettings;
    use crate::pipe::VERSION;

    #[test]
    fn refuses_mutations_while_locked_and_allows_after_pin_setup_and_unlock() {
        let tmp = tempfile::tempdir().unwrap();
        let mut engine = Engine::new(DeskpinStore::new(tmp.path())).unwrap();
        let now = Instant::now();

        // Locked: CreateBento refused
        engine.handle_at(
            UiMsg::CreateBento {
                protocol: VERSION,
                title: "Apps".into(),
                x: 100,
                y: 100,
                width: 400,
                height: 300,
            },
            &[],
            now,
            1000,
        );
        assert_eq!(engine.snapshot().config.bentos.len(), 1);
        assert!(engine.snapshot().notice.unwrap().1);

        // Set initial PIN -> auto-unlocks
        engine.handle_at(
            UiMsg::SetInitialPin {
                protocol: VERSION,
                pin: "2580".into(),
            },
            &[],
            now,
            1001,
        );
        assert!(engine.snapshot().has_pin);
        assert!(engine.snapshot().admin_unlocked);

        // Create second Bento while unlocked -> succeeds
        engine.handle_at(
            UiMsg::CreateBento {
                protocol: VERSION,
                title: "Apps".into(),
                x: 100,
                y: 100,
                width: 400,
                height: 300,
            },
            &[],
            now,
            1002,
        );
        assert_eq!(engine.snapshot().config.bentos.len(), 2);

        // Auto-relocks after 5 minutes
        assert!(!engine.check_idle_relock(now + Duration::from_secs(299)));
        assert!(engine.check_idle_relock(now + Duration::from_secs(300)));
        assert!(!engine.snapshot().admin_unlocked);

        // 5 wrong PINs lock out for 60s
        for i in 0..5 {
            engine.handle_at(
                UiMsg::UnlockAdmin {
                    protocol: VERSION,
                    pin: "0000".into(),
                },
                &[],
                now,
                2000 + i,
            );
        }
        assert!(engine.snapshot().pin_error.unwrap().1.contains("60 s"));
        // Correct PIN during lockout is still refused
        engine.handle_at(
            UiMsg::UnlockAdmin {
                protocol: VERSION,
                pin: "2580".into(),
            },
            &[],
            now,
            2030,
        );
        assert!(!engine.snapshot().admin_unlocked);

        // Correct PIN after 60s unlocks cleanly
        engine.handle_at(
            UiMsg::UnlockAdmin {
                protocol: VERSION,
                pin: "2580".into(),
            },
            &[],
            now,
            2065,
        );
        assert!(engine.snapshot().admin_unlocked);

        // Update universal settings persists cleanly
        let u = UniversalSettings {
            icon_size: 64,
            ..UniversalSettings::default()
        };
        engine.handle_at(
            UiMsg::UpdateUniversal {
                protocol: VERSION,
                universal: u,
            },
            &[],
            now,
            2066,
        );
        assert_eq!(engine.snapshot().config.universal.icon_size, 64);
    }

    #[test]
    fn edit_shortcut_preserves_vault_on_rename_and_clears_stale_vault_on_target_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let store = DeskpinStore::new(tmp.path());
        let mut engine = Engine::new(store.clone()).unwrap();
        let now = Instant::now();
        engine.handle_at(
            UiMsg::SetInitialPin {
                protocol: VERSION,
                pin: "2580".into(),
            },
            &[],
            now,
            1000,
        );
        let bento_id = engine.snapshot().config.bentos[0].id.clone();
        engine.handle_at(
            UiMsg::ImportShortcut {
                protocol: VERSION,
                bento_id: bento_id.clone(),
                title: "Valorant".into(),
                target: r"C:\Riot\RiotClient.exe".into(),
                args: String::new(),
                workdir: String::new(),
                vault_ext: Some("lnk".into()),
                vault_b64: Some(b64::encode(b"FAKE-LNK")),
                icon_png_b64: None,
            },
            &[],
            now,
            1001,
        );
        let sc = engine.snapshot().config.bentos[0].shortcuts[0].clone();
        let vault_name = sc.vault_file.clone().unwrap();
        assert!(store.vault_path(&vault_name).unwrap().is_file());

        // Rename only -> vault file stays intact
        engine.handle_at(
            UiMsg::EditShortcut {
                protocol: VERSION,
                from_bento_id: bento_id.clone(),
                to_bento_id: bento_id.clone(),
                shortcut_id: sc.id.clone(),
                title: "Valorant Ranked".into(),
                target: sc.target.clone(),
                args: String::new(),
                workdir: String::new(),
            },
            &[],
            now,
            1002,
        );
        assert_eq!(
            engine.snapshot().config.bentos[0].shortcuts[0]
                .vault_file
                .as_deref(),
            Some(vault_name.as_str())
        );

        // Changing args -> stale vault file is cleared & removed so edited args actually run
        engine.handle_at(
            UiMsg::EditShortcut {
                protocol: VERSION,
                from_bento_id: bento_id.clone(),
                to_bento_id: bento_id,
                shortcut_id: sc.id,
                title: "Valorant Ranked".into(),
                target: sc.target,
                args: "--launch-product=valorant".into(),
                workdir: String::new(),
            },
            &[],
            now,
            1003,
        );
        let updated = &engine.snapshot().config.bentos[0].shortcuts[0];
        assert!(updated.vault_file.is_none());
        assert_eq!(updated.args, "--launch-product=valorant");
        assert!(!store.vault_path(&vault_name).unwrap().exists());
    }

    #[test]
    fn adjustable_admin_relock_and_ephemeral_temp_shortcuts_never_persist_to_toml() {
        let tmp = tempfile::tempdir().unwrap();
        let store = DeskpinStore::new(tmp.path());
        let mut engine = Engine::new(store.clone()).unwrap();
        let now = Instant::now();

        engine.handle_at(
            UiMsg::SetInitialPin {
                protocol: VERSION,
                pin: "2580".into(),
            },
            &[],
            now,
            1000,
        );
        // Switch auto-relock to 1 minute -> locks at 60 s instead of 300 s.
        let mut u = engine.snapshot().config.universal;
        u.admin_relock_mins = 1;
        engine.handle_at(
            UiMsg::UpdateUniversal {
                protocol: VERSION,
                universal: u,
            },
            &[],
            now,
            1001,
        );
        assert!(!engine.check_idle_relock(now + Duration::from_secs(59)));
        assert!(engine.check_idle_relock(now + Duration::from_secs(60)));
        assert!(!engine.snapshot().admin_unlocked);

        // Unlock again and set auto-relock to Off (0) -> never auto-relocks.
        engine.handle_at(
            UiMsg::UnlockAdmin {
                protocol: VERSION,
                pin: "2580".into(),
            },
            &[],
            now,
            1002,
        );
        u.admin_relock_mins = 0;
        engine.handle_at(
            UiMsg::UpdateUniversal {
                protocol: VERSION,
                universal: u,
            },
            &[],
            now,
            1003,
        );
        assert!(engine.admin_deadline().is_none());
        assert!(!engine.check_idle_relock(now + Duration::from_secs(99_999)));
        assert!(engine.snapshot().admin_unlocked);

        // Set ephemeral temp shortcuts -> present in live Snapshot, NEVER persisted in deskpin.toml!
        assert!(engine.set_temp_shortcuts(vec![TempShortcut {
            id: "tmp-1".into(),
            title: "Installed Game".into(),
            source_path: r"C:\Users\Public\Desktop\Installed Game.lnk".into(),
            target: String::new(),
            args: String::new(),
            workdir: String::new(),
        }]));
        assert_eq!(engine.snapshot().temp_shortcuts.len(), 1);
        let raw_toml = std::fs::read_to_string(store.config_path()).unwrap();
        assert!(!raw_toml.contains("Installed Game"));
        let fresh = Engine::new(store).unwrap();
        assert!(fresh.snapshot().temp_shortcuts.is_empty());
    }
}
