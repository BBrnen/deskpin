//! Reusable Deskpin UI primitives.
//! Every text input explicitly sets `.caret(t.foreground, selection)` and `.label(...)` so Light
//! mode never loses its caret and screen readers announce every field cleanly.

use rune::{Color, Cursor, El, Icon, TextEdit, Tx, col, el, icon, row, text, text_input};

use super::{Palette, R_FULL, R_LG, R_MD, R_XL, icons, ty};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BtnVariant {
    #[default]
    Primary,
    Outline,
    Secondary,
    Ghost,
    Destructive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BtnSize {
    Xs,
    Sm,
    #[default]
    Md,
    IconSm,
    IconXs,
}

type PressTx<S> = Box<dyn Fn(&mut S, &mut Tx)>;

pub struct DpButton<S: 'static> {
    key: Option<String>,
    label: String,
    tooltip: Option<String>,
    icon: Option<&'static Icon>,
    variant: BtnVariant,
    size: BtnSize,
    disabled: bool,
    default_button: bool,
    on_press: Option<PressTx<S>>,
}

impl<S: 'static> DpButton<S> {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            key: None,
            label: label.into(),
            tooltip: None,
            icon: None,
            variant: BtnVariant::Primary,
            size: BtnSize::Md,
            disabled: false,
            default_button: false,
            on_press: None,
        }
    }

    pub fn key(mut self, k: impl Into<String>) -> Self {
        self.key = Some(k.into());
        self
    }

    pub fn tooltip(mut self, tip: impl Into<String>) -> Self {
        self.tooltip = Some(tip.into());
        self
    }

    pub fn icon(mut self, i: &'static Icon) -> Self {
        self.icon = Some(i);
        self
    }

    pub fn variant(mut self, v: BtnVariant) -> Self {
        self.variant = v;
        self
    }

    pub fn size(mut self, s: BtnSize) -> Self {
        self.size = s;
        self
    }

    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    pub fn default_button(mut self) -> Self {
        self.default_button = true;
        self
    }

    pub fn on_press(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_press = Some(Box::new(move |s, _| f(s)));
        self
    }

    pub fn on_press_tx(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.on_press = Some(Box::new(f));
        self
    }

    pub fn build(self, t: &Palette) -> El {
        let (fill, fg, border, hover, press) = match self.variant {
            BtnVariant::Primary => (
                t.primary,
                t.primary_foreground,
                None,
                t.primary_foreground.alpha(0.14),
                t.primary_foreground.alpha(0.22),
            ),
            BtnVariant::Outline => (
                if t.dark {
                    t.card.alpha(0.55)
                } else {
                    t.background.alpha(0.88)
                },
                t.foreground,
                Some(t.border),
                t.hover,
                t.pressed,
            ),
            BtnVariant::Secondary => (
                t.secondary,
                t.secondary_foreground,
                Some(t.border),
                t.hover,
                t.pressed,
            ),
            BtnVariant::Ghost => (
                Color::TRANSPARENT,
                t.muted_foreground,
                None,
                t.hover,
                t.pressed,
            ),
            BtnVariant::Destructive => (
                t.destructive_bg,
                t.destructive,
                Some(t.destructive.alpha(0.28)),
                t.destructive_hover,
                t.destructive.alpha(0.36),
            ),
        };
        let (h, px, gap, font, icon_sz, square) = match self.size {
            BtnSize::Xs => (26.0, 10.0, 5.0, ty::XS, 13.0, false),
            BtnSize::Sm => (32.0, 12.0, 6.0, ty::SM_MED, 14.0, false),
            BtnSize::Md => (36.0, 14.0, 7.0, ty::SM_MED, 15.0, false),
            BtnSize::IconSm => (30.0, 0.0, 0.0, ty::SM_MED, 15.0, true),
            BtnSize::IconXs => (24.0, 0.0, 0.0, ty::XS, 13.0, true),
        };
        let mut e = row()
            .role("button")
            .label(self.label.clone())
            .no_window_drag()
            .h(h)
            .radius(R_MD)
            .continuous_corners()
            .fill(fill)
            .center()
            .gap(gap)
            .focus_ring(2.0, 2.0, t.ring.alpha(0.55));
        if square {
            e = e.w(h);
        } else {
            e = e.px(px);
        }
        if let Some(k) = self.key {
            e = e.key(k);
        }
        if let Some(tip) = self.tooltip {
            e = e.help(tip);
        }
        if let Some(bc) = border {
            e = e.border(1.0, bc);
        }
        if let Some(ic) = self.icon {
            e = e.child(icon(ic, icon_sz).color(fg).a11y_hidden());
        }
        if !square && !self.label.is_empty() {
            let mut lbl = text(self.label).font(font).color(fg).a11y_hidden();
            if self.variant == BtnVariant::Ghost && !self.disabled {
                lbl = lbl.group_color(t.foreground);
            }
            e = e.child(lbl);
        }
        if self.disabled {
            e = e.disabled(true).focusable(false).dim(0.45);
        } else {
            e = e
                .focusable(true)
                .cursor(Cursor::Pointer)
                .hover(hover)
                .press(press)
                .press_scale(0.97)
                .token_motion(rune::tok::motion::SNAPPY);
            if self.default_button {
                e = e.default_button();
            }
            if let Some(cb) = self.on_press {
                e = e.on_press_tx(move |s: &mut S, tx: &mut Tx| cb(s, tx));
            }
        }
        e
    }
}

type InputChange<S> = Box<dyn Fn(&mut S, &mut Tx)>;

/// Single-line input with concentric `R_MD` corners, generous `12pt` horizontal clearance,
/// explicit accessible `.label(...)`, and theme-aware `.caret(t.foreground, selection)`.
pub struct DpInput<S: 'static> {
    key: String,
    label: String,
    placeholder: String,
    icon: Option<&'static Icon>,
    secure: bool,
    mono: bool,
    compact: bool,
    width: Option<f32>,
    invalid: bool,
    get: fn(&S) -> &TextEdit,
    get_mut: fn(&mut S) -> &mut TextEdit,
    on_submit: Option<InputChange<S>>,
}

impl<S: 'static> DpInput<S> {
    pub fn new(
        key: impl Into<String>,
        get: fn(&S) -> &TextEdit,
        get_mut: fn(&mut S) -> &mut TextEdit,
    ) -> Self {
        let key_s = key.into();
        Self {
            label: key_s.clone(),
            key: key_s,
            placeholder: String::new(),
            icon: None,
            secure: false,
            mono: false,
            compact: false,
            width: None,
            invalid: false,
            get,
            get_mut,
            on_submit: None,
        }
    }

    pub fn label(mut self, l: impl Into<String>) -> Self {
        self.label = l.into();
        self
    }

    pub fn placeholder(mut self, p: impl Into<String>) -> Self {
        self.placeholder = p.into();
        self
    }

    pub fn icon(mut self, i: &'static Icon) -> Self {
        self.icon = Some(i);
        self
    }

    pub fn secure(mut self) -> Self {
        self.secure = true;
        self
    }

    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }

    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }

    pub fn invalid(mut self, on: bool) -> Self {
        self.invalid = on;
        self
    }

    pub fn on_submit(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.on_submit = Some(Box::new(f));
        self
    }

    pub fn build(self, t: &Palette, state: &S) -> El {
        let edit = (self.get)(state);
        let focused = edit.focused;
        let h = if self.compact { 30.0 } else { 36.0 };
        let font = if self.mono { ty::MONO } else { ty::BODY };
        let selection = t.primary.alpha(if t.dark { 0.38 } else { 0.24 });
        let border = if self.invalid {
            t.destructive
        } else if focused {
            t.ring
        } else {
            t.input
        };
        let mut field = text_input(edit, font)
            .single_line()
            .key(format!("{}-input", self.key))
            .label(self.label)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .color(t.foreground)
            .placeholder(self.placeholder, t.muted_foreground.alpha(0.75))
            .caret(t.foreground, selection)
            .on_edit(self.get_mut);
        if self.secure || edit.is_secure() {
            field = field.secure();
        }
        if let Some(cb) = self.on_submit {
            field = field.on_submit(move |s: &mut S, tx: &mut Tx| cb(s, tx));
        }
        let inner = row()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .center_y()
            .clip_rounded(0.0)
            .child(field);
        let mut frame = row()
            .key(self.key)
            .role("textbox")
            .no_window_drag()
            .h(h)
            .px(12.0)
            .gap(8.0)
            .radius(R_MD)
            .continuous_corners()
            .fill(t.input_bg)
            .border(if focused || self.invalid { 1.5 } else { 1.0 }, border)
            .center_y();
        frame = match self.width {
            Some(w) => frame.w(w),
            None => frame.w_full(),
        };
        if let Some(ic) = self.icon {
            frame = frame.child(icon(ic, 14.0).color(t.muted_foreground).a11y_hidden());
        }
        frame.child(inner)
    }
}

pub fn badge(t: &Palette, label: impl Into<String>, accent: bool) -> El {
    let (fill, fg, border) = if accent {
        (
            t.primary_highlight.alpha(if t.dark { 0.16 } else { 0.14 }),
            if t.dark {
                t.primary_highlight
            } else {
                t.primary
            },
            t.primary_highlight.alpha(0.32),
        )
    } else {
        (t.secondary, t.muted_foreground, t.border)
    };
    row()
        .h(22.0)
        .px(8.0)
        .gap(5.0)
        .radius(R_FULL)
        .fill(fill)
        .border(1.0, border)
        .center_y()
        .child(text(label.into()).font(ty::XS).color(fg))
}

pub fn switch<S: 'static>(
    t: &Palette,
    key: impl Into<String>,
    checked: bool,
    a11y_label: impl Into<String>,
    disabled: bool,
    on_toggle: impl Fn(&mut S) + 'static,
) -> El {
    let label_s = a11y_label.into();
    let track_fill = if checked { t.primary } else { t.input };
    let thumb_fill = if checked {
        t.primary_foreground
    } else {
        t.foreground
    };
    let thumb_x = if checked { 20.0 } else { 2.0 };
    let thumb = el()
        .key("thumb")
        .absolute(thumb_x, 2.0)
        .size(18.0, 16.0)
        .radius(R_FULL)
        .fill(thumb_fill);
    let track = el()
        .key("track")
        .size(40.0, 20.0)
        .radius(R_FULL)
        .fill(track_fill)
        .child(thumb);
    let r = row()
        .key(key)
        .role("switch")
        .checked(checked)
        .label(label_s)
        .center_y()
        .child(track);
    if disabled {
        r.disabled(true).dim(0.45)
    } else {
        r.focusable(true)
            .cursor(Cursor::Pointer)
            .on_press(on_toggle)
    }
}

pub fn segmented<S: 'static>(
    t: &Palette,
    key: impl Into<String>,
    labels: &[&str],
    selected: usize,
    on_pick: impl Fn(&mut S, usize) + Clone + 'static,
) -> El {
    let mut root = row()
        .key(key)
        .role("radiogroup")
        .w_full()
        .h(34.0)
        .padding(3.0)
        .gap(2.0)
        .radius(R_MD)
        .fill(t.muted)
        .border(1.0, t.border)
        .center_y();
    for (i, &lbl) in labels.iter().enumerate() {
        let on = i == selected;
        let fg = if on { t.foreground } else { t.muted_foreground };
        let mut seg = row()
            .key(format!("seg-{i}"))
            .role("radio")
            .label(lbl)
            .grow(1.0)
            .shrink()
            .h(26.0)
            .px(10.0)
            .radius(R_MD - 2.0)
            .center()
            .child(text(lbl).font(ty::SM_MED).color(fg).truncate());
        if on {
            seg = seg
                .fill(if t.dark { t.card } else { t.background })
                .border(1.0, t.border);
        } else {
            let pick = on_pick.clone();
            seg = seg
                .focusable(true)
                .cursor(Cursor::Pointer)
                .hover(t.hover)
                .on_press(move |s: &mut S| pick(s, i));
        }
        root = root.child(seg);
    }
    root
}

pub fn alert(
    t: &Palette,
    key: impl Into<String>,
    body: impl Into<String>,
    destructive: bool,
) -> El {
    let (fill, border, fg, ic) = if destructive {
        (
            t.destructive_bg,
            t.destructive.alpha(0.32),
            t.destructive,
            &icons::ALERT,
        )
    } else {
        (t.secondary, t.border, t.foreground, &icons::INFO)
    };
    row()
        .key(key)
        .w_full()
        .px(12.0)
        .py(9.0)
        .gap(8.0)
        .radius(R_LG)
        .continuous_corners()
        .fill(fill)
        .border(1.0, border)
        .items_start()
        .child(el().pt(2.0).child(icon(ic, 14.0).color(fg)))
        .child(
            text(body.into())
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .wrap()
                .font(ty::SM)
                .color(fg),
        )
}

pub fn separator(t: &Palette) -> El {
    el().w_full().h(1.0).fill(t.border)
}

pub fn field_block(t: &Palette, label: &str, input: El) -> El {
    col()
        .w_full()
        .gap(5.0)
        .child(
            text(label.to_owned())
                .font(ty::XS)
                .color(t.muted_foreground),
        )
        .child(input)
}

/// Overlay confirmation dialog rendered inside a Bento or Settings window.
#[allow(clippy::too_many_arguments)]
pub fn confirm_overlay<S: 'static>(
    t: &Palette,
    key: &str,
    title: impl Into<String>,
    message: impl Into<String>,
    confirm_label: impl Into<String>,
    destructive: bool,
    on_cancel: impl Fn(&mut S) + Clone + 'static,
    on_confirm: impl Fn(&mut S) + 'static,
) -> El {
    let cancel_btn = DpButton::new("Cancel")
        .key(format!("{key}-cancel"))
        .variant(BtnVariant::Outline)
        .size(BtnSize::Sm)
        .on_press(on_cancel.clone())
        .build(t);
    let ok_btn = DpButton::new(confirm_label)
        .key(format!("{key}-confirm"))
        .variant(if destructive {
            BtnVariant::Destructive
        } else {
            BtnVariant::Primary
        })
        .size(BtnSize::Sm)
        .on_press(on_confirm)
        .build(t);
    let panel = col()
        .key(format!("{key}-dialog"))
        .role("dialog")
        .w_full()
        .max_w(360.0)
        .padding(20.0)
        .gap(12.0)
        .radius(R_XL)
        .continuous_corners()
        .fill(t.popover)
        .border(1.0, t.border)
        .box_shadow(t.shadow_dialog())
        .child(text(title.into()).font(ty::H2).color(t.foreground))
        .child(
            text(message.into())
                .w_full()
                .wrap()
                .font(ty::SM)
                .color(t.muted_foreground),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .justify_end()
                .child(cancel_btn)
                .child(ok_btn),
        )
        .modal(true, on_cancel)
        .modal_click_outside(true);

    el().key(format!("{key}-scrim"))
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .radius(R_XL)
        .clip_rounded(R_XL)
        .fill(t.scrim)
        .padding(16.0)
        .center()
        .child(panel)
}
