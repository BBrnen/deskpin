//! Frosted-glass / solid multi-Bento desktop launcher window (`bento-0` anchor, lazily spawned
//! `bento-1..7`, and ephemeral `bento-temp`).
//!
//! - 1/4-resolution CPU pre-blurred wallpaper backdrop (avoids GPU `.backdrop_blur` pyramids)
//! - Uniform 96x96 normalized icons
//! - Adjustable per-shortcut launch cooldown + damped shake on re-click
//! - 16px snappable desktop grid + anti-collision layout solver
//! - Ephemeral centered `"Newly Installed"` Bento for session-added desktop shortcuts
//! - Inline circular progress ring + tabular countdown on the clicked icon
//! - Headless `--snap` visual verification scenes

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use common::config::{
    AccentColor, BentoConfig, BentoStyle, ClickMode, GlassFrost, MAX_BENTO_H, MAX_BENTO_W,
    MAX_BENTOS, MIN_BENTO_H, MIN_BENTO_W, ShortcutEntry, ThemeMode, UniversalSettings,
};
use common::icon_norm::NORM_SIZE;
use common::layout::{
    BentoRect, MORPH_DURATION_SECS, SHAKE_DURATION_SECS, cooldown_shake_offset_x, emil_ease_out,
    snap_and_clamp_rect, snap_u32,
};
use common::pipe::{UiMsg, VERSION};
use image::{Rgba, RgbaImage};
use rune::{
    App, AppHandle, AppSpec, Color, Cursor, Cx, Drag, El, Key, KeyEvent, LineCap, MotionIntent,
    Phase, Pixels, ScrollSpec, Shape, Spring, SurfaceFit, TextEdit, Tx, WindowOptions, WindowSpec,
    canvas, col, el, icon, oklch, oklcha, row, spacer, text,
};

use crate::hub::{self, UiHub};
use crate::settings_win::SettingsTab;
use crate::theme::ui::{BtnSize, BtnVariant, DpButton, DpInput, badge, confirm_overlay};
use crate::theme::{FAMILIES, FONTS, Palette, R_LG, R_MD, R_SM, R_XL, SHADOW_PAD, icons, ty};

pub const TITLE: &str = "Deskpin";
/// Dedicated slot index for the ephemeral temporary Bento (`bento-temp`).
pub const TEMP_SLOT: usize = MAX_BENTOS;

static HUB: OnceLock<Arc<UiHub>> = OnceLock::new();

pub fn bind_hub(hub: Arc<UiHub>) {
    let _ = HUB.set(hub);
}

fn hub() -> Option<&'static Arc<UiHub>> {
    HUB.get()
}

#[derive(Clone, Copy, Debug)]
struct DragSession {
    start_cursor: (i32, i32),
    start_x: i32,
    start_y: i32,
    start_w: u32,
    start_h: u32,
}

#[derive(Clone, Copy, Debug)]
struct CooldownVisual {
    /// Remaining fraction (`1.0` just clicked -> `0.0` finished).
    remaining_frac: f32,
    /// Whole seconds left (`1..=60`).
    remaining_secs: u32,
    /// Smooth subtle rotating highlight phase (radians).
    spin_rad: f32,
}

pub struct BentoState {
    pub slot: usize,
    pub is_temp: bool,
    pub active: bool,
    pub bento: BentoConfig,
    pub universal: UniversalSettings,
    pub data_dir: PathBuf,
    pub has_pin: bool,
    pub admin_unlocked: bool,
    pub total_bentos: usize,
    /// `(bento_id, title)` of all permanent Bentos (for Admin "Pin to <Bento>" action).
    pub permanent_bentos: Vec<(String, String)>,
    pub search: TextEdit,
    pub selected_id: Option<String>,
    pub confirm_remove: Option<(String, String)>,
    pub drop_hover: bool,
    /// Per-shortcut cooldown state: `shortcut_id -> (started_at_clock, duration_secs)`.
    cooldowns: HashMap<String, (Option<f64>, f64)>,
    /// Per-shortcut re-click shake state: `shortcut_id -> started_at_clock`.
    shakes: HashMap<String, Option<f64>>,
    /// Frozen visual overrides ONLY for headless `--scene launching` (guarantees 0 animating frames!).
    preview_cooldowns: HashMap<String, CooldownVisual>,
    preview_shakes: HashMap<String, f32>,
    /// 340 ms entrance animation on `bento-temp`: `Some(started_at)`.
    enter_anim: Option<Option<f64>>,
    pub notice: Option<(bool, String, Option<f64>)>,
    pub icons: HashMap<String, Pixels>,
    pub backdrop: Pixels,
    backdrop_key: Option<(i32, i32, u32, u32, bool, GlassFrost, bool)>,
    headless_backdrop_dark: Option<bool>,
    drag_move: Option<DragSession>,
    drag_resize: Option<DragSession>,
    clock: f64,
}

impl BentoState {
    pub fn new(slot: usize, is_temp: bool) -> Self {
        let bento = BentoConfig {
            id: if is_temp {
                "bento-temp".into()
            } else {
                format!("bento-{slot}")
            },
            title: if is_temp {
                "Newly Installed".into()
            } else {
                "Games".into()
            },
            ..BentoConfig::default()
        };
        Self {
            slot,
            is_temp,
            active: true,
            bento,
            universal: UniversalSettings::default(),
            data_dir: PathBuf::new(),
            has_pin: false,
            admin_unlocked: false,
            total_bentos: 1,
            permanent_bentos: vec![("bento-0".into(), "Games".into())],
            search: TextEdit::default(),
            selected_id: None,
            confirm_remove: None,
            drop_hover: false,
            cooldowns: HashMap::new(),
            shakes: HashMap::new(),
            preview_cooldowns: HashMap::new(),
            preview_shakes: HashMap::new(),
            enter_anim: None,
            notice: None,
            icons: HashMap::new(),
            backdrop: Pixels::new(),
            backdrop_key: None,
            headless_backdrop_dark: None,
            drag_move: None,
            drag_resize: None,
            clock: 0.0,
        }
    }

    pub fn trigger_morph_enter(&mut self) {
        self.enter_anim = Some(None);
    }

    pub fn style(&self) -> BentoStyle {
        self.bento.effective_style(&self.universal)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sync_from_service(
        &mut self,
        bento: BentoConfig,
        universal: UniversalSettings,
        data_dir: PathBuf,
        has_pin: bool,
        admin_unlocked: bool,
        total_bentos: usize,
        permanent_bentos: Vec<(String, String)>,
        icon_map: &HashMap<String, Pixels>,
        screen_w: u32,
        screen_h: u32,
        scale: f32,
    ) {
        self.active = true;
        self.bento = bento;
        self.universal = universal;
        self.data_dir = data_dir;
        self.has_pin = has_pin;
        self.admin_unlocked = admin_unlocked;
        self.total_bentos = total_bentos;
        self.permanent_bentos = permanent_bentos;
        if !admin_unlocked {
            self.selected_id = None;
            self.confirm_remove = None;
            self.drop_hover = false;
        } else if let Some(sel) = &self.selected_id
            && !self.bento.shortcuts.iter().any(|sc| &sc.id == sel)
        {
            self.selected_id = None;
        }
        self.icons.clear();
        for sc in &self.bento.shortcuts {
            if let Some(f) = &sc.icon_file
                && let Some(px) = icon_map.get(f)
            {
                self.icons.insert(f.clone(), px.clone());
            }
        }
        // Drop any stale cooldown/shake entries for removed shortcuts.
        self.cooldowns
            .retain(|id, _| self.bento.shortcuts.iter().any(|sc| &sc.id == id));
        self.shakes
            .retain(|id, _| self.bento.shortcuts.iter().any(|sc| &sc.id == id));
        self.refresh_backdrop(screen_w, screen_h, scale, false);
    }

    pub fn refresh_backdrop(&mut self, screen_w: u32, screen_h: u32, scale: f32, force: bool) {
        let style = self.style();
        if !style.glass {
            return;
        }
        let scale = if scale > 0.0 { scale } else { 1.0 };
        let phys_w = ((self.bento.width as f32) * scale).round().max(64.0) as u32;
        let phys_h = ((self.bento.height as f32) * scale).round().max(64.0) as u32;
        let key = (
            self.bento.x,
            self.bento.y,
            phys_w,
            phys_h,
            style.glass,
            style.glass_frost,
            style.theme.is_dark(),
        );
        if !force && self.backdrop_key == Some(key) {
            return;
        }
        if let Some(dark) = self.headless_backdrop_dark {
            self.backdrop_key = Some(key);
            let (cw, ch, rgba) =
                crate::wallpaper::crop_studio_backdrop(phys_w, phys_h, style.glass_frost, dark);
            self.backdrop.set(cw, ch, rgba);
            return;
        }
        if let Some((cw, ch, rgba)) = crate::wallpaper::try_crop_blurred_backdrop_cached(
            self.bento.x,
            self.bento.y,
            phys_w,
            phys_h,
            screen_w,
            screen_h,
            style.glass_frost,
        ) {
            self.backdrop_key = Some(key);
            self.backdrop.set(cw, ch, rgba);
        } else {
            // Cold cache: show instant desktop-color fallback and decode wallpaper off the UI thread.
            if self.backdrop_key.is_none() {
                let (fw, fh, rgba) = crate::wallpaper::solid_fallback_backdrop();
                self.backdrop.set(fw, fh, rgba);
            }
            if let Some(h) = hub() {
                h.request_wallpaper_load(screen_w, screen_h, false);
            }
        }
    }

    pub fn set_notice(&mut self, error: bool, text: String, tx: &mut Tx) {
        self.notice = Some((error, text, None));
        tx.wake_after(Duration::from_millis(50));
    }

    fn cooldown_visual(&self, shortcut_id: &str) -> Option<CooldownVisual> {
        if let Some(&vis) = self.preview_cooldowns.get(shortcut_id) {
            return Some(vis);
        }
        let &(started_opt, dur) = self.cooldowns.get(shortcut_id)?;
        if dur <= 0.0 {
            return None;
        }
        let elapsed = started_opt.map_or(0.0, |st| (self.clock - st).max(0.0));
        let rem = (dur - elapsed).max(0.0);
        if rem <= 0.0 {
            return None;
        }
        Some(CooldownVisual {
            remaining_frac: (rem / dur) as f32,
            remaining_secs: rem.ceil().max(1.0) as u32,
            spin_rad: ((elapsed * 1.15) as f32 * TAU) % TAU,
        })
    }

    fn shake_offset_x(&self, shortcut_id: &str) -> f32 {
        if let Some(&ox) = self.preview_shakes.get(shortcut_id) {
            return ox;
        }
        let Some(&started_opt) = self.shakes.get(shortcut_id) else {
            return 0.0;
        };
        let elapsed = started_opt.map_or(0.0, |st| (self.clock - st).max(0.0));
        cooldown_shake_offset_x(elapsed)
    }

    fn morph_transform(&self) -> (f32, f32, f32) {
        let Some(started_opt) = self.enter_anim else {
            return (1.0, 0.0, 1.0);
        };
        let elapsed = started_opt.map_or(0.0, |st| (self.clock - st).max(0.0));
        let p = emil_ease_out((elapsed / MORPH_DURATION_SECS) as f32);
        let scale = 0.88 + 0.12 * p;
        let offset_y = 12.0 * (1.0 - p);
        let opacity = ((elapsed / 0.22) as f32).clamp(0.0, 1.0);
        (scale, offset_y, opacity)
    }

    fn filtered_shortcuts(&self) -> Vec<(usize, &ShortcutEntry)> {
        let q = self.search.text.trim().to_ascii_lowercase();
        self.bento
            .shortcuts
            .iter()
            .enumerate()
            .filter(|(_, sc)| q.is_empty() || sc.title.to_ascii_lowercase().contains(&q))
            .collect()
    }
}

fn bento_poll(s: &mut BentoState, t: f64, tx: &mut Tx) -> bool {
    s.clock = t;
    let mut changed = false;
    let mut need_frame_tick = false;

    // 1. 340 ms entrance animation on `bento-temp`.
    if let Some(started_opt) = &mut s.enter_anim {
        match *started_opt {
            None => {
                *started_opt = Some(t);
                changed = true;
                need_frame_tick = true;
            }
            Some(at) if t - at >= MORPH_DURATION_SECS => {
                s.enter_anim = None;
                changed = true;
            }
            Some(_) => {
                changed = true;
                need_frame_tick = true;
            }
        }
    }

    // 2. 320 ms damped horizontal shake on cooldown re-click.
    if !s.shakes.is_empty() {
        let mut finished = Vec::new();
        for (id, started_opt) in &mut s.shakes {
            match *started_opt {
                None => {
                    *started_opt = Some(t);
                    changed = true;
                    need_frame_tick = true;
                }
                Some(at) if t - at >= SHAKE_DURATION_SECS => {
                    finished.push(id.clone());
                    changed = true;
                }
                Some(_) => {
                    changed = true;
                    need_frame_tick = true;
                }
            }
        }
        for id in finished {
            s.shakes.remove(&id);
        }
    }

    // 3. Features A & D: per-shortcut cooldown timer + inline circular progress ring.
    if !s.cooldowns.is_empty() {
        let mut finished = Vec::new();
        for (id, (started_opt, dur)) in &mut s.cooldowns {
            match *started_opt {
                None => {
                    *started_opt = Some(t);
                    changed = true;
                    need_frame_tick = true;
                }
                Some(at) if t - at >= *dur => {
                    finished.push(id.clone());
                    changed = true;
                }
                Some(_) => {
                    changed = true;
                    need_frame_tick = true;
                }
            }
        }
        for id in finished {
            s.cooldowns.remove(&id);
        }
    }

    // 4. Notice auto-dismiss (single wake at exact deadline, zero 60 FPS polling).
    if let Some((_, _, since)) = &mut s.notice {
        match *since {
            None => {
                *since = Some(t);
                tx.wake_after(Duration::from_secs(4));
            }
            Some(at) if t - at >= 4.0 => {
                s.notice = None;
                changed = true;
            }
            Some(at) => {
                tx.wake_after(Duration::from_secs_f64((4.0 - (t - at)).max(0.05)));
            }
        }
    }

    if need_frame_tick {
        tx.wake_after(Duration::from_millis(16));
    }
    changed
}

fn bento_on_key(s: &mut BentoState, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    // Fallback Admin shortcut when window has keyboard focus (global Win32 RegisterHotKey handles unfocused!).
    let ctrl_shift_alt = ev.mods.ctrl && ev.mods.shift && ev.mods.alt;
    if ctrl_shift_alt && matches!(&ev.key, Key::Text(c) if c.eq_ignore_ascii_case("d")) {
        if let Some(h) = hub() {
            h.toggle_admin_from_hotkey();
        }
        return true;
    }
    if ev.key == Key::Escape {
        if s.confirm_remove.is_some() {
            s.confirm_remove = None;
            return true;
        }
        if !s.search.text.is_empty() {
            s.search.replace_text("");
            return true;
        }
        if s.selected_id.is_some() {
            s.selected_id = None;
            return true;
        }
    }
    false
}

/// Enforces per-shortcut launch cooldown, triggers damped shake on re-click during
/// cooldown (when `cooldown_shake` is enabled), and starts the inline icon progress ring.
pub(crate) fn trigger_launch(s: &mut BentoState, entry: ShortcutEntry, tx: &mut Tx) {
    if let Some(&(started_opt, dur)) = s.cooldowns.get(&entry.id) {
        let elapsed = started_opt.map_or(0.0, |st| (s.clock - st).max(0.0));
        if elapsed < dur {
            if s.universal.cooldown_shake {
                s.shakes.insert(entry.id.clone(), None);
                tx.wake_after(Duration::from_millis(16));
            }
            return;
        }
    }
    let cd = s.universal.launch_cooldown_secs;
    if cd > 0 {
        s.cooldowns.insert(entry.id.clone(), (None, f64::from(cd)));
        tx.wake_after(Duration::from_millis(16));
    }
    if let Some(h) = hub() {
        h.launch_shortcut(s.slot, s.is_temp, entry);
    }
}

fn drag_move_handler(s: &mut BentoState, drag: &mut Drag, _tx: &mut Tx) {
    if !s.admin_unlocked || s.is_temp {
        return;
    }
    let cursor = drag.screen_point().or_else(cursor_fallback);
    let win_opt = hub().and_then(|h| h.bento_window(s.slot));
    let scale = win_opt.as_ref().map(hub::window_scale).unwrap_or(1.0);
    let grid = s.universal.snap_grid_px;
    match drag.phase {
        Phase::Down => {
            if let Some(pt) = cursor {
                s.drag_move = Some(DragSession {
                    start_cursor: pt,
                    start_x: s.bento.x,
                    start_y: s.bento.y,
                    start_w: s.bento.width,
                    start_h: s.bento.height,
                });
            }
        }
        Phase::Move => {
            if let (Some(sess), Some(pt)) = (s.drag_move, cursor) {
                let dx = pt.0 - sess.start_cursor.0;
                let dy = pt.1 - sess.start_cursor.1;
                let work = hub::work_area();
                let phys_w = (sess.start_w as f32 * scale).round() as u32;
                let phys_h = (sess.start_h as f32 * scale).round() as u32;
                let snapped = snap_and_clamp_rect(
                    BentoRect::new(sess.start_x + dx, sess.start_y + dy, phys_w, phys_h),
                    work,
                    grid,
                );
                s.bento.x = snapped.x;
                s.bento.y = snapped.y;
                if let Some(w) = &win_opt {
                    hub::apply_native_geometry(w, &s.bento);
                }
                let (sw, sh) = hub::screen_size();
                s.refresh_backdrop(sw, sh, scale, false);
            }
        }
        Phase::Up => {
            if let Some(sess) = s.drag_move.take() {
                if drag.cancelled() {
                    s.bento.x = sess.start_x;
                    s.bento.y = sess.start_y;
                    if let Some(w) = &win_opt {
                        hub::apply_native_geometry(w, &s.bento);
                    }
                    let (sw, sh) = hub::screen_size();
                    s.refresh_backdrop(sw, sh, scale, false);
                } else if let Some(h) = hub() {
                    h.commit_bento_geometry(
                        s.slot,
                        BentoRect::new(s.bento.x, s.bento.y, s.bento.width, s.bento.height),
                    );
                }
            }
        }
    }
}

fn drag_resize_handler(s: &mut BentoState, drag: &mut Drag, _tx: &mut Tx) {
    if !s.admin_unlocked || s.is_temp {
        return;
    }
    let cursor = drag.screen_point().or_else(cursor_fallback);
    let win_opt = hub().and_then(|h| h.bento_window(s.slot));
    let scale = win_opt.as_ref().map(hub::window_scale).unwrap_or(1.0);
    let grid = s.universal.snap_grid_px;
    match drag.phase {
        Phase::Down => {
            if let Some(pt) = cursor {
                s.drag_resize = Some(DragSession {
                    start_cursor: pt,
                    start_x: s.bento.x,
                    start_y: s.bento.y,
                    start_w: s.bento.width,
                    start_h: s.bento.height,
                });
            }
        }
        Phase::Move => {
            if let (Some(sess), Some(pt)) = (s.drag_resize, cursor) {
                let dx_log = ((pt.0 - sess.start_cursor.0) as f32 / scale).round() as i32;
                let dy_log = ((pt.1 - sess.start_cursor.1) as f32 / scale).round() as i32;
                let work = hub::work_area();
                let max_log_w = (((work.2 - sess.start_x).max(MIN_BENTO_W as i32) as f32) / scale)
                    .floor() as u32;
                let max_log_h = (((work.3 - sess.start_y).max(MIN_BENTO_H as i32) as f32) / scale)
                    .floor() as u32;
                let raw_w = (sess.start_w as i32 + dx_log).max(MIN_BENTO_W as i32) as u32;
                let raw_h = (sess.start_h as i32 + dy_log).max(MIN_BENTO_H as i32) as u32;
                let nw = snap_u32(
                    raw_w,
                    grid,
                    MIN_BENTO_W,
                    max_log_w.clamp(MIN_BENTO_W, MAX_BENTO_W),
                );
                let nh = snap_u32(
                    raw_h,
                    grid,
                    MIN_BENTO_H,
                    max_log_h.clamp(MIN_BENTO_H, MAX_BENTO_H),
                );
                s.bento.x = sess.start_x;
                s.bento.y = sess.start_y;
                s.bento.width = nw;
                s.bento.height = nh;
                if let Some(w) = &win_opt {
                    hub::apply_native_geometry(w, &s.bento);
                }
                let (sw, sh) = hub::screen_size();
                s.refresh_backdrop(sw, sh, scale, false);
            }
        }
        Phase::Up => {
            if let Some(sess) = s.drag_resize.take() {
                if drag.cancelled() {
                    s.bento.width = sess.start_w;
                    s.bento.height = sess.start_h;
                    if let Some(w) = &win_opt {
                        hub::apply_native_geometry(w, &s.bento);
                    }
                    let (sw, sh) = hub::screen_size();
                    s.refresh_backdrop(sw, sh, scale, false);
                } else if let Some(h) = hub() {
                    h.commit_bento_geometry(
                        s.slot,
                        BentoRect::new(s.bento.x, s.bento.y, s.bento.width, s.bento.height),
                    );
                }
            }
        }
    }
}

fn cursor_fallback() -> Option<(i32, i32)> {
    #[cfg(windows)]
    {
        crate::win::cursor_pos()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn bento_view(s: &BentoState, _: &mut Cx<BentoState>) -> El {
    let style = s.style();
    let t = Palette::from_style(style);

    if !s.active {
        return el().w_full().h_full();
    }

    let count = s.bento.shortcuts.len();
    let count_text = if count == 1 {
        "1 shortcut".to_owned()
    } else {
        format!("{count} shortcuts")
    };
    let compact_toolbar = s.bento.width < 600;

    // Header bar (draggable in Admin Mode for permanent Bentos)
    let mut title_group = row().gap(8.0).center_y().shrink().min_w(0.0);
    if s.admin_unlocked && !s.is_temp {
        title_group = title_group
            .cursor(Cursor::Grab)
            .child(icon(&icons::GRIP, 15.0).color(t.muted_foreground));
    }
    let narrow_admin = s.admin_unlocked && !s.is_temp && s.bento.width < 440;
    title_group = title_group.child(
        text(s.bento.title.clone())
            .key("bento-title")
            .font(ty::TITLE)
            .color(t.foreground)
            .truncate(),
    );
    if s.is_temp {
        title_group = title_group.child(badge(&t, "New · This session", true));
    } else {
        if !narrow_admin {
            title_group = title_group.child(
                el().key("shortcut-count")
                    .h(22.0)
                    .px(8.0)
                    .radius(R_SM)
                    .fill(t.muted.alpha(if style.glass { 0.72 } else { 1.0 }))
                    .border(1.0, t.border)
                    .center()
                    .child(text(count_text).font(ty::MONO_SM).color(t.muted_foreground)),
            );
        }
        if s.admin_unlocked && !narrow_admin {
            title_group = title_group.child(badge(&t, "Admin", true));
        }
    }

    let mut controls = row().gap(6.0).center_y();
    if s.is_temp {
        if s.admin_unlocked {
            controls = controls.child(
                DpButton::new("Dismiss")
                    .key("temp-dismiss-all")
                    .tooltip("Dismiss temporary Bento for this session")
                    .icon(&icons::CLOSE)
                    .variant(BtnVariant::Outline)
                    .size(BtnSize::Sm)
                    .on_press(|_: &mut BentoState| {
                        if let Some(h) = hub() {
                            h.send(UiMsg::DismissAllTempShortcuts { protocol: VERSION });
                        }
                    })
                    .build(&t),
            );
        }
    } else {
        if count > 0 && !s.admin_unlocked && s.bento.width >= 440 {
            controls = controls.child(
                DpInput::new(
                    "bento-search",
                    |st: &BentoState| &st.search,
                    |st| &mut st.search,
                )
                .label("Filter shortcuts")
                .placeholder("Search")
                .icon(&icons::SEARCH)
                .compact()
                .width(156.0)
                .build(&t, s),
            );
        }

        if s.admin_unlocked {
            let bento_id_add = s.bento.id.clone();
            let add_btn = if compact_toolbar {
                DpButton::new("Add file")
                    .key("add-file-btn")
                    .tooltip("Add shortcut or app")
                    .icon(&icons::FILE_PLUS)
                    .variant(BtnVariant::Outline)
                    .size(BtnSize::IconSm)
                    .on_press(move |_: &mut BentoState| {
                        if let Some(h) = hub() {
                            h.pick_and_import(bento_id_add.clone());
                        }
                    })
                    .build(&t)
            } else {
                DpButton::new("Add file")
                    .key("add-file-btn")
                    .icon(&icons::FILE_PLUS)
                    .variant(BtnVariant::Outline)
                    .size(BtnSize::Sm)
                    .on_press(move |_: &mut BentoState| {
                        if let Some(h) = hub() {
                            h.pick_and_import(bento_id_add.clone());
                        }
                    })
                    .build(&t)
            };

            let new_bento_btn = if compact_toolbar {
                DpButton::new("New Bento")
                    .key("new-bento-btn")
                    .tooltip("Create a new Bento")
                    .icon(&icons::PLUS)
                    .variant(BtnVariant::Outline)
                    .size(BtnSize::IconSm)
                    .disabled(s.total_bentos >= MAX_BENTOS)
                    .on_press(|_: &mut BentoState| {
                        if let Some(h) = hub() {
                            h.create_new_bento();
                        }
                    })
                    .build(&t)
            } else {
                DpButton::new("New Bento")
                    .key("new-bento-btn")
                    .icon(&icons::PLUS)
                    .variant(BtnVariant::Outline)
                    .size(BtnSize::Sm)
                    .disabled(s.total_bentos >= MAX_BENTOS)
                    .on_press(|_: &mut BentoState| {
                        if let Some(h) = hub() {
                            h.create_new_bento();
                        }
                    })
                    .build(&t)
            };

            let hide_now = s.universal.hide_desktop_icons;
            let icons_tip = if hide_now {
                "Show Windows desktop icons"
            } else {
                "Hide Windows desktop icons"
            };
            let toggle_icons_btn = DpButton::new(icons_tip)
                .key("toggle-icons-btn")
                .tooltip(icons_tip)
                .icon(if hide_now {
                    &icons::EYE_OFF
                } else {
                    &icons::EYE
                })
                .variant(BtnVariant::Outline)
                .size(BtnSize::IconSm)
                .on_press(move |_: &mut BentoState| {
                    if let Some(h) = hub() {
                        h.send(UiMsg::ToggleDesktopIcons {
                            protocol: VERSION,
                            hide: !hide_now,
                        });
                    }
                })
                .build(&t);

            let clean_btn = DpButton::new("Clean Desktop shortcuts")
                .key("clean-desktop-btn")
                .tooltip("Clean Desktop .lnk and .url shortcuts")
                .icon(&icons::BROOM)
                .variant(BtnVariant::Outline)
                .size(BtnSize::IconSm)
                .on_press(|_: &mut BentoState| {
                    if let Some(h) = hub() {
                        h.open_clean_desktop();
                    }
                })
                .build(&t);

            let bento_id_cfg = s.bento.id.clone();
            let settings_btn = DpButton::new("Settings")
                .key("settings-btn")
                .tooltip("Settings (Universal and This Bento)")
                .icon(&icons::SETTINGS)
                .variant(BtnVariant::Outline)
                .size(BtnSize::IconSm)
                .on_press(move |_: &mut BentoState| {
                    if let Some(h) = hub() {
                        h.open_settings(bento_id_cfg.clone(), SettingsTab::ThisBento);
                    }
                })
                .build(&t);

            let lock_btn = DpButton::new("Lock")
                .key("lock-btn")
                .tooltip("Lock back to Customer Mode")
                .icon(&icons::LOCK)
                .variant(BtnVariant::Primary)
                .size(BtnSize::Sm)
                .on_press(|_: &mut BentoState| {
                    if let Some(h) = hub() {
                        h.send(UiMsg::LockAdmin { protocol: VERSION });
                    }
                })
                .build(&t);

            controls = controls
                .child(add_btn)
                .child(new_bento_btn)
                .child(toggle_icons_btn)
                .child(clean_btn)
                .child(settings_btn)
                .child(lock_btn);
        } else {
            let unlock_btn = DpButton::new("Unlock Admin Mode")
                .key("lock-btn")
                .tooltip("Unlock Admin Mode (Ctrl+Shift+Alt+D)")
                .icon(&icons::LOCK)
                .variant(BtnVariant::Ghost)
                .size(BtnSize::IconSm)
                .on_press(|_: &mut BentoState| {
                    if let Some(h) = hub() {
                        h.open_pin_modal();
                    }
                })
                .build(&t);
            controls = controls.child(unlock_btn);
        }
    }

    let mut header = row()
        .key("bento-header")
        .w_full()
        .h(34.0)
        .gap(10.0)
        .center_y()
        .child(title_group)
        .child(spacer())
        .child(controls);
    if s.admin_unlocked && !s.is_temp {
        header = header.on_drag(drag_move_handler);
    }

    // Tile grid inside an inner scroll container (never `.scroll(...)` directly on a padded card).
    let filtered = s.filtered_shortcuts();
    let grid_body = if filtered.is_empty() {
        empty_state(&t, s)
    } else {
        let mut wrap_grid = row()
            .key("tile-grid")
            .w_full()
            .flex_wrap()
            .gap(10.0)
            .instant_changes();
        for (_, entry) in &filtered {
            wrap_grid = wrap_grid.child(shortcut_tile(&t, style, s, entry));
        }
        col()
            .key("tile-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(wrap_grid)
    };

    let mut content = col()
        .key("bento-content")
        .w_full()
        .h_full()
        .padding(16.0)
        .gap(12.0)
        .child(header)
        .child(grid_body);

    // Admin Mode selected-tile action bar (permanent Bentos vs temporary Bento)
    if s.admin_unlocked
        && let Some(sel_id) = &s.selected_id
        && let Some((pos, sel_entry)) = s
            .bento
            .shortcuts
            .iter()
            .enumerate()
            .find(|(_, sc)| &sc.id == sel_id)
    {
        if s.is_temp {
            content = content.child(temp_selected_tile_bar(&t, sel_entry, &s.permanent_bentos));
        } else {
            content = content.child(selected_tile_bar(
                &t,
                &s.bento.id,
                sel_entry,
                pos,
                s.bento.shortcuts.len(),
            ));
        }
    }

    // Brief status / error toast banner
    if let Some((is_err, msg, _)) = &s.notice {
        content = content.child(
            row()
                .key("bento-notice")
                .w_full()
                .px(12.0)
                .py(7.0)
                .radius(R_MD)
                .fill(if *is_err {
                    t.destructive_bg
                } else {
                    t.secondary
                })
                .border(
                    1.0,
                    if *is_err {
                        t.destructive.alpha(0.32)
                    } else {
                        t.border
                    },
                )
                .child(
                    text(msg.clone())
                        .font(ty::XS)
                        .color(if *is_err { t.destructive } else { t.foreground })
                        .truncate(),
                ),
        );
    }

    // Outer rounded Bento card (Frosted Glass via 1/4-res CPU blur vs Solid Surface — ZERO GPU backdrop_blur!)
    let card_border = if s.drop_hover || s.admin_unlocked || s.is_temp {
        t.primary_highlight
            .alpha(if s.drop_hover { 0.95 } else { 0.60 })
    } else {
        t.border
    };
    let border_w = if s.drop_hover { 2.0 } else { 1.0 };

    let mut card = el()
        .key("bento-card")
        .w_full()
        .h_full()
        .radius(R_XL)
        .continuous_corners()
        .clip_rounded(R_XL)
        .box_shadow(t.shadow_bento());

    if style.glass {
        // Layer 0: tiny 1/4-resolution CPU pre-blurred desktop wallpaper slice (0 GPU blur pyramids!)
        card = card.child(
            el().key("glass-wallpaper")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(&s.backdrop, SurfaceFit::Fill)
                .a11y_hidden(),
        );
        // Layer 1: smoked Dark/Light frosted tint + crisp outer specular rim
        card = card.child(
            el().key("glass-frost")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .radius(R_XL)
                .continuous_corners()
                .fill(t.glass_tint)
                .border(border_w, card_border)
                .a11y_hidden(),
        );
    } else {
        card = card.fill(t.card).border(border_w, card_border);
    }

    card = card.child(content);

    // Admin Mode bottom-right resize grip (permanent Bentos only)
    if s.admin_unlocked && !s.is_temp {
        let grip_x = (s.bento.width as f32 - 26.0).max(0.0);
        let grip_y = (s.bento.height as f32 - 26.0).max(0.0);
        card = card.child(
            el().key("resize-grip")
                .role("button")
                .label("Resize Bento")
                .help("Drag to resize Bento")
                .absolute(grip_x, grip_y)
                .size(22.0, 22.0)
                .radius(R_SM)
                .cursor(Cursor::Move)
                .hover(t.hover)
                .center()
                .child(icon(&icons::RESIZE_CORNER, 13.0).color(t.muted_foreground))
                .on_drag(drag_resize_handler),
        );
    }

    // Admin Mode drag-and-drop overlay (permanent Bentos only — NO GPU backdrop_blur!)
    if s.admin_unlocked && !s.is_temp {
        let bento_id_drop = s.bento.id.clone();
        card = card
            .accepts_extensions(&["lnk", "exe", "url"])
            .on_drop_hover(|st: &mut BentoState, over, _| {
                if st.admin_unlocked {
                    st.drop_hover = over;
                }
            })
            .on_drop_files(move |st: &mut BentoState, files, _| {
                st.drop_hover = false;
                if st.admin_unlocked
                    && let Some(h) = hub()
                {
                    h.import_paths(bento_id_drop.clone(), files.to_vec());
                }
            });
    }

    if s.drop_hover && s.admin_unlocked && !s.is_temp {
        card = card.child(
            col()
                .key("drop-overlay")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .radius(R_XL)
                .clip_rounded(R_XL)
                .fill(t.card.alpha(if t.dark { 0.88 } else { 0.92 }))
                .border(2.0, t.primary_highlight)
                .center()
                .gap(10.0)
                .child(
                    el().size(52.0, 52.0)
                        .radius(26.0)
                        .fill(t.primary)
                        .center()
                        .child(icon(&icons::UPLOAD, 24.0).color(t.primary_foreground)),
                )
                .child(
                    text("Drop shortcuts to pin")
                        .font(ty::H2)
                        .color(t.foreground),
                )
                .child(
                    text("Supports .lnk, .exe, and .url files with automatic icon sizing")
                        .font(ty::SM)
                        .color(t.muted_foreground),
                ),
        );
    }

    // Confirm removal modal
    if let Some((sc_id, sc_title)) = s.confirm_remove.clone() {
        let bento_id_rm = s.bento.id.clone();
        card = card.child(confirm_overlay(
            &t,
            "remove-shortcut",
            "Remove pinned shortcut",
            format!(
                "Remove \"{sc_title}\" from {}? The original application is not deleted.",
                s.bento.title
            ),
            "Remove",
            true,
            |st: &mut BentoState| st.confirm_remove = None,
            move |st: &mut BentoState| {
                st.confirm_remove = None;
                st.selected_id = None;
                if let Some(h) = hub() {
                    h.send(UiMsg::RemoveShortcut {
                        protocol: VERSION,
                        bento_id: bento_id_rm.clone(),
                        shortcut_id: sc_id.clone(),
                    });
                }
            },
        ));
    }

    // Temporary Bento entrance transform (only applied while animating; zero cost at rest)
    let (m_scale, m_offset_y, m_opacity) = s.morph_transform();
    if s.enter_anim.is_some() {
        card = card
            .scale(m_scale)
            .scale_motion(Spring::NONE)
            .offset(0.0, m_offset_y)
            .offset_motion(Spring::NONE);
        if m_opacity < 0.999 {
            card = card.dim(m_opacity);
        }
    }

    // Outer transparent frame with 20pt shadow margin so soft shadows never clip.
    el().key("bento-root")
        .w_full()
        .h_full()
        .padding(SHADOW_PAD)
        .child(card)
}

/// Builds a circular progress ring + rotating highlight dot via `rune::Shape`.
fn progress_ring_shape(
    diameter: f32,
    stroke: f32,
    remaining_frac: f32,
    spin_rad: f32,
    accent: Color,
) -> Shape {
    let mut shape = Shape::new();
    let cx = diameter * 0.5;
    let cy = diameter * 0.5;
    let r = (diameter * 0.5 - stroke * 0.75).max(4.0);
    let track = oklcha(1.0, 0.0, 0.0, 0.24);

    // Full subtle background track (32 segments)
    let segs = 32usize;
    for i in 0..segs {
        let a0 = -FRAC_PI_2 + (i as f32 / segs as f32) * TAU;
        let a1 = -FRAC_PI_2 + ((i + 1) as f32 / segs as f32) * TAU;
        shape = shape.line(
            [cx + r * a0.cos(), cy + r * a0.sin()],
            [cx + r * a1.cos(), cy + r * a1.sin()],
            stroke,
            LineCap::Butt,
            track,
        );
    }

    // Active draining progress arc in Bento accent color
    let frac = remaining_frac.clamp(0.04, 1.0);
    let arc_segs = ((segs as f32 * frac).ceil() as usize).max(2);
    let total_sweep = frac * TAU;
    for i in 0..arc_segs {
        let a0 = -FRAC_PI_2 + (i as f32 / arc_segs as f32) * total_sweep;
        let a1 = -FRAC_PI_2 + ((i + 1) as f32 / arc_segs as f32) * total_sweep;
        let cap = if i == 0 || i + 1 == arc_segs {
            LineCap::Round
        } else {
            LineCap::Butt
        };
        shape = shape.line(
            [cx + r * a0.cos(), cy + r * a0.sin()],
            [cx + r * a1.cos(), cy + r * a1.sin()],
            stroke,
            cap,
            accent,
        );
    }

    // Subtle live spinner glint orbiting the ring so cooldown feels unmistakably active
    let g0 = -FRAC_PI_2 + spin_rad;
    let g1 = g0 + 0.34;
    shape = shape.line(
        [cx + r * g0.cos(), cy + r * g0.sin()],
        [cx + r * g1.cos(), cy + r * g1.sin()],
        stroke * 1.15,
        LineCap::Round,
        oklcha(0.99, 0.0, 0.0, 0.88),
    );
    shape
}

fn shortcut_tile(t: &Palette, style: BentoStyle, s: &BentoState, entry: &ShortcutEntry) -> El {
    let icon_px = style.icon_size as f32;
    let tile_w = (icon_px + 46.0).clamp(88.0, 148.0);
    let selected = s.admin_unlocked && s.selected_id.as_deref() == Some(entry.id.as_str());
    let cooldown = s.cooldown_visual(&entry.id);
    let shake_x = s.shake_offset_x(&entry.id);

    // Uniform square icon slot: every icon renders inside the exact same `icon_px x icon_px` box.
    let base_icon = if let Some(icon_file) = &entry.icon_file
        && let Some(px) = s.icons.get(icon_file)
    {
        el().size(icon_px, icon_px)
            .radius(R_SM)
            .clip_rounded(R_SM)
            .pixels_fit(px, SurfaceFit::Fit)
    } else {
        el().size(icon_px, icon_px)
            .radius(R_MD)
            .fill(t.secondary)
            .border(1.0, t.border)
            .center()
            .child(
                icon(&icons::APP_WINDOW, (icon_px * 0.5).clamp(18.0, 40.0))
                    .color(t.muted_foreground),
            )
    };

    // Inline icon loading ring + tabular countdown clipped inside the icon box
    let icon_box = if let Some(cd) = cooldown {
        let ring_d = (icon_px * 0.74).clamp(22.0, 64.0);
        let stroke = (icon_px * 0.068).clamp(2.2, 4.0);
        let ring = canvas(progress_ring_shape(
            ring_d,
            stroke,
            cd.remaining_frac,
            cd.spin_rad,
            t.primary_highlight,
        ))
        .key(format!("cd-ring-{}", entry.id))
        .size(ring_d, ring_d)
        .a11y_hidden();

        let icon_r = (icon_px * 0.22).clamp(8.0, 16.0);
        let mut overlay = el()
            .key(format!("cd-overlay-{}", entry.id))
            .absolute(0.0, 0.0)
            .size(icon_px, icon_px)
            .radius(icon_r)
            .fill(oklcha(0.0, 0.0, 0.0, 0.68))
            .center()
            .child(ring);

        if icon_px >= 44.0 {
            let count_font = rune::tok::TextStyle::new((icon_px * 0.21).clamp(10.0, 15.0), 600.0)
                .family(rune::tok::Family::Mono)
                .lh((icon_px * 0.24).clamp(12.0, 18.0))
                .features("'tnum' 1");
            overlay = overlay.child(
                el().absolute(0.0, 0.0)
                    .size(icon_px, icon_px)
                    .center()
                    .child(
                        text(format!("{}s", cd.remaining_secs))
                            .key(format!("cd-secs-{}", entry.id))
                            .font(count_font)
                            .color(oklch(0.985, 0.0, 0.0)),
                    ),
            );
        }

        el().size(icon_px, icon_px)
            .radius(icon_r)
            .clip_rounded(icon_r)
            .child(base_icon)
            .child(overlay)
    } else {
        base_icon
    };

    let fill = if selected {
        t.primary_highlight.alpha(if t.dark { 0.16 } else { 0.14 })
    } else {
        t.tile_idle(style.glass)
    };
    let border = if selected {
        t.primary_highlight
    } else {
        Color::TRANSPARENT
    };

    let id_press = entry.id.clone();
    let entry_single = entry.clone();
    let entry_double = entry.clone();
    let click_mode = s.universal.click_mode;
    let admin = s.admin_unlocked;

    let mut tile = col()
        .key(format!("tile-{}", entry.id))
        .role("button")
        .label(entry.title.clone())
        .help(entry.title.clone())
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w(tile_w)
        .px(8.0)
        .py(10.0)
        .gap(8.0)
        .radius(R_LG)
        .continuous_corners()
        .fill(fill)
        .border(if selected { 1.5 } else { 1.0 }, border)
        .hover(t.tile_hover(style.glass))
        .press(t.pressed)
        .press_scale(0.97)
        .token_motion(rune::tok::motion::SNAPPY)
        .items_center()
        .child(icon_box)
        .child(
            text(entry.title.clone())
                .w_full()
                .font(ty::TILE)
                .color(t.foreground)
                .align(rune::Align::Center)
                .truncate(),
        );

    if shake_x.abs() > 0.01 {
        tile = tile
            .offset(shake_x, 0.0)
            .offset_motion(Spring::NONE)
            .motion_intent(MotionIntent::JIGGLE);
    }

    if admin {
        let id_rc = entry.id.clone();
        tile = tile
            .on_press(move |st: &mut BentoState| {
                st.selected_id = Some(id_press.clone());
            })
            .on_secondary_press(move |st: &mut BentoState, _, _| {
                st.selected_id = Some(id_rc.clone());
            })
            .on_double_press_tx(move |st: &mut BentoState, tx: &mut Tx| {
                trigger_launch(st, entry_double.clone(), tx);
            });
    } else {
        match click_mode {
            ClickMode::Single => {
                tile = tile.on_press_tx(move |st: &mut BentoState, tx: &mut Tx| {
                    trigger_launch(st, entry_single.clone(), tx);
                });
            }
            ClickMode::Double => {
                tile = tile.on_double_press_tx(move |st: &mut BentoState, tx: &mut Tx| {
                    trigger_launch(st, entry_double.clone(), tx);
                });
            }
        }
    }
    tile
}

fn temp_selected_tile_bar(
    t: &Palette,
    entry: &ShortcutEntry,
    permanent_bentos: &[(String, String)],
) -> El {
    let mut bar = row()
        .key("temp-selected-bar")
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .radius(R_LG)
        .fill(t.secondary.alpha(0.92))
        .border(1.0, t.border)
        .center_y()
        .child(
            text(entry.title.clone())
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .font(ty::SM_MED)
                .color(t.foreground)
                .truncate(),
        );

    // Promote into the first permanent Bento (or up to 2 bentos inline so the bar never overflows).
    for (bid, btitle) in permanent_bentos.iter().take(2) {
        let temp_id = entry.id.clone();
        let src = PathBuf::from(&entry.target);
        let dest = bid.clone();
        bar = bar.child(
            DpButton::new(format!("Pin to {btitle}"))
                .key(format!("temp-pin-{bid}"))
                .icon(&icons::PIN)
                .variant(BtnVariant::Primary)
                .size(BtnSize::Xs)
                .on_press(move |st: &mut BentoState| {
                    st.selected_id = None;
                    if let Some(h) = hub() {
                        h.promote_temp_shortcut(temp_id.clone(), src.clone(), dest.clone());
                    }
                })
                .build(t),
        );
    }

    let dismiss_id = entry.id.clone();
    bar.child(
        DpButton::new("Dismiss")
            .key("temp-dismiss-one")
            .icon(&icons::CLOSE)
            .variant(BtnVariant::Outline)
            .size(BtnSize::Xs)
            .on_press(move |st: &mut BentoState| {
                st.selected_id = None;
                if let Some(h) = hub() {
                    h.send(UiMsg::DismissTempShortcut {
                        protocol: VERSION,
                        temp_id: dismiss_id.clone(),
                    });
                }
            })
            .build(t),
    )
}

fn selected_tile_bar(
    t: &Palette,
    bento_id: &str,
    entry: &ShortcutEntry,
    pos: usize,
    total: usize,
) -> El {
    let b_left = bento_id.to_owned();
    let sc_left = entry.id.clone();
    let b_right = bento_id.to_owned();
    let sc_right = entry.id.clone();
    let b_edit = bento_id.to_owned();
    let sc_edit = entry.clone();
    let sc_rm_id = entry.id.clone();
    let sc_rm_title = entry.title.clone();

    row()
        .key("selected-tile-bar")
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .radius(R_LG)
        .fill(t.secondary.alpha(0.92))
        .border(1.0, t.border)
        .center_y()
        .child(
            text(entry.title.clone())
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .font(ty::SM_MED)
                .color(t.foreground)
                .truncate(),
        )
        .child(
            DpButton::new("Move left")
                .key("tile-move-left")
                .tooltip("Move left")
                .icon(&icons::CHEVRON_LEFT)
                .variant(BtnVariant::Outline)
                .size(BtnSize::IconXs)
                .disabled(pos == 0)
                .on_press(move |_: &mut BentoState| {
                    if let Some(h) = hub() {
                        h.send(UiMsg::MoveShortcut {
                            protocol: VERSION,
                            bento_id: b_left.clone(),
                            shortcut_id: sc_left.clone(),
                            delta: -1,
                        });
                    }
                })
                .build(t),
        )
        .child(
            DpButton::new("Move right")
                .key("tile-move-right")
                .tooltip("Move right")
                .icon(&icons::CHEVRON_RIGHT)
                .variant(BtnVariant::Outline)
                .size(BtnSize::IconXs)
                .disabled(pos + 1 >= total)
                .on_press(move |_: &mut BentoState| {
                    if let Some(h) = hub() {
                        h.send(UiMsg::MoveShortcut {
                            protocol: VERSION,
                            bento_id: b_right.clone(),
                            shortcut_id: sc_right.clone(),
                            delta: 1,
                        });
                    }
                })
                .build(t),
        )
        .child(
            DpButton::new("Edit")
                .key("tile-edit")
                .icon(&icons::PENCIL)
                .variant(BtnVariant::Outline)
                .size(BtnSize::Xs)
                .on_press(move |_: &mut BentoState| {
                    if let Some(h) = hub() {
                        h.open_edit_shortcut(b_edit.clone(), sc_edit.clone());
                    }
                })
                .build(t),
        )
        .child(
            DpButton::new("Remove")
                .key("tile-remove")
                .icon(&icons::TRASH)
                .variant(BtnVariant::Destructive)
                .size(BtnSize::Xs)
                .on_press(move |st: &mut BentoState| {
                    st.confirm_remove = Some((sc_rm_id.clone(), sc_rm_title.clone()));
                })
                .build(t),
        )
}

fn empty_state(t: &Palette, s: &BentoState) -> El {
    let searching = !s.search.text.trim().is_empty();
    let (heading, sub) = if searching {
        (
            format!("No matches for \"{}\"", s.search.text.trim()),
            "Try another search term or press Esc to clear.".to_owned(),
        )
    } else if s.admin_unlocked {
        (
            "No shortcuts pinned yet".to_owned(),
            "Drag .lnk, .exe, or .url files onto this Bento, or click Add file.".to_owned(),
        )
    } else {
        (
            "No shortcuts pinned yet".to_owned(),
            "Click the lock icon or press Ctrl+Shift+Alt+D to unlock Admin Mode.".to_owned(),
        )
    };
    col()
        .key("empty-state")
        .w_full()
        .grow(1.0)
        .center()
        .gap(8.0)
        .padding(20.0)
        .child(
            el().size(44.0, 44.0)
                .radius(22.0)
                .fill(t.secondary)
                .border(1.0, t.border)
                .center()
                .child(icon(&icons::LAYOUT_GRID, 20.0).color(t.muted_foreground)),
        )
        .child(text(heading).font(ty::H2).color(t.foreground))
        .child(
            text(sub)
                .w_full()
                .max_w(380.0)
                .wrap()
                .align(rune::Align::Center)
                .font(ty::SM)
                .color(t.muted_foreground),
        )
}

// ---------- Headless `--snap` scenes for visual verification ----------

type Scenes = &'static [(&'static str, fn(&mut BentoState))];

const SCENES: Scenes = &[
    ("locked-dark", |s| {
        setup_demo_scene(s, ThemeMode::Dark, true, false, false, false);
    }),
    ("locked-light", |s| {
        setup_demo_scene(s, ThemeMode::Light, true, false, false, false);
    }),
    ("locked-solid", |s| {
        setup_demo_scene(s, ThemeMode::Dark, false, false, false, false);
    }),
    ("admin-dark", |s| {
        setup_demo_scene(s, ThemeMode::Dark, true, true, false, false);
        s.selected_id = Some("sc-valorant".into());
    }),
    ("drop-hover", |s| {
        setup_demo_scene(s, ThemeMode::Dark, true, true, true, false);
    }),
    ("empty", |s| {
        setup_demo_scene(s, ThemeMode::Dark, true, true, false, false);
        s.bento.shortcuts.clear();
        s.selected_id = None;
    }),
    ("worst", |s| {
        setup_demo_scene(s, ThemeMode::Dark, true, false, false, true);
    }),
    ("launching", |s| {
        setup_demo_scene(s, ThemeMode::Dark, true, false, false, false);
        s.preview_cooldowns.insert(
            "sc-valorant".into(),
            CooldownVisual {
                remaining_frac: 0.68,
                remaining_secs: 7,
                spin_rad: 1.1,
            },
        );
        s.preview_cooldowns.insert(
            "sc-cs2".into(),
            CooldownVisual {
                remaining_frac: 0.32,
                remaining_secs: 3,
                spin_rad: 3.8,
            },
        );
        s.preview_shakes.insert("sc-cs2".into(), 4.5);
    }),
    ("temp-popup", |s| {
        setup_demo_scene(s, ThemeMode::Dark, true, true, false, false);
        s.is_temp = true;
        s.bento.id = "bento-temp".into();
        s.bento.title = "Newly Installed".into();
        s.bento.width = 480;
        s.bento.height = 280;
        s.bento.shortcuts.truncate(3);
        s.bento.shortcuts[0].title = "Apex Legends".into();
        s.bento.shortcuts[1].title = "Genshin Impact".into();
        s.bento.shortcuts[2].title = "Roblox Player".into();
        s.selected_id = Some(s.bento.shortcuts[0].id.clone());
        s.permanent_bentos = vec![
            ("bento-0".into(), "Games".into()),
            ("bento-1".into(), "Apps".into()),
        ];
        s.refresh_backdrop(1920, 1080, 1.0, true);
    }),
];

fn setup_demo_scene(
    s: &mut BentoState,
    theme: ThemeMode,
    glass: bool,
    admin: bool,
    drop_hover: bool,
    worst: bool,
) {
    s.is_temp = false;
    s.active = true;
    s.has_pin = true;
    s.admin_unlocked = admin;
    s.drop_hover = drop_hover;
    s.preview_cooldowns.clear();
    s.preview_shakes.clear();
    s.enter_anim = None;
    s.headless_backdrop_dark = Some(theme.is_dark());
    s.universal = UniversalSettings {
        icon_size: 56,
        theme,
        accent: AccentColor::Amber,
        glass,
        glass_frost: GlassFrost::Medium,
        click_mode: ClickMode::Double,
        hide_desktop_icons: true,
        ..UniversalSettings::default()
    };
    s.bento = BentoConfig {
        id: "bento-0".into(),
        title: if worst {
            "BERNZ Gaming Hub — Main Tournament Launcher Bay 2026".into()
        } else {
            "Games".into()
        },
        x: 64,
        y: 64,
        width: 720,
        height: 480,
        use_universal: true,
        overrides: s.universal.style(),
        shortcuts: Vec::new(),
    };
    s.icons.clear();

    let catalog: &[(&str, &str, [u8; 3], [u8; 3])] = &[
        ("sc-valorant", "Valorant", [239, 68, 68], [255, 228, 230]),
        ("sc-cs2", "Counter-Strike 2", [245, 158, 11], [30, 41, 59]),
        ("sc-dota2", "Dota 2", [185, 28, 28], [254, 202, 202]),
        ("sc-lol", "League of Legends", [202, 138, 4], [15, 23, 42]),
        ("sc-steam", "Steam", [30, 58, 138], [219, 234, 254]),
        ("sc-discord", "Discord", [88, 101, 242], [238, 242, 255]),
        (
            "sc-chrome",
            "Google Chrome",
            [16, 185, 129],
            [236, 253, 245],
        ),
        ("sc-obs", "OBS Studio", [51, 65, 85], [226, 232, 240]),
    ];

    if worst {
        let stress_titles = [
            "X",
            "CounterStrike2TournamentLauncherEdition2026UltraEdition",
            "Valorant Competitive Client (Riot Vanguard)",
            "Dota 2",
            "A",
            "SuperLongUnbrokenGameTitleWithNoSpacesAtAllForOverflowCheck",
        ];
        for i in 0..36 {
            let base = catalog[i % catalog.len()];
            let id = format!("sc-worst-{i:02}");
            let icon_file = format!("{id}.png");
            let title = if i < stress_titles.len() {
                stress_titles[i].to_owned()
            } else {
                format!("{} #{i}", base.1)
            };
            s.icons
                .insert(icon_file.clone(), demo_icon_pixels(base.2, base.3, i as u8));
            s.bento.shortcuts.push(ShortcutEntry {
                id,
                title,
                target: r"C:\Games\launcher.exe".into(),
                args: String::new(),
                workdir: String::new(),
                vault_file: None,
                icon_file: Some(icon_file),
            });
        }
    } else {
        for (i, (id, title, bg, fg)) in catalog.iter().enumerate() {
            let icon_file = format!("{id}.png");
            s.icons
                .insert(icon_file.clone(), demo_icon_pixels(*bg, *fg, i as u8));
            s.bento.shortcuts.push(ShortcutEntry {
                id: (*id).into(),
                title: (*title).into(),
                target: format!(r"C:\Games\{title}\app.exe"),
                args: String::new(),
                workdir: String::new(),
                vault_file: None,
                icon_file: Some(icon_file),
            });
        }
    }
    s.refresh_backdrop(1920, 1080, 1.0, true);
}

/// Generates a clean normalized 96x96 RGBA demo icon (rounded squircle + geometric emblem) so
/// headless previews verify exact equal icon sizing without external icon files.
fn demo_icon_pixels(bg: [u8; 3], fg: [u8; 3], variant: u8) -> Pixels {
    let size = NORM_SIZE as i32;
    let pad = 7i32;
    let r = 18.0f32;
    let mut img = RgbaImage::from_pixel(size as u32, size as u32, Rgba([0, 0, 0, 0]));
    for y in pad..(size - pad) {
        for x in pad..(size - pad) {
            let lx = (x - pad) as f32;
            let ly = (y - pad) as f32;
            let w = (size - 2 * pad) as f32;
            let dx = (r - lx).max(0.0).max(lx - (w - r));
            let dy = (r - ly).max(0.0).max(ly - (w - r));
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= r {
                let aa = ((r - dist).clamp(0.0, 1.0) * 255.0) as u8;
                let grad = 1.0 - (ly / w) * 0.22;
                let cx = lx - w * 0.5;
                let cy = ly - w * 0.5;
                let emblem = match variant % 4 {
                    0 => cx.abs() + cy.abs() < 20.0 && (cx.abs() + cy.abs() > 9.0 || cy < 0.0),
                    1 => (cx * cx + cy * cy).sqrt() < 18.0 && (cx * cx + cy * cy).sqrt() > 8.5,
                    2 => (cx.abs() < 17.0 && cy.abs() < 5.5) || (cy.abs() < 17.0 && cx.abs() < 5.5),
                    _ => (cx - cy).abs() < 7.0 && cx.abs() < 18.0 && cy.abs() < 18.0,
                };
                let c = if emblem {
                    fg
                } else {
                    [
                        (bg[0] as f32 * grad).clamp(0.0, 255.0) as u8,
                        (bg[1] as f32 * grad).clamp(0.0, 255.0) as u8,
                        (bg[2] as f32 * grad).clamp(0.0, 255.0) as u8,
                    ]
                };
                img.put_pixel(x as u32, y as u32, Rgba([c[0], c[1], c[2], aa]));
            }
        }
    }
    let px = Pixels::new();
    px.set(size as u32, size as u32, img.into_raw());
    px
}

/// Creates the anchor `bento-0` app (stays alive with `.keep_running()` and registers global hotkey).
pub fn make_anchor_app() -> (App<BentoState>, AppHandle<BentoState>) {
    let spec = AppSpec {
        poll: Some(bento_poll),
        on_key: Some(bento_on_key),
        scenes: SCENES,
        fonts: FONTS,
        families: FAMILIES,
        min_size: Some((0.0, 0.0)),
        ..AppSpec::new(
            TITLE,
            (720.0 + 2.0 * SHADOW_PAD, 480.0 + 2.0 * SHADOW_PAD),
            || BentoState::new(0, false),
            bento_view,
        )
    };
    let app = App::new(spec)
        .keep_running()
        .open_inactive()
        .on_window(|w| {
            #[cfg(windows)]
            crate::win::configure_bento_window(w, true);
            #[cfg(not(windows))]
            let _ = w;
        });
    let handle = app.handle();
    (app, handle)
}

/// Creates a lazily spawned dynamic Bento (`bento-1..7` or `bento-temp`) WITHOUT `.keep_running()`,
/// so closing it destroys 100% of its `Host`, `Runtime`, `Renderer`, swapchain, and HWND!
pub fn make_dynamic_app(
    slot: usize,
    initial_size: (f32, f32),
    init: impl FnOnce() -> BentoState + 'static,
    on_close_notify: impl Fn() + Send + Sync + 'static,
) -> (App<BentoState>, AppHandle<BentoState>) {
    let spec = AppSpec {
        poll: Some(bento_poll),
        on_key: Some(bento_on_key),
        scenes: &[],
        fonts: FONTS,
        families: FAMILIES,
        min_size: Some((0.0, 0.0)),
        ..AppSpec::new(
            TITLE,
            initial_size,
            || BentoState::new(0, false),
            bento_view,
        )
    };
    let on_close_cb: Arc<dyn Fn() + Send + Sync> = Arc::new(on_close_notify);
    // Track per-slot close notification via a static callback registry so `App::on_close` (fn ptr) stays zero-overhead.
    register_close_hook(slot, on_close_cb);
    let app = App::new(spec)
        .init(init)
        .open_inactive()
        .on_close(|s, _| fire_close_hook(s.slot))
        .on_window(|w| {
            #[cfg(windows)]
            crate::win::configure_bento_window(w, false);
            #[cfg(not(windows))]
            let _ = w;
        });
    let handle = app.handle();
    (app, handle)
}

type CloseHookMap = std::sync::Mutex<HashMap<usize, Arc<dyn Fn() + Send + Sync>>>;
static CLOSE_HOOKS: OnceLock<CloseHookMap> = OnceLock::new();

fn register_close_hook(slot: usize, cb: Arc<dyn Fn() + Send + Sync>) {
    if let Ok(mut map) = CLOSE_HOOKS.get_or_init(Default::default).lock() {
        map.insert(slot, cb);
    }
}

fn fire_close_hook(slot: usize) {
    let cb = CLOSE_HOOKS
        .get_or_init(Default::default)
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&slot));
    if let Some(f) = cb {
        f();
    }
}

pub fn make_window_spec(
    slot: usize,
    is_temp: bool,
    app: App<BentoState>,
    hub_ref: Option<Arc<UiHub>>,
    position: Option<(i32, i32)>,
    size: Option<(f32, f32)>,
) -> WindowSpec<BentoState> {
    let key = if is_temp {
        "bento-temp".to_owned()
    } else {
        format!("bento-{slot}")
    };
    let _ = size;
    WindowSpec::from_app(key, app)
        .options(WindowOptions {
            transparent: true,
            borderless: true,
            always_on_top: false,
            visible: true,
            resizable: false,
            position,
            min_size: Some((0.0, 0.0)),
            ..Default::default()
        })
        .on_created(move |w| {
            if let Some(h) = hub_ref {
                h.register_bento_window(slot, w);
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(state: BentoState) -> rune::Runtime<BentoState> {
        let env = rune::Env {
            system_dark: true,
            scale: 1.0,
        };
        let mut rt = rune::Runtime::new(state, bento_view, (760.0, 520.0), env);
        rt.frame(0.0);
        rt
    }

    #[test]
    fn locked_bento_shows_lock_button_and_hides_admin_toolbar() {
        let mut s = BentoState::new(0, false);
        setup_demo_scene(&mut s, ThemeMode::Dark, true, false, false, false);
        let rt = render(s);
        assert!(rt.find("lock-btn").is_some());
        assert!(rt.find("bento-title").is_some());
        assert!(rt.find("tile-sc-valorant").is_some());
        assert!(rt.find("add-file-btn").is_none());
        assert!(rt.find("resize-grip").is_none());
    }

    #[test]
    fn admin_bento_shows_toolbar_selected_bar_and_confirmation_dialog() {
        let mut s = BentoState::new(0, false);
        setup_demo_scene(&mut s, ThemeMode::Dark, true, true, false, false);
        s.selected_id = Some("sc-valorant".into());
        let mut rt = render(s);
        for k in [
            "add-file-btn",
            "new-bento-btn",
            "toggle-icons-btn",
            "clean-desktop-btn",
            "settings-btn",
            "lock-btn",
            "selected-tile-bar",
            "tile-remove",
            "resize-grip",
        ] {
            assert!(rt.find(k).is_some(), "missing {k}");
        }
        let (rx, ry) = rt.find("tile-remove").unwrap();
        rt.pointer_down(rx, ry);
        rt.pointer_up(rx, ry);
        rt.frame(0.1);
        assert!(rt.find("remove-shortcut-dialog").is_some());
    }

    #[test]
    fn cooldown_blocks_reclick_starts_shake_and_renders_inline_ring_without_header_banner() {
        let mut s = BentoState::new(0, false);
        setup_demo_scene(&mut s, ThemeMode::Dark, true, false, false, false);
        s.universal.launch_cooldown_secs = 10;
        s.universal.cooldown_shake = true;
        let entry = s.bento.shortcuts[0].clone();
        let mut tx = Tx::default();

        // First launch starts cooldown
        trigger_launch(&mut s, entry.clone(), &mut tx);
        assert!(s.cooldowns.contains_key(&entry.id));
        assert!(!s.shakes.contains_key(&entry.id));

        // Poll at t = 1.0 stamps start, then re-click at t = 2.0 triggers shake instead of relaunching!
        assert!(bento_poll(&mut s, 1.0, &mut tx));
        assert!(bento_poll(&mut s, 2.0, &mut tx));
        trigger_launch(&mut s, entry.clone(), &mut tx);
        assert!(s.shakes.contains_key(&entry.id));

        // Render inline progress ring + countdown on icon square (zero header "Launching..." text)
        let rt = render(s);
        assert!(rt.find("cd-ring-sc-valorant").is_some());
        assert!(rt.find("cd-secs-sc-valorant").is_some());
        assert!(
            !rt.elements().iter().any(|e| e
                .text
                .as_deref()
                .is_some_and(|t| t.starts_with("Launching "))),
            "clipping header Launching banner must be completely removed"
        );
    }

    #[test]
    fn temp_popup_renders_ephemeral_badge_and_admin_pin_and_dismiss_controls() {
        let mut s = BentoState::new(TEMP_SLOT, true);
        SCENES
            .iter()
            .find(|(name, _)| *name == "temp-popup")
            .unwrap()
            .1(&mut s);
        let rt = render(s);
        assert!(rt.find("temp-dismiss-all").is_some());
        assert!(rt.find("temp-selected-bar").is_some());
        assert!(rt.find("temp-pin-bento-0").is_some());
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.text.as_deref() == Some("New · This session"))
        );
    }

    #[test]
    fn singular_plural_and_empty_state_render_cleanly() {
        let mut s = BentoState::new(0, false);
        setup_demo_scene(&mut s, ThemeMode::Dark, true, false, false, false);
        s.bento.shortcuts.truncate(1);
        let rt = render(s);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.text.as_deref() == Some("1 shortcut")),
            "1 item must say singular '1 shortcut'"
        );

        let mut empty = BentoState::new(0, false);
        setup_demo_scene(&mut empty, ThemeMode::Dark, true, true, false, false);
        empty.bento.shortcuts.clear();
        let rt_empty = render(empty);
        assert!(rt_empty.find("empty-state").is_some());
    }
}
