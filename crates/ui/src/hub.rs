//! Central UI coordinator bridging the backend (Lifeline Named Pipe or standalone local Engine)
//! with the primary `bento-0` window and lazily spawned, zero-idle-RAM dynamic windows
//! (`bento-1..7`, temporary `bento-temp`, and `settings`).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::b64;
use common::config::{BentoConfig, DeskpinConfigPublic, MAX_BENTOS, ShortcutEntry};
use common::desktop_clean;
use common::engine::Engine;
use common::icon_norm::decode_png_rgba;
use common::layout::{BentoRect, place_without_overlap, resolve_bento_collisions, temp_bento_rect};
use common::pipe::{BentoGeometry, ServiceMsg, TempShortcut, UiMsg, VERSION};
use common::store::DeskpinStore;
use rune::{AppHandle, Pixels, WindowHandle};
use tokio::sync::mpsc;

use crate::bento::{self, BentoState, TEMP_SLOT};
use crate::settings_win::{self, SettingsMode, SettingsState, SettingsTab};
use crate::shell_win;
use crate::theme::SHADOW_PAD;
use crate::wallpaper;

pub enum Backend {
    Pipe(mpsc::UnboundedSender<UiMsg>),
    Local(Arc<Mutex<LocalState>>),
}

pub struct LocalState {
    engine: Engine,
    last_notice_id: u64,
    last_pin_err_id: u64,
    last_clutter_id: u64,
}

impl LocalState {
    pub fn from_engine(engine: Engine) -> Self {
        Self {
            engine,
            last_notice_id: 0,
            last_pin_err_id: 0,
            last_clutter_id: 0,
        }
    }
}

pub fn spawn_local_relock_watcher(hub: &Arc<UiHub>, local: &Arc<Mutex<LocalState>>) {
    let weak_hub = Arc::downgrade(hub);
    let weak_local = Arc::downgrade(local);
    let _ = std::thread::Builder::new()
        .name("deskpin-local-relock".into())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(5));
                let (Some(hub), Some(loc)) = (weak_hub.upgrade(), weak_local.upgrade()) else {
                    return;
                };
                let relocked = {
                    let mut guard = loc.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.engine.check_idle_relock(Instant::now()) {
                        Some(guard.engine.snapshot())
                    } else {
                        None
                    }
                };
                if let Some(s) = relocked {
                    hub.apply_local_snapshot(s, &loc);
                }
            }
        });
}

#[derive(Clone)]
struct PendingSettingsOpen {
    mode: SettingsMode,
    bento_id: Option<String>,
    edit_entry: Option<ShortcutEntry>,
    size: (f32, f32),
}

#[derive(Default)]
struct Shared {
    config: DeskpinConfigPublic,
    data_dir: PathBuf,
    has_pin: bool,
    admin_unlocked: bool,
    effective_hide_desktop_icons: bool,
    last_synced_hide: Option<bool>,
    icons: HashMap<String, Pixels>,
    /// Active dynamically opened permanent Bentos (`slot >= 1`). Destroyed completely when closed!
    dynamic_bentos: HashMap<usize, AppHandle<BentoState>>,
    opening_bentos: HashSet<usize>,
    /// Ephemeral session-only shortcuts and volatile in-memory icon Pixels.
    temp_shortcuts: Vec<TempShortcut>,
    temp_icons: HashMap<String, Pixels>,
    temp_handle: Option<AppHandle<BentoState>>,
    opening_temp: bool,
    temp_rect: Option<BentoRect>,
    /// Lazily spawned `settings` window handle — destroyed completely when closed!
    settings_handle: Option<AppHandle<SettingsState>>,
    opening_settings: bool,
    pending_settings: Option<PendingSettingsOpen>,
}

pub struct UiHub {
    backend: Option<Backend>,
    bento_0: AppHandle<BentoState>,
    bento_windows: Mutex<HashMap<usize, WindowHandle>>,
    shared: Mutex<Shared>,
}

impl UiHub {
    pub fn new(backend: Option<Backend>, bento_0: AppHandle<BentoState>) -> Arc<Self> {
        Arc::new(Self {
            backend,
            bento_0,
            bento_windows: Mutex::new(HashMap::new()),
            shared: Mutex::new(Shared::default()),
        })
    }

    pub fn register_bento_window(&self, slot: usize, w: WindowHandle) {
        if let Ok(mut map) = self.bento_windows.lock() {
            map.insert(slot, w.clone());
        }
        let geom = {
            let sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if slot == TEMP_SLOT {
                sh.temp_rect
            } else {
                sh.config
                    .bentos
                    .get(slot)
                    .map(|b| BentoRect::new(b.x, b.y, b.width, b.height))
            }
        };
        if let Some(r) = geom {
            apply_native_rect(&w, r);
        }
    }

    pub fn unregister_bento_slot(&self, slot: usize) {
        if let Ok(mut map) = self.bento_windows.lock() {
            map.remove(&slot);
        }
        if let Ok(mut sh) = self.shared.lock() {
            if slot == TEMP_SLOT {
                sh.temp_handle = None;
                sh.opening_temp = false;
                if sh.temp_shortcuts.is_empty() {
                    sh.temp_icons.clear();
                }
            } else if slot > 0 {
                sh.dynamic_bentos.remove(&slot);
                sh.opening_bentos.remove(&slot);
            }
        }
    }

    pub fn unregister_settings_window(&self) {
        if let Ok(mut sh) = self.shared.lock() {
            sh.settings_handle = None;
            sh.opening_settings = false;
        }
    }

    pub fn bento_window(&self, slot: usize) -> Option<WindowHandle> {
        self.bento_windows
            .lock()
            .ok()
            .and_then(|map| map.get(&slot).cloned())
    }

    pub fn quit_all(&self) {
        self.bento_0.quit();
    }

    /// Global `Ctrl+Shift+Alt+D` handler: locks if unlocked, else opens the Admin PIN modal.
    pub fn toggle_admin_from_hotkey(self: &Arc<Self>) {
        let unlocked = self
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .admin_unlocked;
        if unlocked {
            self.send(UiMsg::LockAdmin { protocol: VERSION });
        } else {
            self.open_pin_modal();
        }
    }

    /// Sends one validated `UiMsg` to the service (or processes it directly in standalone mode).
    pub fn send(self: &Arc<Self>, msg: UiMsg) {
        match &self.backend {
            Some(Backend::Pipe(tx)) => {
                let _ = tx.send(msg);
            }
            Some(Backend::Local(local)) => {
                let snap = {
                    let mut g = local.lock().unwrap_or_else(|e| e.into_inner());
                    let dirs = desktop_clean::default_desktop_dirs();
                    g.engine.handle(msg, &dirs, Instant::now());
                    g.engine.snapshot()
                };
                self.apply_local_snapshot(snap, local);
            }
            None => {}
        }
    }

    fn apply_local_snapshot(
        self: &Arc<Self>,
        snap: common::engine::Snapshot,
        local: &Arc<Mutex<LocalState>>,
    ) {
        self.apply_service_msg(ServiceMsg::State {
            protocol: VERSION,
            config: snap.config,
            data_dir: snap.data_dir,
            has_pin: snap.has_pin,
            admin_unlocked: snap.admin_unlocked,
            effective_hide_desktop_icons: snap.effective_hide_desktop_icons,
        });
        let (notice, pin_err, clutter) = {
            let mut g = local.lock().unwrap_or_else(|e| e.into_inner());
            let n = snap.notice.filter(|(id, _, _)| {
                if *id > g.last_notice_id {
                    g.last_notice_id = *id;
                    true
                } else {
                    false
                }
            });
            let p = snap.pin_error.filter(|(id, _)| {
                if *id > g.last_pin_err_id {
                    g.last_pin_err_id = *id;
                    true
                } else {
                    false
                }
            });
            let c = snap.clutter_count.filter(|(id, _)| {
                if *id > g.last_clutter_id {
                    g.last_clutter_id = *id;
                    true
                } else {
                    false
                }
            });
            (n, p, c)
        };
        if let Some((id, error, text)) = notice {
            self.apply_service_msg(ServiceMsg::Notice {
                protocol: VERSION,
                id,
                error,
                text,
            });
        }
        if let Some((id, reason)) = pin_err {
            self.apply_service_msg(ServiceMsg::PinError {
                protocol: VERSION,
                id,
                reason,
            });
        }
        if let Some((id, count)) = clutter {
            self.apply_service_msg(ServiceMsg::DesktopClutterCount {
                protocol: VERSION,
                id,
                count,
            });
        }
    }

    /// Applies an authoritative message from `deskpin-service` (or local engine) to all active windows.
    pub fn apply_service_msg(self: &Arc<Self>, msg: ServiceMsg) {
        match msg {
            ServiceMsg::State {
                config,
                data_dir,
                has_pin,
                admin_unlocked,
                effective_hide_desktop_icons,
                ..
            } => {
                let data_path = PathBuf::from(&data_dir);
                // Decode any newly referenced icon PNGs OFF `self.shared.lock()` so UI clicks never block on disk I/O.
                let store = DeskpinStore::new(&data_path);
                let mut referenced = HashSet::new();
                for b in &config.bentos {
                    for sc in &b.shortcuts {
                        if let Some(icon_file) = &sc.icon_file {
                            referenced.insert(icon_file.clone());
                        }
                    }
                }
                let missing_icons: Vec<(String, PathBuf)> = {
                    let sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                    referenced
                        .iter()
                        .filter(|f| !sh.icons.contains_key(*f))
                        .filter_map(|f| store.icon_path(f).map(|full| (f.clone(), full)))
                        .collect()
                };
                let mut loaded_icons = Vec::with_capacity(missing_icons.len());
                for (icon_file, full) in missing_icons {
                    if let Ok(bytes) = std::fs::read(&full)
                        && let Ok((w, h, rgba)) = decode_png_rgba(&bytes)
                    {
                        let px = Pixels::new();
                        px.set(w, h, rgba);
                        loaded_icons.push((icon_file, px));
                    }
                }

                let (
                    sync_hide,
                    icons_snapshot,
                    was_unlocked,
                    existing_dyn,
                    slots_to_open,
                    handles_to_close,
                    settings_handle,
                    has_temps,
                ) = {
                    let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                    let prev_unlocked = sh.admin_unlocked;
                    sh.config = config.clone();
                    sh.data_dir = data_path.clone();
                    sh.has_pin = has_pin;
                    sh.admin_unlocked = admin_unlocked;
                    sh.effective_hide_desktop_icons = effective_hide_desktop_icons;

                    for (icon_file, px) in loaded_icons {
                        sh.icons.insert(icon_file, px);
                    }
                    sh.icons.retain(|k, _| referenced.contains(k));

                    let need_hide = if sh.last_synced_hide != Some(effective_hide_desktop_icons) {
                        sh.last_synced_hide = Some(effective_hide_desktop_icons);
                        Some(effective_hide_desktop_icons)
                    } else {
                        None
                    };

                    // Decide which dynamic Bento slots (1..N) to update, spawn, or close & free!
                    let total = config.bentos.len();
                    let mut existing_dyn = Vec::new();
                    let mut slots_to_open = Vec::new();
                    for slot in 1..total {
                        if let Some(h) = sh.dynamic_bentos.get(&slot).cloned() {
                            existing_dyn.push((slot, h));
                        } else if sh.opening_bentos.insert(slot) {
                            slots_to_open.push(slot);
                        }
                    }
                    let mut handles_to_close = Vec::new();
                    let stale_slots: Vec<usize> = sh
                        .dynamic_bentos
                        .keys()
                        .copied()
                        .filter(|&slot| slot >= total)
                        .collect();
                    for slot in stale_slots {
                        if let Some(h) = sh.dynamic_bentos.remove(&slot) {
                            handles_to_close.push(h);
                        }
                    }
                    sh.opening_bentos.retain(|&slot| slot < total);

                    (
                        need_hide,
                        sh.icons.clone(),
                        prev_unlocked,
                        existing_dyn,
                        slots_to_open,
                        handles_to_close,
                        sh.settings_handle.clone(),
                        !sh.temp_shortcuts.is_empty(),
                    )
                };

                #[cfg(windows)]
                {
                    crate::win::set_locked_mode(!admin_unlocked);
                    if let Some(hide) = sync_hide {
                        std::thread::spawn(move || shell_win::sync_desktop_icons(hide));
                    }
                }
                #[cfg(not(windows))]
                let _ = sync_hide;

                let (screen_w, screen_h) = screen_size();
                let total_bentos = config.bentos.len();

                // Update anchor slot 0 (apply_native_geometry runs on UI thread inside update!)
                if let Some(bento0) = config.bentos.first().cloned() {
                    let native_w = self.bento_window(0);
                    let icon_map = icons_snapshot.clone();
                    let data_dir_c = data_path.clone();
                    let universal = config.universal;
                    let bento_names: Vec<(String, String)> = config
                        .bentos
                        .iter()
                        .map(|b| (b.id.clone(), b.title.clone()))
                        .collect();
                    self.bento_0.update(move |s, _| {
                        let scale = native_w.as_ref().map(window_scale).unwrap_or(1.0);
                        if let Some(w) = &native_w {
                            apply_native_geometry(w, &bento0);
                        }
                        s.sync_from_service(
                            bento0,
                            universal,
                            data_dir_c,
                            has_pin,
                            admin_unlocked,
                            total_bentos,
                            bento_names,
                            &icon_map,
                            screen_w,
                            screen_h,
                            scale,
                        );
                    });
                }

                // Update already-open dynamic slots (1..N)
                let bento_names_all: Vec<(String, String)> = config
                    .bentos
                    .iter()
                    .map(|b| (b.id.clone(), b.title.clone()))
                    .collect();
                for (slot, handle) in existing_dyn {
                    if let Some(bento) = config.bentos.get(slot).cloned() {
                        let native_w = self.bento_window(slot);
                        let icon_map = icons_snapshot.clone();
                        let data_dir_c = data_path.clone();
                        let universal = config.universal;
                        let names_c = bento_names_all.clone();
                        handle.update(move |s, _| {
                            let scale = native_w.as_ref().map(window_scale).unwrap_or(1.0);
                            if let Some(w) = &native_w {
                                apply_native_geometry(w, &bento);
                            }
                            s.sync_from_service(
                                bento,
                                universal,
                                data_dir_c,
                                has_pin,
                                admin_unlocked,
                                total_bentos,
                                names_c,
                                &icon_map,
                                screen_w,
                                screen_h,
                                scale,
                            );
                        });
                    }
                }

                // Close & completely destroy any deleted Bento windows (0 MB RAM!).
                for h in handles_to_close {
                    h.close();
                }

                // Spawn newly needed Bento windows on the UI thread via `rune::open_window`.
                if !slots_to_open.is_empty() {
                    let hub_c = self.clone();
                    self.bento_0.update(move |_, _| {
                        for slot in slots_to_open {
                            hub_c.spawn_dynamic_bento_on_ui_thread(slot);
                        }
                    });
                }

                // Sync temp Bento if currently visible (theme/admin/permanent-bento-list updates).
                if has_temps {
                    self.sync_temp_bento();
                }

                // Update open settings window (if any); auto-close PIN modal on unlock and Admin dialogs on lock.
                if let Some(sh_win) = settings_handle {
                    let cfg_c = config.clone();
                    sh_win.update(move |s, tx| {
                        s.sync_state(cfg_c, has_pin, admin_unlocked);
                        if (admin_unlocked && !was_unlocked && s.is_pin_modal())
                            || (!admin_unlocked && was_unlocked && !s.is_pin_modal())
                        {
                            tx.close_window();
                        }
                    });
                }
            }
            ServiceMsg::TempShortcuts { shortcuts, .. } => {
                self.handle_temp_shortcuts(shortcuts);
            }
            ServiceMsg::Notice { error, text, .. } => {
                let t_c = text.clone();
                self.bento_0
                    .update(move |s, tx| s.set_notice(error, t_c, tx));
                if let Some(sh_win) = self
                    .shared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .settings_handle
                    .clone()
                {
                    sh_win.update(move |s, _| {
                        s.set_notice(error, text);
                    });
                }
            }
            ServiceMsg::PinError { reason, .. } => {
                if let Some(sh_win) = self
                    .shared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .settings_handle
                    .clone()
                {
                    sh_win.update(move |s, tx| {
                        s.set_pin_error(reason, tx);
                    });
                }
            }
            ServiceMsg::DesktopClutterCount { count, .. } => {
                if let Some(sh_win) = self
                    .shared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .settings_handle
                    .clone()
                {
                    sh_win.update(move |s, _| {
                        s.set_clutter_count(count);
                    });
                }
            }
        }
    }

    fn spawn_dynamic_bento_on_ui_thread(self: &Arc<Self>, slot: usize) {
        let init_data = {
            let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.opening_bentos.remove(&slot);
            if sh.dynamic_bentos.contains_key(&slot) {
                return;
            }
            let Some(bento) = sh.config.bentos.get(slot).cloned() else {
                return;
            };
            let names: Vec<(String, String)> = sh
                .config
                .bentos
                .iter()
                .map(|b| (b.id.clone(), b.title.clone()))
                .collect();
            (
                bento,
                sh.config.universal,
                sh.data_dir.clone(),
                sh.has_pin,
                sh.admin_unlocked,
                sh.config.bentos.len(),
                names,
                sh.icons.clone(),
            )
        };
        let (bento_cfg, universal, data_dir, has_pin, admin_unlocked, total, names, icons) =
            init_data;
        let (screen_w, screen_h) = screen_size();
        let initial_size = (
            bento_cfg.width as f32 + 2.0 * SHADOW_PAD,
            bento_cfg.height as f32 + 2.0 * SHADOW_PAD,
        );
        let initial_pos = (
            bento_cfg.x - SHADOW_PAD.round() as i32,
            bento_cfg.y - SHADOW_PAD.round() as i32,
        );
        let hub_close = self.clone();
        let (app, handle) = bento::make_dynamic_app(
            slot,
            initial_size,
            move || {
                let mut s = BentoState::new(slot, false);
                s.sync_from_service(
                    bento_cfg,
                    universal,
                    data_dir,
                    has_pin,
                    admin_unlocked,
                    total,
                    names,
                    &icons,
                    screen_w,
                    screen_h,
                    1.0,
                );
                s
            },
            move || hub_close.unregister_bento_slot(slot),
        );
        {
            let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.dynamic_bentos.insert(slot, handle);
        }
        let spec = bento::make_window_spec(
            slot,
            false,
            app,
            Some(self.clone()),
            Some(initial_pos),
            Some(initial_size),
        );
        let _ = rune::open_window(spec);
    }

    /// Handles `ServiceMsg::TempShortcuts` — extracts volatile 96x96 icons off the UI
    /// thread and opens/updates/destroys the centered `bento-temp` window.
    fn handle_temp_shortcuts(self: &Arc<Self>, shortcuts: Vec<TempShortcut>) {
        if shortcuts.is_empty() {
            let close_h = {
                let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.temp_shortcuts.clear();
                sh.temp_icons.clear();
                sh.temp_rect = None;
                sh.opening_temp = false;
                sh.temp_handle.take()
            };
            if let Some(h) = close_h {
                h.close();
            }
            return;
        }

        let need_icons: Vec<(String, PathBuf)> = {
            let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            let live_ids: HashSet<String> = shortcuts.iter().map(|s| s.id.clone()).collect();
            sh.temp_icons.retain(|id, _| live_ids.contains(id));
            let missing: Vec<(String, PathBuf)> = shortcuts
                .iter()
                .filter(|sc| !sh.temp_icons.contains_key(&sc.id))
                .map(|sc| (sc.id.clone(), PathBuf::from(&sc.source_path)))
                .collect();
            sh.temp_shortcuts = shortcuts;
            missing
        };

        self.sync_temp_bento();

        if !need_icons.is_empty() {
            let hub_c = self.clone();
            std::thread::spawn(move || {
                let mut extracted = Vec::new();
                for (id, path) in need_icons {
                    if let Ok(prep) = shell_win::prepare_import(&path)
                        && let Some(png) = prep.icon_png
                        && let Ok((w, h, rgba)) = decode_png_rgba(&png)
                    {
                        let px = Pixels::new();
                        px.set(w, h, rgba);
                        extracted.push((id, px));
                    }
                }
                if !extracted.is_empty() {
                    {
                        let mut sh = hub_c.shared.lock().unwrap_or_else(|e| e.into_inner());
                        let live: HashSet<String> =
                            sh.temp_shortcuts.iter().map(|s| s.id.clone()).collect();
                        for (id, px) in extracted {
                            if live.contains(&id) {
                                sh.temp_icons.insert(id, px);
                            }
                        }
                    }
                    hub_c.sync_temp_bento();
                }
            });
        }
    }

    fn sync_temp_bento(self: &Arc<Self>) {
        let work = work_area();
        let (screen_w, screen_h) = screen_size();
        let (
            temp_bento,
            universal,
            data_dir,
            has_pin,
            admin_unlocked,
            bento_names,
            temp_icons,
            existing_handle,
            should_spawn,
        ) = {
            let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if sh.temp_shortcuts.is_empty() {
                return;
            }
            let fixed: Vec<BentoRect> = sh
                .config
                .bentos
                .iter()
                .map(|b| BentoRect::new(b.x, b.y, b.width, b.height))
                .collect();
            let rect = temp_bento_rect(
                sh.temp_shortcuts.len(),
                sh.config.universal.icon_size,
                &fixed,
                work,
                sh.config.universal.snap_grid_px,
            );
            sh.temp_rect = Some(rect);
            let entries: Vec<ShortcutEntry> = sh
                .temp_shortcuts
                .iter()
                .map(|ts| ShortcutEntry {
                    id: ts.id.clone(),
                    title: ts.title.clone(),
                    target: ts.source_path.clone(),
                    args: ts.args.clone(),
                    workdir: ts.workdir.clone(),
                    vault_file: None,
                    icon_file: sh.temp_icons.contains_key(&ts.id).then(|| ts.id.clone()),
                })
                .collect();
            let bento_cfg = BentoConfig {
                id: "bento-temp".into(),
                title: "Newly Installed".into(),
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
                use_universal: true,
                overrides: sh.config.universal.style(),
                shortcuts: entries,
            };
            let names: Vec<(String, String)> = sh
                .config
                .bentos
                .iter()
                .map(|b| (b.id.clone(), b.title.clone()))
                .collect();
            let existing = sh.temp_handle.clone();
            let spawn = existing.is_none() && !sh.opening_temp;
            if spawn {
                sh.opening_temp = true;
            }
            (
                bento_cfg,
                sh.config.universal,
                sh.data_dir.clone(),
                sh.has_pin,
                sh.admin_unlocked,
                names,
                sh.temp_icons.clone(),
                existing,
                spawn,
            )
        };

        if let Some(handle) = existing_handle {
            let native_w = self.bento_window(TEMP_SLOT);
            handle.update(move |s, _| {
                let scale = native_w.as_ref().map(window_scale).unwrap_or(1.0);
                if let Some(w) = &native_w {
                    apply_native_geometry(w, &temp_bento);
                }
                s.sync_from_service(
                    temp_bento,
                    universal,
                    data_dir,
                    has_pin,
                    admin_unlocked,
                    1,
                    bento_names,
                    &temp_icons,
                    screen_w,
                    screen_h,
                    scale,
                );
            });
        } else if should_spawn {
            let hub_c = self.clone();
            self.bento_0.update(move |_, _| {
                hub_c.spawn_temp_bento_on_ui_thread();
            });
        }
    }

    fn spawn_temp_bento_on_ui_thread(self: &Arc<Self>) {
        let work = work_area();
        let (screen_w, screen_h) = screen_size();
        let init_data = {
            let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.opening_temp = false;
            if sh.temp_handle.is_some() || sh.temp_shortcuts.is_empty() {
                return;
            }
            let fixed: Vec<BentoRect> = sh
                .config
                .bentos
                .iter()
                .map(|b| BentoRect::new(b.x, b.y, b.width, b.height))
                .collect();
            let rect = temp_bento_rect(
                sh.temp_shortcuts.len(),
                sh.config.universal.icon_size,
                &fixed,
                work,
                sh.config.universal.snap_grid_px,
            );
            sh.temp_rect = Some(rect);
            let entries: Vec<ShortcutEntry> = sh
                .temp_shortcuts
                .iter()
                .map(|ts| ShortcutEntry {
                    id: ts.id.clone(),
                    title: ts.title.clone(),
                    target: ts.source_path.clone(),
                    args: ts.args.clone(),
                    workdir: ts.workdir.clone(),
                    vault_file: None,
                    icon_file: sh.temp_icons.contains_key(&ts.id).then(|| ts.id.clone()),
                })
                .collect();
            let bento_cfg = BentoConfig {
                id: "bento-temp".into(),
                title: "Newly Installed".into(),
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
                use_universal: true,
                overrides: sh.config.universal.style(),
                shortcuts: entries,
            };
            let names: Vec<(String, String)> = sh
                .config
                .bentos
                .iter()
                .map(|b| (b.id.clone(), b.title.clone()))
                .collect();
            (
                bento_cfg,
                sh.config.universal,
                sh.data_dir.clone(),
                sh.has_pin,
                sh.admin_unlocked,
                names,
                sh.temp_icons.clone(),
            )
        };
        let (bento_cfg, universal, data_dir, has_pin, admin_unlocked, names, icons) = init_data;
        let initial_size = (
            bento_cfg.width as f32 + 2.0 * SHADOW_PAD,
            bento_cfg.height as f32 + 2.0 * SHADOW_PAD,
        );
        let initial_pos = (
            bento_cfg.x - SHADOW_PAD.round() as i32,
            bento_cfg.y - SHADOW_PAD.round() as i32,
        );
        let hub_close = self.clone();
        let (app, handle) = bento::make_dynamic_app(
            TEMP_SLOT,
            initial_size,
            move || {
                let mut s = BentoState::new(TEMP_SLOT, true);
                s.trigger_morph_enter();
                s.sync_from_service(
                    bento_cfg,
                    universal,
                    data_dir,
                    has_pin,
                    admin_unlocked,
                    1,
                    names,
                    &icons,
                    screen_w,
                    screen_h,
                    1.0,
                );
                s
            },
            move || hub_close.unregister_bento_slot(TEMP_SLOT),
        );
        {
            let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.temp_handle = Some(handle.clone());
        }
        let spec = bento::make_window_spec(
            TEMP_SLOT,
            true,
            app,
            Some(self.clone()),
            Some(initial_pos),
            Some(initial_size),
        );
        let _ = rune::open_window(spec);
        // Kick off the 340 ms entrance timer immediately.
        handle.update(|_, tx| tx.wake_after(Duration::from_millis(16)));
    }

    /// Loads/reloads the 1/4-res desktop wallpaper on a background worker thread (zero UI-thread I/O)
    /// and updates every visible glass Bento once the new cache is ready.
    pub fn request_wallpaper_load(self: &Arc<Self>, screen_w: u32, screen_h: u32, force: bool) {
        let weak = Arc::downgrade(self);
        wallpaper::request_async_load(
            screen_w,
            screen_h,
            force,
            Arc::new(move || {
                if let Some(hub) = weak.upgrade() {
                    hub.refresh_wallpapers_from_cache();
                }
            }),
        );
    }

    /// Re-crops every visible glass Bento's 1/4-res blurred backdrop from the warm in-memory cache.
    pub fn refresh_wallpapers_from_cache(&self) {
        let (screen_w, screen_h) = screen_size();
        let handles: Vec<(usize, AppHandle<BentoState>)> = {
            let sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            let mut list = vec![(0, self.bento_0.clone())];
            for (&slot, h) in &sh.dynamic_bentos {
                list.push((slot, h.clone()));
            }
            if let Some(th) = &sh.temp_handle {
                list.push((TEMP_SLOT, th.clone()));
            }
            list
        };
        for (slot, handle) in handles {
            let native_w = self.bento_window(slot);
            handle.update(move |s, _| {
                if s.active {
                    let scale = native_w.as_ref().map(window_scale).unwrap_or(1.0);
                    s.refresh_backdrop(screen_w, screen_h, scale, true);
                }
            });
        }
    }

    /// Triggers an asynchronous wallpaper reload when Windows fires `WM_SETTINGCHANGE`.
    pub fn on_system_wallpaper_changed(self: &Arc<Self>) {
        let (screen_w, screen_h) = screen_size();
        self.request_wallpaper_load(screen_w, screen_h, true);
    }

    /// Re-verifies Windows desktop icon visibility off the UI thread after `explorer.exe` restarts
    /// (`TaskbarCreated`, e.g., when shell policies restart Explorer). Coalesced so
    /// rapid broadcasts spawn at most one background check after Explorer finishes initializing.
    pub fn on_explorer_restarted(self: &Arc<Self>) {
        #[cfg(windows)]
        {
            use std::sync::atomic::{AtomicBool, Ordering};
            static PENDING: AtomicBool = AtomicBool::new(false);
            if PENDING.swap(true, Ordering::AcqRel) {
                return;
            }
            let weak = Arc::downgrade(self);
            let spawned = std::thread::Builder::new()
                .name("deskpin-shell-sync".into())
                .spawn(move || {
                    std::thread::sleep(Duration::from_millis(400));
                    PENDING.store(false, Ordering::Release);
                    if let Some(hub) = weak.upgrade() {
                        let hide = hub
                            .shared
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .effective_hide_desktop_icons;
                        if hide {
                            shell_win::sync_desktop_icons(true);
                        }
                    }
                });
            if spawned.is_err() {
                PENDING.store(false, Ordering::Release);
            }
        }
    }

    fn open_or_update_settings(self: &Arc<Self>, req: PendingSettingsOpen) {
        let (existing, cfg, has_pin, unlocked, should_spawn) = {
            let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            let existing = sh.settings_handle.clone();
            let spawn = existing.is_none() && !sh.opening_settings;
            sh.pending_settings = Some(req.clone());
            if spawn {
                sh.opening_settings = true;
            }
            (
                existing,
                sh.config.clone(),
                sh.has_pin,
                sh.admin_unlocked,
                spawn,
            )
        };
        if let Some(handle) = existing {
            handle.update(move |s, tx| {
                s.sync_state(cfg, has_pin, unlocked);
                apply_pending_settings(s, req, tx);
            });
            handle.open();
        } else if should_spawn {
            let hub_c = self.clone();
            self.bento_0.update(move |_, _| {
                hub_c.spawn_settings_on_ui_thread();
            });
        }
    }

    fn spawn_settings_on_ui_thread(self: &Arc<Self>) {
        let init_data = {
            let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.opening_settings = false;
            if sh.settings_handle.is_some() {
                return;
            }
            let Some(req) = sh.pending_settings.take() else {
                return;
            };
            (sh.config.clone(), sh.has_pin, sh.admin_unlocked, req)
        };
        let (cfg, has_pin, unlocked, req) = init_data;
        let size = req.size;
        let focus_pin = matches!(req.mode, SettingsMode::PinSetup | SettingsMode::PinUnlock);
        let hub_close = self.clone();
        let (app, handle) = settings_win::make_dynamic_app(
            size,
            move || {
                let mut s = SettingsState::default();
                s.sync_state(cfg, has_pin, unlocked);
                let mut dummy_tx = rune::Tx::default();
                apply_pending_settings(&mut s, req, &mut dummy_tx);
                s
            },
            move || hub_close.unregister_settings_window(),
        );
        {
            let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.settings_handle = Some(handle.clone());
        }
        let work = work_area();
        let cx = work.0 + ((work.2 - work.0) - size.0.round() as i32) / 2;
        let cy = work.1 + ((work.3 - work.1) - size.1.round() as i32) / 2;
        let spec = settings_win::make_dynamic_window_spec(app, (cx, cy));
        let _ = rune::open_window(spec);
        if focus_pin {
            handle.update(|_, tx| tx.focus("pin-field-input", false));
        }
    }

    /// Opens the Admin PIN setup or unlock modal inside a lazily spawned `settings` window.
    pub fn open_pin_modal(self: &Arc<Self>) {
        let (has_pin, unlocked) = {
            let sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            (sh.has_pin, sh.admin_unlocked)
        };
        if unlocked {
            return;
        }
        let mode = if has_pin {
            SettingsMode::PinUnlock
        } else {
            SettingsMode::PinSetup
        };
        let size = if has_pin {
            (420.0, 340.0)
        } else {
            (420.0, 380.0)
        };
        self.open_or_update_settings(PendingSettingsOpen {
            mode,
            bento_id: None,
            edit_entry: None,
            size,
        });
    }

    pub fn open_settings(self: &Arc<Self>, bento_id: String, tab: SettingsTab) {
        let unlocked = self
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .admin_unlocked;
        if !unlocked {
            self.open_pin_modal();
            return;
        }
        self.send(UiMsg::AdminActivity { protocol: VERSION });
        self.open_or_update_settings(PendingSettingsOpen {
            mode: SettingsMode::Settings(tab),
            bento_id: Some(bento_id),
            edit_entry: None,
            size: (540.0, 680.0),
        });
    }

    pub fn open_edit_shortcut(self: &Arc<Self>, bento_id: String, entry: ShortcutEntry) {
        let unlocked = self
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .admin_unlocked;
        if !unlocked {
            return;
        }
        self.send(UiMsg::AdminActivity { protocol: VERSION });
        self.open_or_update_settings(PendingSettingsOpen {
            mode: SettingsMode::EditShortcut {
                from_bento_id: bento_id.clone(),
                to_bento_id: bento_id.clone(),
                shortcut_id: entry.id.clone(),
            },
            bento_id: Some(bento_id),
            edit_entry: Some(entry),
            size: (480.0, 500.0),
        });
    }

    pub fn open_clean_desktop(self: &Arc<Self>) {
        let unlocked = self
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .admin_unlocked;
        if !unlocked {
            return;
        }
        self.open_or_update_settings(PendingSettingsOpen {
            mode: SettingsMode::CleanDesktop { count: None },
            bento_id: None,
            edit_entry: None,
            size: (440.0, 310.0),
        });
        self.send(UiMsg::ScanDesktopClutter { protocol: VERSION });
    }

    /// Commits a dragged or resized Bento's geometry, runs the anti-collision
    /// solver in physical desktop coordinates so zero Bentos ever overlap/clip at any DPI scale,
    /// and atomically persists any shifted Bentos!
    pub fn commit_bento_geometry(self: &Arc<Self>, moved_slot: usize, moved_rect: BentoRect) {
        let scale = self
            .bento_window(moved_slot)
            .or_else(|| self.bento_window(0))
            .as_ref()
            .map(window_scale)
            .unwrap_or(1.0);
        let (mut phys_rects, logical_sizes, ids, grid, has_temps) = {
            let sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            let mut phys_rects = Vec::with_capacity(sh.config.bentos.len());
            let mut logical_sizes = Vec::with_capacity(sh.config.bentos.len());
            for (idx, b) in sh.config.bentos.iter().enumerate() {
                let (x, y, lw, lh) = if idx == moved_slot {
                    (
                        moved_rect.x,
                        moved_rect.y,
                        moved_rect.width,
                        moved_rect.height,
                    )
                } else {
                    (b.x, b.y, b.width, b.height)
                };
                logical_sizes.push((lw, lh));
                phys_rects.push(BentoRect::new(
                    x,
                    y,
                    (lw as f32 * scale).round().max(1.0) as u32,
                    (lh as f32 * scale).round().max(1.0) as u32,
                ));
            }
            let ids: Vec<String> = sh.config.bentos.iter().map(|b| b.id.clone()).collect();
            (
                phys_rects,
                logical_sizes,
                ids,
                sh.config.universal.snap_grid_px,
                !sh.temp_shortcuts.is_empty(),
            )
        };
        if moved_slot >= phys_rects.len() {
            return;
        }
        let work = work_area();
        resolve_bento_collisions(moved_slot, &mut phys_rects, work, grid);
        let layouts: Vec<BentoGeometry> = ids
            .into_iter()
            .zip(phys_rects)
            .zip(logical_sizes)
            .map(|((bento_id, r), (lw, lh))| BentoGeometry {
                bento_id,
                x: r.x,
                y: r.y,
                width: lw,
                height: lh,
            })
            .collect();
        self.send(UiMsg::SaveBentoLayout {
            protocol: VERSION,
            layouts,
        });
        if has_temps {
            self.sync_temp_bento();
        }
    }

    pub fn create_new_bento(self: &Arc<Self>) {
        let scale = self
            .bento_window(0)
            .as_ref()
            .map(window_scale)
            .unwrap_or(1.0);
        let (count, fixed, grid) = {
            let sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            let fixed: Vec<BentoRect> = sh
                .config
                .bentos
                .iter()
                .map(|b| {
                    BentoRect::new(
                        b.x,
                        b.y,
                        (b.width as f32 * scale).round().max(1.0) as u32,
                        (b.height as f32 * scale).round().max(1.0) as u32,
                    )
                })
                .collect();
            (
                sh.config.bentos.len(),
                fixed,
                sh.config.universal.snap_grid_px,
            )
        };
        if count >= MAX_BENTOS {
            return;
        }
        let default_names = [
            "Games",
            "Apps",
            "Tools",
            "Media",
            "Browser",
            "Esports",
            "Utilities",
            "Extras",
        ];
        let title = default_names
            .get(count)
            .copied()
            .unwrap_or("New Bento")
            .to_owned();
        let work = work_area();
        let offset = (count as i32) * 32;
        let log_w = 512u32;
        let log_h = 384u32;
        let desired = BentoRect::new(
            work.0 + 64 + offset,
            work.1 + 64 + offset,
            (log_w as f32 * scale).round() as u32,
            (log_h as f32 * scale).round() as u32,
        );
        let placed = place_without_overlap(desired, &fixed, work, grid);
        self.send(UiMsg::CreateBento {
            protocol: VERSION,
            title,
            x: placed.x,
            y: placed.y,
            width: log_w,
            height: log_h,
        });
    }

    /// Admin action: promotes a session-only temporary shortcut permanently into a chosen Bento.
    pub fn promote_temp_shortcut(
        self: &Arc<Self>,
        temp_id: String,
        source_path: PathBuf,
        target_bento_id: String,
    ) {
        self.import_paths(target_bento_id, vec![source_path]);
        self.send(UiMsg::DismissTempShortcut {
            protocol: VERSION,
            temp_id,
        });
    }

    /// Parses & extracts icons for dropped/picked files off the UI thread, then submits via pipe/engine.
    pub fn import_paths(self: &Arc<Self>, bento_id: String, paths: Vec<PathBuf>) {
        let hub = self.clone();
        std::thread::spawn(move || {
            let mut rejected = 0usize;
            for path in paths {
                match shell_win::prepare_import(&path) {
                    Ok(prep) => {
                        let vault_b64 = prep.vault_bytes.as_deref().map(b64::encode);
                        let icon_png_b64 = prep.icon_png.as_deref().map(b64::encode);
                        hub.send(UiMsg::ImportShortcut {
                            protocol: VERSION,
                            bento_id: bento_id.clone(),
                            title: prep.title,
                            target: prep.target,
                            args: prep.args,
                            workdir: prep.workdir,
                            vault_ext: prep.vault_ext,
                            vault_b64,
                            icon_png_b64,
                        });
                    }
                    Err(e) => {
                        rejected += 1;
                        tracing::warn!("skipping import {}: {e:#}", path.display());
                    }
                }
            }
            if rejected > 0 {
                let msg = if rejected == 1 {
                    "Skipped 1 unsupported file (pin .lnk, .exe, or .url).".to_owned()
                } else {
                    format!("Skipped {rejected} unsupported files (pin .lnk, .exe, or .url).")
                };
                hub.bento_0.update(move |s, tx| s.set_notice(true, msg, tx));
            }
        });
    }

    /// Opens the Win32 native file picker (`GetOpenFileNameW`) unowned on a dedicated worker thread
    /// (zero cross-thread input-queue attachment with the Bento UI thread) and pins the chosen file.
    pub fn pick_and_import(self: &Arc<Self>, bento_id: String) {
        self.send(UiMsg::AdminActivity { protocol: VERSION });
        let hub = self.clone();
        std::thread::spawn(move || {
            if let Some(path) = shell_win::pick_shortcut_file() {
                hub.import_paths(bento_id, vec![path]);
            }
        });
    }

    pub fn launch_shortcut(self: &Arc<Self>, slot: usize, is_temp: bool, entry: ShortcutEntry) {
        let (data_dir, target_handle) = {
            let sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            let h = if is_temp {
                sh.temp_handle.clone()
            } else if slot == 0 {
                Some(self.bento_0.clone())
            } else {
                sh.dynamic_bentos.get(&slot).cloned()
            };
            (sh.data_dir.clone(), h)
        };
        std::thread::spawn(move || {
            let res = if is_temp {
                shell_win::launch_path(std::path::Path::new(&entry.target), &entry.title)
            } else {
                shell_win::launch_shortcut(&data_dir, &entry)
            };
            if let Err(e) = res
                && let Some(app) = target_handle
            {
                let msg = format!("{e:#}");
                app.update(move |s, tx| s.set_notice(true, msg, tx));
            }
        });
    }
}

fn apply_pending_settings(s: &mut SettingsState, req: PendingSettingsOpen, tx: &mut rune::Tx) {
    match req.mode {
        SettingsMode::Settings(tab) => {
            let bid = req
                .bento_id
                .or_else(|| s.config.bentos.first().map(|b| b.id.clone()))
                .unwrap_or_else(|| "bento-0".into());
            s.open_settings_tab(bid, tab, tx);
        }
        SettingsMode::EditShortcut { .. } => {
            if let (Some(bid), Some(entry)) = (req.bento_id, req.edit_entry) {
                s.open_edit_shortcut(bid, entry, tx);
            }
        }
        other => {
            s.open_mode(other, tx);
        }
    }
    tx.resize_window_instant(req.size);
    tx.center_window();
}

pub fn screen_size() -> (u32, u32) {
    #[cfg(windows)]
    {
        crate::win::primary_screen_size()
    }
    #[cfg(not(windows))]
    {
        (1920, 1080)
    }
}

pub fn work_area() -> (i32, i32, i32, i32) {
    #[cfg(windows)]
    {
        crate::win::work_area()
    }
    #[cfg(not(windows))]
    {
        (0, 0, 1920, 1040)
    }
}

/// Returns a native window's DPI scale factor (fallback `1.0`).
pub fn window_scale(w: &WindowHandle) -> f32 {
    w.placement()
        .map(|p| if p.scale > 0.0 { p.scale as f32 } else { 1.0 })
        .unwrap_or(1.0)
}

/// Positions and sizes a native transparent Bento window including its outer `SHADOW_PAD` margin.
pub fn apply_native_geometry(w: &WindowHandle, bento: &BentoConfig) {
    apply_native_rect(
        w,
        BentoRect::new(bento.x, bento.y, bento.width, bento.height),
    );
}

pub fn apply_native_rect(w: &WindowHandle, rect: BentoRect) {
    let scale = window_scale(w);
    let pad = (SHADOW_PAD * scale).round() as i32;
    let win_x = rect.x - pad;
    let win_y = rect.y - pad;
    let win_w = ((rect.width as f32 + 2.0 * SHADOW_PAD) * scale).round() as u32;
    let win_h = ((rect.height as f32 + 2.0 * SHADOW_PAD) * scale).round() as u32;
    #[cfg(windows)]
    crate::win::set_window_rect(w, win_x, win_y, win_w, win_h);
    #[cfg(not(windows))]
    let _ = (win_x, win_y, win_w, win_h);
}
