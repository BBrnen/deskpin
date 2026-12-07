//! Deskpin configuration model, Universal + Per-Bento inheritance, and boundary validation.

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

pub const CONFIG_VERSION: u32 = 1;
pub const MAX_BENTOS: usize = 8;
pub const MAX_SHORTCUTS_PER_BENTO: usize = 200;

pub const MIN_ICON_SIZE: u32 = 32;
pub const MAX_ICON_SIZE: u32 = 96;
pub const DEFAULT_ICON_SIZE: u32 = 56;
pub const ICON_SIZE_STEP: u32 = 8;
pub const ICON_SIZE_PRESETS: [u32; 5] = [40, 48, 56, 64, 80];

pub const MIN_BENTO_W: u32 = 320;
pub const MIN_BENTO_H: u32 = 220;
pub const MAX_BENTO_W: u32 = 1920;
pub const MAX_BENTO_H: u32 = 1200;
pub const DEFAULT_BENTO_W: u32 = 720;
pub const DEFAULT_BENTO_H: u32 = 480;

pub const MAX_TITLE_CHARS: usize = 80;
pub const MAX_PATH_CHARS: usize = 512;
pub const MAX_ARGS_CHARS: usize = 512;

/// Default Admin inactivity auto-relock timeout in minutes (adjustable `0..=60`, `0` = Off).
pub const DEFAULT_ADMIN_RELOCK_MINS: u32 = 5;
pub const MAX_ADMIN_RELOCK_MINS: u32 = 60;
pub const ADMIN_RELOCK_PRESETS: [u32; 7] = [0, 1, 2, 5, 10, 15, 30];

/// Default per-shortcut launch cooldown in seconds (adjustable `0..=60`, `0` = Off).
pub const DEFAULT_LAUNCH_COOLDOWN_SECS: u32 = 10;
pub const MAX_LAUNCH_COOLDOWN_SECS: u32 = 60;
pub const LAUNCH_COOLDOWN_PRESETS: [u32; 5] = [0, 5, 10, 15, 30];

/// Default Bento drag/resize snap grid in pixels (`0` = Off, `8..=64` when enabled).
pub const DEFAULT_SNAP_GRID_PX: u32 = 16;
pub const MAX_SNAP_GRID_PX: u32 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccentColor {
    #[default]
    Amber,
    Emerald,
    Blue,
    Slate,
    Rose,
    Violet,
}

impl AccentColor {
    pub const ALL: [Self; 6] = [
        Self::Amber,
        Self::Emerald,
        Self::Blue,
        Self::Slate,
        Self::Rose,
        Self::Violet,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Amber => "Amber",
            Self::Emerald => "Emerald",
            Self::Blue => "Blue",
            Self::Slate => "Slate",
            Self::Rose => "Rose",
            Self::Violet => "Violet",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlassFrost {
    Subtle,
    #[default]
    Medium,
    Deep,
}

impl GlassFrost {
    pub const ALL: [Self; 3] = [Self::Subtle, Self::Medium, Self::Deep];

    pub fn label(self) -> &'static str {
        match self {
            Self::Subtle => "Subtle",
            Self::Medium => "Medium",
            Self::Deep => "Deep",
        }
    }

    /// Separable 3-pass box-blur radius on 1/4-resolution wallpaper slices (~equivalent to
    /// 14 / 22 / 32 pt Gaussian blur at full resolution with zero GPU pyramid RAM).
    pub fn cpu_blur_radius(self) -> u32 {
        match self {
            Self::Subtle => 3,
            Self::Medium => 5,
            Self::Deep => 8,
        }
    }

    /// Frosted surface tint alpha for Dark / Light mode.
    pub fn tint_alpha(self, dark: bool) -> f32 {
        match (self, dark) {
            (Self::Subtle, true) => 0.48,
            (Self::Medium, true) => 0.64,
            (Self::Deep, true) => 0.78,
            (Self::Subtle, false) => 0.56,
            (Self::Medium, false) => 0.72,
            (Self::Deep, false) => 0.84,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickMode {
    Single,
    #[default]
    Double,
}

impl ClickMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Single => "Single click",
            Self::Double => "Double click",
        }
    }
}

/// Visual settings shared by `UniversalSettings` and each Bento's `overrides`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BentoStyle {
    pub icon_size: u32,
    pub theme: ThemeMode,
    pub accent: AccentColor,
    pub glass: bool,
    pub glass_frost: GlassFrost,
}

impl Default for BentoStyle {
    fn default() -> Self {
        Self {
            icon_size: DEFAULT_ICON_SIZE,
            theme: ThemeMode::Dark,
            accent: AccentColor::Amber,
            glass: true,
            glass_frost: GlassFrost::Medium,
        }
    }
}

impl BentoStyle {
    pub fn sanitize(&mut self) {
        self.icon_size = clamp_icon_size(self.icon_size);
    }
}

/// Clamps an icon size to `32..=96` and snaps to clean 8px increments.
pub fn clamp_icon_size(size: u32) -> u32 {
    let clamped = size.clamp(MIN_ICON_SIZE, MAX_ICON_SIZE);
    let offset = clamped - MIN_ICON_SIZE;
    MIN_ICON_SIZE + ((offset + ICON_SIZE_STEP / 2) / ICON_SIZE_STEP) * ICON_SIZE_STEP
}

/// Global settings applied to all Bentos with `use_universal = true`, plus global launch/desktop options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UniversalSettings {
    pub icon_size: u32,
    pub theme: ThemeMode,
    pub accent: AccentColor,
    pub glass: bool,
    pub glass_frost: GlassFrost,
    pub click_mode: ClickMode,
    pub hide_desktop_icons: bool,
    pub admin_relock_mins: u32,
    pub launch_cooldown_secs: u32,
    pub cooldown_shake: bool,
    pub snap_grid_px: u32,
    pub auto_capture_desktop: bool,
    pub clean_temp_shortcuts_on_exit: bool,
}

impl Default for UniversalSettings {
    fn default() -> Self {
        Self {
            icon_size: DEFAULT_ICON_SIZE,
            theme: ThemeMode::Dark,
            accent: AccentColor::Amber,
            glass: true,
            glass_frost: GlassFrost::Medium,
            click_mode: ClickMode::Double,
            hide_desktop_icons: true,
            admin_relock_mins: DEFAULT_ADMIN_RELOCK_MINS,
            launch_cooldown_secs: DEFAULT_LAUNCH_COOLDOWN_SECS,
            cooldown_shake: true,
            snap_grid_px: DEFAULT_SNAP_GRID_PX,
            auto_capture_desktop: true,
            clean_temp_shortcuts_on_exit: true,
        }
    }
}

impl UniversalSettings {
    pub fn style(&self) -> BentoStyle {
        BentoStyle {
            icon_size: clamp_icon_size(self.icon_size),
            theme: self.theme,
            accent: self.accent,
            glass: self.glass,
            glass_frost: self.glass_frost,
        }
    }

    pub fn sanitize(&mut self) {
        self.icon_size = clamp_icon_size(self.icon_size);
        self.admin_relock_mins = self.admin_relock_mins.min(MAX_ADMIN_RELOCK_MINS);
        self.launch_cooldown_secs = self.launch_cooldown_secs.min(MAX_LAUNCH_COOLDOWN_SECS);
        if self.snap_grid_px != 0 {
            self.snap_grid_px = self.snap_grid_px.clamp(8, MAX_SNAP_GRID_PX);
        }
    }
}

/// One pinned application / game / URL shortcut inside a Bento.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutEntry {
    pub id: String,
    pub title: String,
    pub target: String,
    #[serde(default)]
    pub args: String,
    #[serde(default)]
    pub workdir: String,
    #[serde(default)]
    pub vault_file: Option<String>,
    #[serde(default)]
    pub icon_file: Option<String>,
}

impl ShortcutEntry {
    pub fn validate(&self) -> Result<()> {
        if !is_safe_id(&self.id) {
            bail!("invalid shortcut id {:?}", self.id);
        }
        check_len("shortcut title", self.title.trim(), 1, MAX_TITLE_CHARS)?;
        check_len("shortcut target", self.target.trim(), 1, MAX_PATH_CHARS)?;
        check_len("shortcut args", &self.args, 0, MAX_ARGS_CHARS)?;
        check_len("shortcut workdir", &self.workdir, 0, MAX_PATH_CHARS)?;
        if let Some(v) = &self.vault_file
            && !is_safe_filename(v)
        {
            bail!("invalid vault_file {:?}", v);
        }
        if let Some(i) = &self.icon_file
            && !is_safe_filename(i)
        {
            bail!("invalid icon_file {:?}", i);
        }
        Ok(())
    }
}

/// One independent rounded desktop Bento window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BentoConfig {
    pub id: String,
    pub title: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub use_universal: bool,
    pub overrides: BentoStyle,
    pub shortcuts: Vec<ShortcutEntry>,
}

impl Default for BentoConfig {
    fn default() -> Self {
        Self {
            id: "bento-0".into(),
            title: "Games".into(),
            x: 64,
            y: 64,
            width: DEFAULT_BENTO_W,
            height: DEFAULT_BENTO_H,
            use_universal: true,
            overrides: BentoStyle::default(),
            shortcuts: Vec::new(),
        }
    }
}

impl BentoConfig {
    pub fn effective_style(&self, universal: &UniversalSettings) -> BentoStyle {
        if self.use_universal {
            universal.style()
        } else {
            let mut s = self.overrides;
            s.sanitize();
            s
        }
    }

    pub fn clamp_geometry(&mut self) {
        self.width = self.width.clamp(MIN_BENTO_W, MAX_BENTO_W);
        self.height = self.height.clamp(MIN_BENTO_H, MAX_BENTO_H);
        self.x = self.x.clamp(-16_384, 16_384);
        self.y = self.y.clamp(-16_384, 16_384);
    }

    pub fn validate(&self) -> Result<()> {
        if !is_safe_id(&self.id) {
            bail!("invalid bento id {:?}", self.id);
        }
        check_len("bento title", self.title.trim(), 1, MAX_TITLE_CHARS)?;
        if self.shortcuts.len() > MAX_SHORTCUTS_PER_BENTO {
            bail!("too many shortcuts in bento {:?}", self.title);
        }
        for s in &self.shortcuts {
            s.validate()?;
        }
        Ok(())
    }
}

/// Full configuration persisted atomically to `deskpin.toml` by `deskpin-service`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeskpinConfig {
    pub version: u32,
    pub admin_pin_hash: Option<String>,
    pub universal: UniversalSettings,
    pub bentos: Vec<BentoConfig>,
}

impl Default for DeskpinConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            admin_pin_hash: None,
            universal: UniversalSettings::default(),
            bentos: vec![BentoConfig::default()],
        }
    }
}

impl DeskpinConfig {
    pub fn sanitize_and_validate(&mut self) -> Result<()> {
        self.version = CONFIG_VERSION;
        self.universal.sanitize();
        if self.bentos.is_empty() {
            self.bentos.push(BentoConfig::default());
        }
        if self.bentos.len() > MAX_BENTOS {
            bail!("at most {MAX_BENTOS} bentos are allowed");
        }
        let mut seen = std::collections::HashSet::new();
        for b in &mut self.bentos {
            b.clamp_geometry();
            b.overrides.sanitize();
            b.validate()?;
            if !seen.insert(b.id.clone()) {
                bail!("duplicate bento id {:?}", b.id);
            }
        }
        Ok(())
    }

    /// Public view sent over the Named Pipe to `deskpin-ui.exe` — omits `admin_pin_hash`.
    pub fn to_public(&self) -> DeskpinConfigPublic {
        DeskpinConfigPublic {
            universal: self.universal,
            bentos: self.bentos.clone(),
        }
    }
}

/// Sanitized config broadcast to the UI process (never includes the Argon2 PIN hash).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DeskpinConfigPublic {
    pub universal: UniversalSettings,
    pub bentos: Vec<BentoConfig>,
}

pub fn is_safe_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Validates a plain filename (no directory separators, no `..`, no drive letters).
pub fn is_safe_filename(name: &str) -> bool {
    (1..=96).contains(&name.len())
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

pub fn check_len(field: &str, text: &str, min: usize, max: usize) -> Result<()> {
    let n = text.chars().count();
    if n < min || n > max {
        bail!("{field} must be {min} to {max} characters");
    }
    Ok(())
}

/// Clamps a physical-pixel rectangle `(x, y, w, h)` so it remains visible inside `work_area`.
pub fn clamp_to_work_area(
    work: (i32, i32, i32, i32),
    x: i32,
    y: i32,
    w: u32,
    h: u32,
) -> (i32, i32, u32, u32) {
    let work_w = (work.2 - work.0).max(MIN_BENTO_W as i32) as u32;
    let work_h = (work.3 - work.1).max(MIN_BENTO_H as i32) as u32;
    let w = w.clamp(MIN_BENTO_W, work_w.min(MAX_BENTO_W));
    let h = h.clamp(MIN_BENTO_H, work_h.min(MAX_BENTO_H));
    let max_x = (work.2 - w as i32).max(work.0);
    let max_y = (work.3 - h as i32).max(work.1);
    (x.clamp(work.0, max_x), y.clamp(work.1, max_y), w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn universal_and_per_bento_override_inheritance() {
        let universal = UniversalSettings {
            icon_size: 64,
            theme: ThemeMode::Light,
            accent: AccentColor::Emerald,
            glass: false,
            glass_frost: GlassFrost::Deep,
            click_mode: ClickMode::Single,
            hide_desktop_icons: true,
            ..UniversalSettings::default()
        };
        let mut bento = BentoConfig {
            use_universal: true,
            overrides: BentoStyle {
                icon_size: 40,
                theme: ThemeMode::Dark,
                accent: AccentColor::Rose,
                glass: true,
                glass_frost: GlassFrost::Subtle,
            },
            ..Default::default()
        };
        assert_eq!(bento.effective_style(&universal), universal.style());
        bento.use_universal = false;
        assert_eq!(bento.effective_style(&universal), bento.overrides);
    }

    #[test]
    fn v1_toml_loads_with_v2_universal_defaults() {
        let legacy = "version = 1\n[universal]\nicon_size = 48\nhide_desktop_icons = false\n";
        let mut decoded: DeskpinConfig = toml::from_str(legacy).unwrap();
        decoded.sanitize_and_validate().unwrap();
        assert_eq!(decoded.universal.icon_size, 48);
        assert!(!decoded.universal.hide_desktop_icons);
        assert_eq!(
            decoded.universal.admin_relock_mins,
            DEFAULT_ADMIN_RELOCK_MINS
        );
        assert_eq!(
            decoded.universal.launch_cooldown_secs,
            DEFAULT_LAUNCH_COOLDOWN_SECS
        );
        assert!(decoded.universal.cooldown_shake);
        assert_eq!(decoded.universal.snap_grid_px, DEFAULT_SNAP_GRID_PX);
        assert!(decoded.universal.auto_capture_desktop);
        assert!(decoded.universal.clean_temp_shortcuts_on_exit);
    }

    #[test]
    fn icon_size_clamps_and_snaps_to_8px_steps() {
        assert_eq!(clamp_icon_size(12), 32);
        assert_eq!(clamp_icon_size(32), 32);
        assert_eq!(clamp_icon_size(37), 40);
        assert_eq!(clamp_icon_size(56), 56);
        assert_eq!(clamp_icon_size(96), 96);
        assert_eq!(clamp_icon_size(256), 96);
    }

    #[test]
    fn safe_filename_rejects_traversal() {
        assert!(is_safe_filename("ab12cd34.png"));
        assert!(is_safe_filename("game_01.lnk"));
        for bad in [
            "",
            ".hidden",
            "../evil.png",
            "a\\b.png",
            "a/b.png",
            "C:evil.png",
            "a..b.png",
        ] {
            assert!(!is_safe_filename(bad), "{bad}");
        }
    }

    #[test]
    fn toml_round_trip_preserves_full_config() {
        let mut cfg = DeskpinConfig::default();
        cfg.bentos[0].shortcuts.push(ShortcutEntry {
            id: "val-01".into(),
            title: "Valorant".into(),
            target: r"C:\Riot Games\Riot Client\RiotClientServices.exe".into(),
            args: "--launch-product=valorant --launch-patchline=live".into(),
            workdir: r"C:\Riot Games\Riot Client".into(),
            vault_file: Some("val-01.lnk".into()),
            icon_file: Some("val-01.png".into()),
        });
        let raw = toml::to_string_pretty(&cfg).unwrap();
        let mut decoded: DeskpinConfig = toml::from_str(&raw).unwrap();
        decoded.sanitize_and_validate().unwrap();
        assert_eq!(decoded, cfg);
    }
}
