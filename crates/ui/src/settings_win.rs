//! Dedicated `settings` Rune window hosting:
//! - Universal (All Bentos) settings & This Bento independent overrides
//! - First-run Set Admin PIN (4-12 digits + confirm) & Admin PIN Unlock modal
//! - Shortcut Tile Editor (rename, edit target/args/workdir, move between Bentos)
//! - Clean Desktop `.lnk`/`.url` confirmation dialog
//! - 5 headless `--snap` visual verification scenes

use std::sync::{Arc, OnceLock};

use common::auth::pin_ok;
use common::config::{
    ADMIN_RELOCK_PRESETS, AccentColor, BentoConfig, BentoStyle, ClickMode, DEFAULT_SNAP_GRID_PX,
    DeskpinConfigPublic, GlassFrost, ICON_SIZE_PRESETS, ICON_SIZE_STEP, LAUNCH_COOLDOWN_PRESETS,
    MAX_ICON_SIZE, MAX_LAUNCH_COOLDOWN_SECS, MIN_ICON_SIZE, ShortcutEntry, ThemeMode,
    UniversalSettings, clamp_icon_size,
};
use common::pipe::{UiMsg, VERSION};
use rune::{
    App, AppHandle, AppSpec, Cursor, Cx, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx,
    WindowOptions, WindowSpec, col, el, icon, row, spacer, text,
};

use crate::hub::UiHub;
use crate::theme::ui::{
    BtnSize, BtnVariant, DpButton, DpInput, alert, confirm_overlay, field_block, segmented,
    separator, switch,
};
use crate::theme::{FAMILIES, FONTS, Palette, R_FULL, R_MD, accent_swatch, icons, ty};

static HUB: OnceLock<Arc<UiHub>> = OnceLock::new();

pub fn bind_hub(hub: Arc<UiHub>) {
    let _ = HUB.set(hub);
}

fn hub() -> Option<&'static Arc<UiHub>> {
    HUB.get()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    Universal,
    ThisBento,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsMode {
    Settings(SettingsTab),
    PinSetup,
    PinUnlock,
    EditShortcut {
        from_bento_id: String,
        to_bento_id: String,
        shortcut_id: String,
    },
    CleanDesktop {
        count: Option<usize>,
    },
}

pub struct SettingsState {
    pub mode: SettingsMode,
    pub config: DeskpinConfigPublic,
    pub has_pin: bool,
    pub admin_unlocked: bool,
    pub active_bento_id: String,
    pub bento_title: TextEdit,
    pub pin_input: TextEdit,
    pub pin_confirm: TextEdit,
    pub pin_error: Option<String>,
    pub notice: Option<(bool, String)>,
    pub confirm_delete_bento: bool,
    pub sc_title: TextEdit,
    pub sc_target: TextEdit,
    pub sc_args: TextEdit,
    pub sc_workdir: TextEdit,
    pub sc_error: Option<String>,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            mode: SettingsMode::Settings(SettingsTab::Universal),
            config: DeskpinConfigPublic {
                universal: UniversalSettings::default(),
                bentos: vec![BentoConfig::default()],
            },
            has_pin: false,
            admin_unlocked: false,
            active_bento_id: "bento-0".into(),
            bento_title: TextEdit::default(),
            pin_input: TextEdit::default().secure(),
            pin_confirm: TextEdit::default().secure(),
            pin_error: None,
            notice: None,
            confirm_delete_bento: false,
            sc_title: TextEdit::default(),
            sc_target: TextEdit::default(),
            sc_args: TextEdit::default(),
            sc_workdir: TextEdit::default(),
            sc_error: None,
        }
    }
}

impl SettingsState {
    pub fn is_pin_modal(&self) -> bool {
        matches!(self.mode, SettingsMode::PinSetup | SettingsMode::PinUnlock)
    }

    pub fn sync_state(&mut self, config: DeskpinConfigPublic, has_pin: bool, admin_unlocked: bool) {
        self.config = config;
        self.has_pin = has_pin;
        self.admin_unlocked = admin_unlocked;
        if !self
            .config
            .bentos
            .iter()
            .any(|b| b.id == self.active_bento_id)
            && let Some(first) = self.config.bentos.first()
        {
            self.active_bento_id = first.id.clone();
            self.bento_title.replace_text(&first.title);
        }
    }

    pub fn open_mode(&mut self, mode: SettingsMode, tx: &mut Tx) {
        self.mode = mode;
        self.pin_input.replace_text("");
        self.pin_confirm.replace_text("");
        self.pin_error = None;
        self.notice = None;
        self.confirm_delete_bento = false;
        self.sc_error = None;
        match &self.mode {
            SettingsMode::PinSetup | SettingsMode::PinUnlock => {
                tx.focus("pin-field-input", false);
            }
            _ => {}
        }
    }

    pub fn open_settings_tab(&mut self, bento_id: String, tab: SettingsTab, tx: &mut Tx) {
        self.active_bento_id = bento_id;
        if let Some(b) = self.active_bento() {
            let title = b.title.clone();
            self.bento_title.replace_text(&title);
        }
        self.open_mode(SettingsMode::Settings(tab), tx);
    }

    pub fn open_edit_shortcut(&mut self, bento_id: String, entry: ShortcutEntry, tx: &mut Tx) {
        self.sc_title.replace_text(&entry.title);
        self.sc_target.replace_text(&entry.target);
        self.sc_args.replace_text(&entry.args);
        self.sc_workdir.replace_text(&entry.workdir);
        self.open_mode(
            SettingsMode::EditShortcut {
                from_bento_id: bento_id.clone(),
                to_bento_id: bento_id,
                shortcut_id: entry.id,
            },
            tx,
        );
    }

    pub fn set_pin_error(&mut self, reason: String, tx: &mut Tx) {
        self.pin_error = Some(reason);
        self.pin_input.replace_text("");
        tx.focus("pin-field-input", false);
    }

    pub fn set_notice(&mut self, error: bool, text: String) {
        self.notice = Some((error, text));
    }

    pub fn set_clutter_count(&mut self, count: usize) {
        if matches!(self.mode, SettingsMode::CleanDesktop { .. }) {
            self.mode = SettingsMode::CleanDesktop { count: Some(count) };
        }
    }

    fn active_bento(&self) -> Option<&BentoConfig> {
        self.config
            .bentos
            .iter()
            .find(|b| b.id == self.active_bento_id)
            .or_else(|| self.config.bentos.first())
    }

    fn palette(&self) -> Palette {
        let u = self.config.universal;
        Palette::of(u.theme.is_dark(), u.accent, u.glass_frost)
    }
}

fn on_key(s: &mut SettingsState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.key == Key::Escape {
        if s.confirm_delete_bento {
            s.confirm_delete_bento = false;
            return true;
        }
        tx.close_window();
        return true;
    }
    false
}

fn submit_pin_setup(s: &mut SettingsState, tx: &mut Tx) {
    let pin = s.pin_input.text.trim().to_owned();
    let confirm = s.pin_confirm.text.trim().to_owned();
    if !pin_ok(&pin) {
        s.pin_error = Some("PIN must be 4 to 12 digits.".into());
        tx.focus("pin-field-input", false);
        return;
    }
    if pin != confirm {
        s.pin_error = Some("PIN entries do not match.".into());
        s.pin_confirm.replace_text("");
        tx.focus("pin-confirm-input", false);
        return;
    }
    s.pin_error = None;
    if let Some(h) = hub() {
        h.send(UiMsg::SetInitialPin {
            protocol: VERSION,
            pin,
        });
    }
}

fn submit_pin_unlock(s: &mut SettingsState, tx: &mut Tx) {
    let pin = s.pin_input.text.trim().to_owned();
    if !pin_ok(&pin) {
        s.pin_error = Some("Enter your 4 to 12 digit Admin PIN.".into());
        s.pin_input.replace_text("");
        tx.focus("pin-field-input", false);
        return;
    }
    s.pin_error = None;
    if let Some(h) = hub() {
        h.send(UiMsg::UnlockAdmin {
            protocol: VERSION,
            pin,
        });
    }
}

fn send_universal(s: &mut SettingsState, mut next: UniversalSettings) {
    next.sanitize();
    s.config.universal = next;
    if let Some(h) = hub() {
        h.send(UiMsg::UpdateUniversal {
            protocol: VERSION,
            universal: next,
        });
    }
}

fn send_active_bento(
    s: &mut SettingsState,
    title: String,
    use_universal: bool,
    mut overrides: BentoStyle,
) {
    overrides.sanitize();
    let bento_id = s.active_bento_id.clone();
    if let Some(b) = s.config.bentos.iter_mut().find(|b| b.id == bento_id) {
        if !title.trim().is_empty() {
            b.title = title.trim().to_owned();
        }
        b.use_universal = use_universal;
        b.overrides = overrides;
    }
    let clean_title = s
        .active_bento()
        .map(|b| b.title.clone())
        .unwrap_or_else(|| "Games".into());
    if let Some(h) = hub() {
        h.send(UiMsg::UpdateBento {
            protocol: VERSION,
            bento_id,
            title: clean_title,
            use_universal,
            overrides,
        });
    }
}

pub fn settings_view(s: &SettingsState, _: &mut Cx<SettingsState>) -> El {
    let t = s.palette();
    let body = match &s.mode {
        SettingsMode::PinSetup => pin_setup_view(&t, s),
        SettingsMode::PinUnlock => pin_unlock_view(&t, s),
        SettingsMode::Settings(tab) => settings_tabs_view(&t, s, *tab),
        SettingsMode::EditShortcut {
            from_bento_id,
            to_bento_id,
            shortcut_id,
        } => edit_shortcut_view(&t, s, from_bento_id, to_bento_id, shortcut_id),
        SettingsMode::CleanDesktop { count } => clean_desktop_view(&t, *count),
    };

    let mut root = el()
        .key("settings-root")
        .w_full()
        .h_full()
        .fill(t.background)
        .child(body);

    if s.confirm_delete_bento
        && let Some(b) = s.active_bento()
    {
        let del_id = b.id.clone();
        let del_title = b.title.clone();
        root = root.child(confirm_overlay(
            &t,
            "delete-bento",
            "Delete Bento",
            format!(
                "Delete \"{del_title}\" and unpin all of its shortcuts? Original apps are never deleted."
            ),
            "Delete Bento",
            true,
            |st: &mut SettingsState| st.confirm_delete_bento = false,
            move |st: &mut SettingsState| {
                st.confirm_delete_bento = false;
                if let Some(h) = hub() {
                    h.send(UiMsg::DeleteBento {
                        protocol: VERSION,
                        bento_id: del_id.clone(),
                    });
                }
            },
        ));
    }

    root
}

fn pin_setup_view(t: &Palette, s: &SettingsState) -> El {
    let mut card = col()
        .key("pin-setup-card")
        .w_full()
        .h_full()
        .padding(24.0)
        .gap(14.0)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(
                    el().size(36.0, 36.0)
                        .radius(R_MD)
                        .fill(t.primary_highlight.alpha(0.16))
                        .center()
                        .child(icon(&icons::LOCK_OPEN, 18.0).color(if t.dark {
                            t.primary_highlight
                        } else {
                            t.primary
                        })),
                )
                .child(
                    col()
                        .gap(2.0)
                        .child(text("Set Admin PIN").font(ty::H1).color(t.foreground))
                        .child(
                            text("Choose a 4 to 12 digit PIN to protect Deskpin.")
                                .font(ty::SM)
                                .color(t.muted_foreground),
                        ),
                ),
        )
        .child(field_block(
            t,
            "New Admin PIN",
            DpInput::new(
                "pin-field",
                |st: &SettingsState| &st.pin_input,
                |st| &mut st.pin_input,
            )
            .label("New Admin PIN")
            .placeholder("4 to 12 digits")
            .secure()
            .mono()
            .on_submit(|st, tx| {
                if st.pin_confirm.text.is_empty() {
                    tx.focus("pin-confirm-input", false);
                } else {
                    submit_pin_setup(st, tx);
                }
            })
            .build(t, s),
        ))
        .child(field_block(
            t,
            "Confirm PIN",
            DpInput::new(
                "pin-confirm",
                |st: &SettingsState| &st.pin_confirm,
                |st| &mut st.pin_confirm,
            )
            .label("Confirm Admin PIN")
            .placeholder("Re-enter PIN")
            .secure()
            .mono()
            .on_submit(submit_pin_setup)
            .build(t, s),
        ));

    if let Some(err) = &s.pin_error {
        card = card.child(alert(t, "pin-error", err.clone(), true));
    }

    card.child(spacer()).child(
        row()
            .w_full()
            .gap(8.0)
            .justify_end()
            .child(
                DpButton::new("Cancel")
                    .key("pin-cancel")
                    .variant(BtnVariant::Outline)
                    .on_press_tx(|_: &mut SettingsState, tx| tx.close_window())
                    .build(t),
            )
            .child(
                DpButton::new("Save PIN")
                    .key("pin-submit")
                    .variant(BtnVariant::Primary)
                    .default_button()
                    .on_press_tx(submit_pin_setup)
                    .build(t),
            ),
    )
}

fn pin_unlock_view(t: &Palette, s: &SettingsState) -> El {
    let mut card = col()
        .key("pin-unlock-card")
        .w_full()
        .h_full()
        .padding(24.0)
        .gap(14.0)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(
                    el().size(36.0, 36.0)
                        .radius(R_MD)
                        .fill(t.primary_highlight.alpha(0.16))
                        .center()
                        .child(icon(&icons::LOCK, 18.0).color(if t.dark {
                            t.primary_highlight
                        } else {
                            t.primary
                        })),
                )
                .child(
                    col()
                        .gap(2.0)
                        .child(text("Admin PIN").font(ty::H1).color(t.foreground))
                        .child(
                            text("Unlock to edit Bentos, settings, and pinned shortcuts.")
                                .font(ty::SM)
                                .color(t.muted_foreground),
                        ),
                ),
        )
        .child(field_block(
            t,
            "Admin PIN",
            DpInput::new(
                "pin-field",
                |st: &SettingsState| &st.pin_input,
                |st| &mut st.pin_input,
            )
            .label("Admin PIN")
            .placeholder("Enter 4 to 12 digit PIN")
            .secure()
            .mono()
            .invalid(s.pin_error.is_some())
            .on_submit(submit_pin_unlock)
            .build(t, s),
        ));

    if let Some(err) = &s.pin_error {
        card = card.child(alert(t, "pin-error", err.clone(), true));
    }

    card.child(spacer()).child(
        row()
            .w_full()
            .gap(8.0)
            .justify_end()
            .child(
                DpButton::new("Cancel")
                    .key("pin-cancel")
                    .variant(BtnVariant::Outline)
                    .on_press_tx(|_: &mut SettingsState, tx| tx.close_window())
                    .build(t),
            )
            .child(
                DpButton::new("Unlock")
                    .key("pin-submit")
                    .variant(BtnVariant::Primary)
                    .default_button()
                    .on_press_tx(submit_pin_unlock)
                    .build(t),
            ),
    )
}

fn settings_tabs_view(t: &Palette, s: &SettingsState, tab: SettingsTab) -> El {
    let selected_idx = match tab {
        SettingsTab::Universal => 0,
        SettingsTab::ThisBento => 1,
    };
    let tabs = segmented(
        t,
        "settings-tabs",
        &["Universal (All Bentos)", "This Bento"],
        selected_idx,
        |st: &mut SettingsState, idx| {
            let next = if idx == 0 {
                SettingsTab::Universal
            } else {
                SettingsTab::ThisBento
            };
            st.mode = SettingsMode::Settings(next);
            if next == SettingsTab::ThisBento
                && let Some(b) = st.active_bento()
            {
                let title = b.title.clone();
                st.bento_title.replace_text(&title);
            }
        },
    );

    let header = row()
        .w_full()
        .center_y()
        .child(
            col()
                .gap(2.0)
                .child(text("Deskpin Settings").font(ty::H1).color(t.foreground))
                .child(
                    text("Changes apply live across your desktop Bentos.")
                        .font(ty::SM)
                        .color(t.muted_foreground),
                ),
        )
        .child(spacer())
        .child(
            DpButton::new("Done")
                .key("settings-done")
                .variant(BtnVariant::Outline)
                .size(BtnSize::Sm)
                .on_press_tx(|_: &mut SettingsState, tx| tx.close_window())
                .build(t),
        );

    let tab_body = match tab {
        SettingsTab::Universal => universal_tab_body(t, s),
        SettingsTab::ThisBento => this_bento_tab_body(t, s),
    };

    let mut inner = col().w_full().gap(10.0).child(tab_body);
    if let Some((err, msg)) = &s.notice {
        inner = inner.child(alert(t, "settings-notice", msg.clone(), *err));
    }

    let scroll = col()
        .key("settings-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(inner);

    col()
        .key("settings-shell")
        .w_full()
        .h_full()
        .padding(18.0)
        .gap(10.0)
        .child(header)
        .child(tabs)
        .child(separator(t))
        .child(scroll)
}

fn universal_tab_body(t: &Palette, s: &SettingsState) -> El {
    let u = s.config.universal;
    let style_controls = style_editor_controls(
        t,
        "univ",
        u.style(),
        false,
        move |st: &mut SettingsState, next_style: BentoStyle| {
            let mut next = st.config.universal;
            next.icon_size = next_style.icon_size;
            next.theme = next_style.theme;
            next.accent = next_style.accent;
            next.glass = next_style.glass;
            next.glass_frost = next_style.glass_frost;
            send_universal(st, next);
        },
    );

    let click_seg = segmented(
        t,
        "click-mode",
        &["Double click", "Single click"],
        if u.click_mode == ClickMode::Double {
            0
        } else {
            1
        },
        |st: &mut SettingsState, idx| {
            let mut next = st.config.universal;
            next.click_mode = if idx == 0 {
                ClickMode::Double
            } else {
                ClickMode::Single
            };
            send_universal(st, next);
        },
    );

    // Adjustable launch cooldown (0..=60 s) + quick presets + shake toggle
    let cd_label = if u.launch_cooldown_secs == 0 {
        "Off".to_owned()
    } else {
        format!("{} s", u.launch_cooldown_secs)
    };
    let mut cd_row = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
            DpButton::new("Decrease launch cooldown")
                .key("cooldown-dec")
                .icon(&icons::MINUS)
                .variant(BtnVariant::Outline)
                .size(BtnSize::IconSm)
                .disabled(u.launch_cooldown_secs == 0)
                .on_press(|st: &mut SettingsState| {
                    let mut next = st.config.universal;
                    next.launch_cooldown_secs = next.launch_cooldown_secs.saturating_sub(1);
                    send_universal(st, next);
                })
                .build(t),
        )
        .child(
            el().h(30.0)
                .px(10.0)
                .radius(R_MD)
                .fill(t.muted)
                .border(1.0, t.border)
                .center()
                .child(
                    text(cd_label)
                        .key("cooldown-val")
                        .font(ty::MONO)
                        .color(t.foreground),
                ),
        )
        .child(
            DpButton::new("Increase launch cooldown")
                .key("cooldown-inc")
                .icon(&icons::PLUS)
                .variant(BtnVariant::Outline)
                .size(BtnSize::IconSm)
                .disabled(u.launch_cooldown_secs >= MAX_LAUNCH_COOLDOWN_SECS)
                .on_press(|st: &mut SettingsState| {
                    let mut next = st.config.universal;
                    next.launch_cooldown_secs =
                        (next.launch_cooldown_secs + 1).min(MAX_LAUNCH_COOLDOWN_SECS);
                    send_universal(st, next);
                })
                .build(t),
        )
        .child(spacer());
    for preset in LAUNCH_COOLDOWN_PRESETS {
        let active = u.launch_cooldown_secs == preset;
        let lbl = if preset == 0 {
            "Off".to_owned()
        } else {
            format!("{preset}s")
        };
        cd_row = cd_row.child(
            DpButton::new(lbl)
                .key(format!("cooldown-preset-{preset}"))
                .variant(if active {
                    BtnVariant::Primary
                } else {
                    BtnVariant::Outline
                })
                .size(BtnSize::Xs)
                .on_press(move |st: &mut SettingsState| {
                    let mut next = st.config.universal;
                    next.launch_cooldown_secs = preset;
                    send_universal(st, next);
                })
                .build(t),
        );
    }

    let shake_row = setting_toggle_row(
        t,
        "cooldown-shake",
        "Tactile shake on cooldown re-click",
        "Shakes the tile gently if clicked again while its launch cooldown ring is active.",
        u.cooldown_shake,
        u.launch_cooldown_secs == 0,
        |st: &mut SettingsState| {
            let mut next = st.config.universal;
            next.cooldown_shake = !next.cooldown_shake;
            send_universal(st, next);
        },
    );

    // Adjustable Admin auto-relock timeout
    let mut relock_row = row().w_full().flex_wrap().gap(6.0).center_y();
    for mins in ADMIN_RELOCK_PRESETS {
        let active = u.admin_relock_mins == mins;
        let lbl = if mins == 0 {
            "Off".to_owned()
        } else {
            format!("{mins}m")
        };
        relock_row = relock_row.child(
            DpButton::new(lbl)
                .key(format!("relock-preset-{mins}"))
                .variant(if active {
                    BtnVariant::Primary
                } else {
                    BtnVariant::Outline
                })
                .size(BtnSize::Xs)
                .on_press(move |st: &mut SettingsState| {
                    let mut next = st.config.universal;
                    next.admin_relock_mins = mins;
                    send_universal(st, next);
                })
                .build(t),
        );
    }

    // Snappable desktop grid toggle
    let snap_row = setting_toggle_row(
        t,
        "snap-grid-switch",
        "Snap Bentos to grid (16 px)",
        "Aligns Bentos cleanly on drag and resize while preventing any overlap.",
        u.snap_grid_px > 0,
        false,
        |st: &mut SettingsState| {
            let mut next = st.config.universal;
            next.snap_grid_px = if next.snap_grid_px > 0 {
                0
            } else {
                DEFAULT_SNAP_GRID_PX
            };
            send_universal(st, next);
        },
    );

    let hide_icons_row = setting_toggle_row(
        t,
        "hide-desktop-icons",
        "Hide Windows desktop icons",
        "Keeps the real desktop clean while Deskpin pins stay visible.",
        u.hide_desktop_icons,
        false,
        |st: &mut SettingsState| {
            let mut next = st.config.universal;
            next.hide_desktop_icons = !next.hide_desktop_icons;
            send_universal(st, next);
        },
    );

    // Auto-capture newly installed desktop shortcuts + session exit cleanup
    let capture_row = setting_toggle_row(
        t,
        "auto-capture-desktop",
        "Auto-capture newly installed desktop shortcuts",
        "Pops up a temporary center Bento when an installer adds a new .lnk or .url to Desktop.",
        u.auto_capture_desktop,
        false,
        |st: &mut SettingsState| {
            let mut next = st.config.universal;
            next.auto_capture_desktop = !next.auto_capture_desktop;
            send_universal(st, next);
        },
    );

    let clean_temp_row = setting_toggle_row(
        t,
        "clean-temp-on-exit",
        "Remove captured temporary desktop shortcuts on shutdown/restart",
        "Deletes only session-captured .lnk/.url files on exit; pre-existing files are never touched.",
        u.clean_temp_shortcuts_on_exit,
        !u.auto_capture_desktop,
        |st: &mut SettingsState| {
            let mut next = st.config.universal;
            next.clean_temp_shortcuts_on_exit = !next.clean_temp_shortcuts_on_exit;
            send_universal(st, next);
        },
    );

    let reset_all = row().w_full().center_y().child(
        DpButton::new("Reset all Bentos to Universal")
            .key("reset-all-universal")
            .icon(&icons::ROTATE_CCW)
            .variant(BtnVariant::Outline)
            .size(BtnSize::Sm)
            .on_press(|st: &mut SettingsState| {
                let style = st.config.universal.style();
                for b in &mut st.config.bentos {
                    b.use_universal = true;
                    b.overrides = style;
                }
                if let Some(h) = hub() {
                    h.send(UiMsg::ResetAllToUniversal { protocol: VERSION });
                }
            })
            .build(t),
    );

    col()
        .key("universal-tab")
        .w_full()
        .gap(9.0)
        .child(style_controls)
        .child(separator(t))
        .child(field_block(t, "Launch shortcut on", click_seg))
        .child(field_block(t, "Launch cooldown (0 to 60 s)", cd_row))
        .child(shake_row)
        .child(separator(t))
        .child(field_block(t, "Admin auto-relock timeout", relock_row))
        .child(snap_row)
        .child(hide_icons_row)
        .child(capture_row)
        .child(clean_temp_row)
        .child(separator(t))
        .child(reset_all)
}

fn setting_toggle_row(
    t: &Palette,
    key: &'static str,
    title: &'static str,
    description: &'static str,
    checked: bool,
    disabled: bool,
    on_toggle: impl Fn(&mut SettingsState) + 'static,
) -> El {
    row()
        .w_full()
        .center_y()
        .gap(12.0)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(text(title).font(ty::SM_MED).color(t.foreground))
                .child(
                    text(description)
                        .font(ty::XS)
                        .color(t.muted_foreground)
                        .wrap(),
                ),
        )
        .child(switch(t, key, checked, title, disabled, on_toggle))
}

fn this_bento_tab_body(t: &Palette, s: &SettingsState) -> El {
    let Some(bento) = s.active_bento().cloned() else {
        return el();
    };
    let mut col_el = col().key("bento-tab").w_full().gap(10.0);

    // Bento picker strip when multiple Bentos exist
    if s.config.bentos.len() > 1 {
        let mut strip = row().w_full().flex_wrap().gap(6.0);
        for b in &s.config.bentos {
            let active = b.id == bento.id;
            let pick_id = b.id.clone();
            let pick_title = b.title.clone();
            strip = strip.child(
                DpButton::new(b.title.clone())
                    .key(format!("pick-{}", b.id))
                    .variant(if active {
                        BtnVariant::Primary
                    } else {
                        BtnVariant::Outline
                    })
                    .size(BtnSize::Xs)
                    .on_press(move |st: &mut SettingsState| {
                        st.active_bento_id = pick_id.clone();
                        st.bento_title.replace_text(&pick_title);
                    })
                    .build(t),
            );
        }
        col_el = col_el.child(field_block(t, "Selected Bento", strip));
    }

    let use_univ = bento.use_universal;
    let overrides_for_title = bento.overrides;
    let title_row = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            el().grow(1.0).shrink().min_w(0.0).child(
                DpInput::new(
                    "bento-title-field",
                    |st: &SettingsState| &st.bento_title,
                    |st| &mut st.bento_title,
                )
                .label("Bento title")
                .placeholder("Games")
                .on_submit(move |st, _| {
                    let t_val = st.bento_title.text.clone();
                    send_active_bento(st, t_val, use_univ, overrides_for_title);
                })
                .build(t, s),
            ),
        )
        .child(
            DpButton::new("Rename")
                .key("bento-rename-btn")
                .variant(BtnVariant::Secondary)
                .size(BtnSize::Md)
                .on_press(move |st: &mut SettingsState| {
                    let t_val = st.bento_title.text.clone();
                    send_active_bento(st, t_val, use_univ, overrides_for_title);
                })
                .build(t),
        );

    let title_for_sw = bento.title.clone();
    let overrides_for_sw = if bento.use_universal {
        s.config.universal.style()
    } else {
        bento.overrides
    };
    let follow_row = row()
        .w_full()
        .center_y()
        .gap(12.0)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text("Follow Universal settings")
                        .font(ty::SM_MED)
                        .color(t.foreground),
                )
                .child(
                    text("Turn off to customize icon size, theme, accent, and glass for this Bento only.")
                        .font(ty::XS)
                        .color(t.muted_foreground)
                        .wrap(),
                ),
        )
        .child(switch(
            t,
            "use-universal-switch",
            bento.use_universal,
            "Follow Universal settings",
            false,
            move |st: &mut SettingsState| {
                let next_univ = !use_univ;
                send_active_bento(st, title_for_sw.clone(), next_univ, overrides_for_sw);
            },
        ));

    let shown_style = bento.effective_style(&s.config.universal);
    let title_for_style = bento.title.clone();
    let style_controls = style_editor_controls(
        t,
        "bento",
        shown_style,
        bento.use_universal,
        move |st: &mut SettingsState, next_style: BentoStyle| {
            send_active_bento(st, title_for_style.clone(), false, next_style);
        },
    );

    let geom_text = format!(
        "Position ({}, {})  ·  Size {} × {} px",
        bento.x, bento.y, bento.width, bento.height
    );

    let can_delete = s.config.bentos.len() > 1;
    let footer = row()
        .w_full()
        .center_y()
        .child(text(geom_text).font(ty::MONO_SM).color(t.muted_foreground))
        .child(spacer())
        .child(
            DpButton::new("Delete Bento")
                .key("delete-bento-btn")
                .icon(&icons::TRASH)
                .variant(BtnVariant::Destructive)
                .size(BtnSize::Sm)
                .disabled(!can_delete)
                .on_press(|st: &mut SettingsState| st.confirm_delete_bento = true)
                .build(t),
        );

    col_el
        .child(field_block(t, "Bento name", title_row))
        .child(follow_row)
        .child(separator(t))
        .child(style_controls)
        .child(separator(t))
        .child(footer)
}

fn style_editor_controls(
    t: &Palette,
    prefix: &str,
    style: BentoStyle,
    disabled: bool,
    on_change: impl Fn(&mut SettingsState, BentoStyle) + Clone + 'static,
) -> El {
    // Icon size stepper + quick presets (40, 48, 56, 64, 80)
    let dec = on_change.clone();
    let inc = on_change.clone();
    let mut size_row = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
            DpButton::new("Decrease icon size")
                .key(format!("{prefix}-size-dec"))
                .icon(&icons::MINUS)
                .variant(BtnVariant::Outline)
                .size(BtnSize::IconSm)
                .disabled(disabled || style.icon_size <= MIN_ICON_SIZE)
                .on_press(move |st: &mut SettingsState| {
                    let mut next = style;
                    next.icon_size =
                        clamp_icon_size(style.icon_size.saturating_sub(ICON_SIZE_STEP));
                    dec(st, next);
                })
                .build(t),
        )
        .child(
            el().h(30.0)
                .px(10.0)
                .radius(R_MD)
                .fill(t.muted)
                .border(1.0, t.border)
                .center()
                .child(
                    text(format!("{} px", style.icon_size))
                        .key(format!("{prefix}-size-val"))
                        .font(ty::MONO)
                        .color(t.foreground),
                ),
        )
        .child(
            DpButton::new("Increase icon size")
                .key(format!("{prefix}-size-inc"))
                .icon(&icons::PLUS)
                .variant(BtnVariant::Outline)
                .size(BtnSize::IconSm)
                .disabled(disabled || style.icon_size >= MAX_ICON_SIZE)
                .on_press(move |st: &mut SettingsState| {
                    let mut next = style;
                    next.icon_size =
                        clamp_icon_size(style.icon_size.saturating_add(ICON_SIZE_STEP));
                    inc(st, next);
                })
                .build(t),
        )
        .child(spacer());

    for preset in ICON_SIZE_PRESETS {
        let cb = on_change.clone();
        let active = style.icon_size == preset;
        size_row = size_row.child(
            DpButton::new(format!("{preset}"))
                .key(format!("{prefix}-preset-{preset}"))
                .variant(if active {
                    BtnVariant::Primary
                } else {
                    BtnVariant::Outline
                })
                .size(BtnSize::Xs)
                .disabled(disabled)
                .on_press(move |st: &mut SettingsState| {
                    let mut next = style;
                    next.icon_size = preset;
                    cb(st, next);
                })
                .build(t),
        );
    }

    // Theme mode (Dark | Light)
    let cb_theme = on_change.clone();
    let theme_seg = segmented(
        t,
        format!("{prefix}-theme"),
        &["Dark", "Light"],
        if style.theme == ThemeMode::Dark { 0 } else { 1 },
        move |st: &mut SettingsState, idx| {
            if disabled {
                return;
            }
            let mut next = style;
            next.theme = if idx == 0 {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            };
            cb_theme(st, next);
        },
    );

    // Accent swatches (Amber, Emerald, Blue, Slate, Rose, Violet)
    let mut accents_row = row().w_full().flex_wrap().gap(8.0);
    for acc in AccentColor::ALL {
        let selected = style.accent == acc;
        let swatch = accent_swatch(acc, t.dark);
        let cb = on_change.clone();
        let mut chip = row()
            .key(format!(
                "{prefix}-accent-{}",
                acc.label().to_ascii_lowercase()
            ))
            .role("radio")
            .label(acc.label())
            .h(30.0)
            .px(10.0)
            .gap(6.0)
            .radius(R_FULL)
            .fill(if selected {
                swatch.alpha(if t.dark { 0.20 } else { 0.14 })
            } else {
                t.secondary
            })
            .border(
                if selected { 1.5 } else { 1.0 },
                if selected { swatch } else { t.border },
            )
            .center_y()
            .child(el().size(10.0, 10.0).radius(5.0).fill(swatch))
            .child(text(acc.label()).font(ty::XS).color(t.foreground));
        if !disabled {
            chip = chip.focusable(true).cursor(Cursor::Pointer).on_press(
                move |st: &mut SettingsState| {
                    let mut next = style;
                    next.accent = acc;
                    cb(st, next);
                },
            );
        }
        accents_row = accents_row.child(chip);
    }

    // Glass ON/OFF + Frost depth
    let cb_glass = on_change.clone();
    let glass_row = row()
        .w_full()
        .center_y()
        .gap(12.0)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text("Frosted glass surface")
                        .font(ty::SM_MED)
                        .color(t.foreground),
                )
                .child(
                    text("Blurs your Windows desktop wallpaper behind each rounded Bento.")
                        .font(ty::XS)
                        .color(t.muted_foreground)
                        .wrap(),
                ),
        )
        .child(switch(
            t,
            format!("{prefix}-glass-switch"),
            style.glass,
            "Frosted glass surface",
            disabled,
            move |st: &mut SettingsState| {
                let mut next = style;
                next.glass = !next.glass;
                cb_glass(st, next);
            },
        ));

    let cb_frost = on_change;
    let frost_idx = match style.glass_frost {
        GlassFrost::Subtle => 0,
        GlassFrost::Medium => 1,
        GlassFrost::Deep => 2,
    };
    let frost_seg = segmented(
        t,
        format!("{prefix}-frost"),
        &["Subtle", "Medium", "Deep"],
        frost_idx,
        move |st: &mut SettingsState, idx| {
            if disabled || !style.glass {
                return;
            }
            let mut next = style;
            next.glass_frost = GlassFrost::ALL
                .get(idx)
                .copied()
                .unwrap_or(GlassFrost::Medium);
            cb_frost(st, next);
        },
    );

    let mut box_col = col()
        .w_full()
        .gap(10.0)
        .child(field_block(t, "Icon size (32 to 96 px)", size_row))
        .child(field_block(t, "Appearance", theme_seg))
        .child(field_block(t, "Accent color", accents_row))
        .child(glass_row);
    if style.glass {
        box_col = box_col.child(field_block(t, "Glass frost intensity", frost_seg));
    }
    if disabled {
        box_col = box_col.dim(0.48);
    }
    box_col
}

fn edit_shortcut_view(
    t: &Palette,
    s: &SettingsState,
    from_bento_id: &str,
    to_bento_id: &str,
    shortcut_id: &str,
) -> El {
    let from_id = from_bento_id.to_owned();
    let to_id = to_bento_id.to_owned();
    let sc_id = shortcut_id.to_owned();

    let mut dest_row = row().w_full().flex_wrap().gap(6.0);
    for b in &s.config.bentos {
        let selected = b.id == to_bento_id;
        let dest_pick = b.id.clone();
        dest_row = dest_row.child(
            DpButton::new(b.title.clone())
                .key(format!("move-to-{}", b.id))
                .variant(if selected {
                    BtnVariant::Primary
                } else {
                    BtnVariant::Outline
                })
                .size(BtnSize::Xs)
                .on_press(move |st: &mut SettingsState| {
                    if let SettingsMode::EditShortcut { to_bento_id, .. } = &mut st.mode {
                        *to_bento_id = dest_pick.clone();
                    }
                })
                .build(t),
        );
    }

    let mut form = col()
        .key("edit-shortcut-card")
        .w_full()
        .h_full()
        .padding(22.0)
        .gap(12.0)
        .child(text("Edit shortcut").font(ty::H1).color(t.foreground))
        .child(field_block(
            t,
            "Display name",
            DpInput::new(
                "sc-title",
                |st: &SettingsState| &st.sc_title,
                |st| &mut st.sc_title,
            )
            .label("Display name")
            .placeholder("Valorant")
            .build(t, s),
        ))
        .child(field_block(
            t,
            "Target path or URL",
            DpInput::new(
                "sc-target",
                |st: &SettingsState| &st.sc_target,
                |st| &mut st.sc_target,
            )
            .label("Target path or URL")
            .mono()
            .build(t, s),
        ))
        .child(field_block(
            t,
            "Launch arguments (optional)",
            DpInput::new(
                "sc-args",
                |st: &SettingsState| &st.sc_args,
                |st| &mut st.sc_args,
            )
            .label("Launch arguments")
            .mono()
            .build(t, s),
        ))
        .child(field_block(
            t,
            "Working directory (optional)",
            DpInput::new(
                "sc-workdir",
                |st: &SettingsState| &st.sc_workdir,
                |st| &mut st.sc_workdir,
            )
            .label("Working directory")
            .mono()
            .build(t, s),
        ))
        .child(field_block(t, "Bento", dest_row));

    if let Some(err) = &s.sc_error {
        form = form.child(alert(t, "sc-error", err.clone(), true));
    }

    form.child(spacer()).child(
        row()
            .w_full()
            .gap(8.0)
            .justify_end()
            .child(
                DpButton::new("Cancel")
                    .key("sc-cancel")
                    .variant(BtnVariant::Outline)
                    .on_press_tx(|_: &mut SettingsState, tx| tx.close_window())
                    .build(t),
            )
            .child(
                DpButton::new("Save changes")
                    .key("sc-save")
                    .variant(BtnVariant::Primary)
                    .default_button()
                    .on_press_tx(move |st: &mut SettingsState, tx| {
                        let title = st.sc_title.text.trim().to_owned();
                        let target = st.sc_target.text.trim().to_owned();
                        if title.is_empty() || target.is_empty() {
                            st.sc_error = Some("Display name and target are required.".into());
                            return;
                        }
                        if let Some(h) = hub() {
                            h.send(UiMsg::EditShortcut {
                                protocol: VERSION,
                                from_bento_id: from_id.clone(),
                                to_bento_id: to_id.clone(),
                                shortcut_id: sc_id.clone(),
                                title,
                                target,
                                args: st.sc_args.text.clone(),
                                workdir: st.sc_workdir.text.clone(),
                            });
                        }
                        tx.close_window();
                    })
                    .build(t),
            ),
    )
}

fn clean_desktop_view(t: &Palette, count: Option<usize>) -> El {
    let summary = match count {
        None => "Scanning User and Public Desktop folders".to_owned(),
        Some(0) => "No .lnk or .url desktop shortcuts found.".to_owned(),
        Some(1) => "Found 1 desktop shortcut (.lnk / .url) ready to remove.".to_owned(),
        Some(n) => format!("Found {n} desktop shortcuts (.lnk / .url) ready to remove."),
    };
    let can_clean = count.is_some_and(|n| n > 0);
    col()
        .key("clean-desktop-card")
        .w_full()
        .h_full()
        .padding(24.0)
        .gap(14.0)
        .child(
            row()
                .gap(10.0)
                .center_y()
                .child(
                    el().size(36.0, 36.0)
                        .radius(R_MD)
                        .fill(t.destructive_bg)
                        .center()
                        .child(icon(&icons::BROOM, 18.0).color(t.destructive)),
                )
                .child(
                    text("Clean Desktop shortcuts")
                        .font(ty::H1)
                        .color(t.foreground),
                ),
        )
        .child(
            text(summary)
                .w_full()
                .wrap()
                .font(ty::BODY_MED)
                .color(t.foreground),
        )
        .child(alert(
            t,
            "clean-safety-note",
            "Only .lnk and .url shortcut files on User and Public Desktop are deleted. Documents, folders, and executables are never touched.",
            false,
        ))
        .child(spacer())
        .child(
            row()
                .w_full()
                .gap(8.0)
                .justify_end()
                .child(
                    DpButton::new("Cancel")
                        .key("clean-cancel")
                        .variant(BtnVariant::Outline)
                        .on_press_tx(|_: &mut SettingsState, tx| tx.close_window())
                        .build(t),
                )
                .child(
                    DpButton::new("Remove shortcuts")
                        .key("clean-confirm")
                        .variant(BtnVariant::Destructive)
                        .disabled(!can_clean)
                        .on_press_tx(|_: &mut SettingsState, tx| {
                            if let Some(h) = hub() {
                                h.send(UiMsg::CleanDesktopClutter { protocol: VERSION });
                            }
                            tx.close_window();
                        })
                        .build(t),
                ),
        )
}

// ---------- Headless `--snap` scenes for Settings & PIN modals ----------

type Scenes = &'static [(&'static str, fn(&mut SettingsState))];

const SCENES: Scenes = &[
    ("settings-universal", |s| {
        setup_settings_scene(s, ThemeMode::Dark, SettingsTab::Universal);
    }),
    ("settings-bento", |s| {
        setup_settings_scene(s, ThemeMode::Dark, SettingsTab::ThisBento);
        if let Some(b) = s.config.bentos.first_mut() {
            b.use_universal = false;
            b.overrides = BentoStyle {
                icon_size: 64,
                theme: ThemeMode::Dark,
                accent: AccentColor::Emerald,
                glass: true,
                glass_frost: GlassFrost::Deep,
            };
        }
    }),
    ("settings-light", |s| {
        setup_settings_scene(s, ThemeMode::Light, SettingsTab::Universal);
    }),
    ("pin-setup", |s| {
        setup_settings_scene(s, ThemeMode::Dark, SettingsTab::Universal);
        s.has_pin = false;
        s.admin_unlocked = false;
        s.mode = SettingsMode::PinSetup;
        s.pin_input.replace_text("2580");
        s.pin_input.focused = true;
    }),
    ("pin-unlock", |s| {
        setup_settings_scene(s, ThemeMode::Dark, SettingsTab::Universal);
        s.has_pin = true;
        s.admin_unlocked = false;
        s.mode = SettingsMode::PinUnlock;
        s.pin_input.focused = true;
        s.pin_error = Some("Wrong PIN. 4 tries left.".into());
    }),
];

fn setup_settings_scene(s: &mut SettingsState, theme: ThemeMode, tab: SettingsTab) {
    let b0 = BentoConfig {
        id: "bento-0".into(),
        title: "Games".into(),
        ..BentoConfig::default()
    };
    let b1 = BentoConfig {
        id: "bento-1".into(),
        title: "Apps".into(),
        x: 812,
        y: 64,
        width: 460,
        height: 380,
        ..BentoConfig::default()
    };

    s.config = DeskpinConfigPublic {
        universal: UniversalSettings {
            icon_size: 56,
            theme,
            accent: AccentColor::Amber,
            glass: true,
            glass_frost: GlassFrost::Medium,
            click_mode: ClickMode::Double,
            hide_desktop_icons: true,
            ..UniversalSettings::default()
        },
        bentos: vec![b0, b1],
    };
    s.has_pin = true;
    s.admin_unlocked = true;
    s.active_bento_id = "bento-0".into();
    s.bento_title.replace_text("Games");
    s.mode = SettingsMode::Settings(tab);
}

type CloseHook = Arc<dyn Fn() + Send + Sync>;
static SETTINGS_CLOSE_HOOK: OnceLock<std::sync::Mutex<Option<CloseHook>>> = OnceLock::new();

fn register_settings_close_hook(cb: Arc<dyn Fn() + Send + Sync>) {
    if let Ok(mut g) = SETTINGS_CLOSE_HOOK.get_or_init(Default::default).lock() {
        *g = Some(cb);
    }
}

fn fire_settings_close_hook() {
    let cb = SETTINGS_CLOSE_HOOK
        .get_or_init(Default::default)
        .lock()
        .ok()
        .and_then(|mut g| g.take());
    if let Some(f) = cb {
        f();
    }
}

/// Headless-only settings app spec (used exclusively by `--snap` / `--tree` verification).
pub fn make_headless_app() -> (App<SettingsState>, AppHandle<SettingsState>) {
    let spec = AppSpec {
        on_key: Some(on_key),
        scenes: SCENES,
        fonts: FONTS,
        families: FAMILIES,
        min_size: Some((360.0, 280.0)),
        ..AppSpec::new(
            "Deskpin Settings",
            (540.0, 680.0),
            SettingsState::default,
            settings_view,
        )
    };
    let app = App::new(spec).keep_running();
    let handle = app.handle();
    (app, handle)
}

pub fn make_headless_window_spec(app: App<SettingsState>) -> WindowSpec<SettingsState> {
    WindowSpec::from_app("settings", app).options(WindowOptions {
        transparent: false,
        borderless: false,
        always_on_top: false,
        visible: false,
        resizable: false,
        min_size: Some((360.0, 280.0)),
        ..Default::default()
    })
}

/// Live dynamic settings app — spawned lazily on demand and DESTROYED completely on close (0 MB RAM when closed!).
pub fn make_dynamic_app(
    size: (f32, f32),
    init: impl FnOnce() -> SettingsState + 'static,
    on_close_notify: impl Fn() + Send + Sync + 'static,
) -> (App<SettingsState>, AppHandle<SettingsState>) {
    let spec = AppSpec {
        on_key: Some(on_key),
        scenes: &[],
        fonts: FONTS,
        families: FAMILIES,
        min_size: Some((360.0, 280.0)),
        ..AppSpec::new(
            "Deskpin Settings",
            size,
            SettingsState::default,
            settings_view,
        )
    };
    register_settings_close_hook(Arc::new(on_close_notify));
    let app = App::new(spec)
        .init(init)
        .on_close(|_, _| fire_settings_close_hook());
    let handle = app.handle();
    (app, handle)
}

pub fn make_dynamic_window_spec(
    app: App<SettingsState>,
    position: (i32, i32),
) -> WindowSpec<SettingsState> {
    WindowSpec::from_app("settings", app).options(WindowOptions {
        transparent: false,
        borderless: false,
        always_on_top: false,
        visible: true,
        resizable: false,
        position: Some(position),
        min_size: Some((360.0, 280.0)),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(state: SettingsState, size: (f32, f32)) -> rune::Runtime<SettingsState> {
        let env = rune::Env {
            system_dark: state.config.universal.theme.is_dark(),
            scale: 1.0,
        };
        let mut rt = rune::Runtime::new(state, settings_view, size, env);
        rt.frame(0.0);
        rt
    }

    #[test]
    fn settings_tabs_and_pin_modals_render_controls_and_validate_pin() {
        let mut s = SettingsState::default();
        setup_settings_scene(&mut s, ThemeMode::Dark, SettingsTab::Universal);
        let rt = render(s, (520.0, 620.0));
        assert!(rt.find("settings-tabs").is_some());
        assert!(rt.find("univ-size-val").is_some());
        assert!(rt.find("reset-all-universal").is_some());

        let mut pin_s = SettingsState {
            mode: SettingsMode::PinSetup,
            ..SettingsState::default()
        };
        pin_s.pin_input.replace_text("1234");
        pin_s.pin_confirm.replace_text("9999");
        let mut tx = Tx::default();
        submit_pin_setup(&mut pin_s, &mut tx);
        assert!(pin_s.pin_error.as_deref().unwrap().contains("not match"));
        let rt_pin = render(pin_s, (420.0, 380.0));
        assert!(rt_pin.find("pin-error").is_some());
    }
}
