//! Local-only length-prefixed JSON Named Pipe protocol between `deskpin-service.exe` and `deskpin-ui.exe`.

use std::io;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

#[cfg(windows)]
pub mod windows;

use crate::auth::pin_ok;
use crate::config::{
    BentoStyle, DeskpinConfigPublic, MAX_ARGS_CHARS, MAX_BENTOS, MAX_PATH_CHARS, MAX_TITLE_CHARS,
    UniversalSettings, is_safe_id,
};

pub const VERSION: u32 = 2;

/// Fits a full `State` snapshot (8 Bentos) or `ImportShortcut` (96x96 PNG icon + .lnk vault file).
pub const MAX_FRAME_BYTES: usize = 512 * 1024;
pub const MAX_B64_VAULT_CHARS: usize = 180 * 1024;
pub const MAX_B64_ICON_CHARS: usize = 360 * 1024;
pub const MAX_NOTICE_CHARS: usize = 500;
pub const MAX_TEMP_SHORTCUTS: usize = 48;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BentoGeometry {
    pub bento_id: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Ephemeral session-only shortcut captured from the Desktop during this session (never persisted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TempShortcut {
    pub id: String,
    pub title: String,
    pub source_path: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub args: String,
    #[serde(default)]
    pub workdir: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum UiMsg {
    Hello {
        protocol: u32,
    },
    SetInitialPin {
        protocol: u32,
        pin: String,
    },
    UnlockAdmin {
        protocol: u32,
        pin: String,
    },
    LockAdmin {
        protocol: u32,
    },
    /// Resets the 5-minute Admin inactivity auto-relock timer.
    AdminActivity {
        protocol: u32,
    },
    UpdateUniversal {
        protocol: u32,
        universal: UniversalSettings,
    },
    ResetAllToUniversal {
        protocol: u32,
    },
    CreateBento {
        protocol: u32,
        title: String,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
    UpdateBento {
        protocol: u32,
        bento_id: String,
        title: String,
        use_universal: bool,
        overrides: BentoStyle,
    },
    SaveBentoGeometry {
        protocol: u32,
        bento_id: String,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
    SaveBentoLayout {
        protocol: u32,
        layouts: Vec<BentoGeometry>,
    },
    DeleteBento {
        protocol: u32,
        bento_id: String,
    },
    DismissTempShortcut {
        protocol: u32,
        temp_id: String,
    },
    DismissAllTempShortcuts {
        protocol: u32,
    },
    ImportShortcut {
        protocol: u32,
        bento_id: String,
        title: String,
        target: String,
        args: String,
        workdir: String,
        vault_ext: Option<String>,
        vault_b64: Option<String>,
        icon_png_b64: Option<String>,
    },
    EditShortcut {
        protocol: u32,
        from_bento_id: String,
        to_bento_id: String,
        shortcut_id: String,
        title: String,
        target: String,
        args: String,
        workdir: String,
    },
    MoveShortcut {
        protocol: u32,
        bento_id: String,
        shortcut_id: String,
        delta: i32,
    },
    RemoveShortcut {
        protocol: u32,
        bento_id: String,
        shortcut_id: String,
    },
    ToggleDesktopIcons {
        protocol: u32,
        hide: bool,
    },
    ScanDesktopClutter {
        protocol: u32,
    },
    CleanDesktopClutter {
        protocol: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServiceMsg {
    State {
        protocol: u32,
        config: DeskpinConfigPublic,
        data_dir: String,
        has_pin: bool,
        admin_unlocked: bool,
        effective_hide_desktop_icons: bool,
    },
    Notice {
        protocol: u32,
        id: u64,
        error: bool,
        text: String,
    },
    PinError {
        protocol: u32,
        id: u64,
        reason: String,
    },
    DesktopClutterCount {
        protocol: u32,
        id: u64,
        count: usize,
    },
    TempShortcuts {
        protocol: u32,
        shortcuts: Vec<TempShortcut>,
    },
}

pub trait PipeMessage: Serialize + DeserializeOwned {
    fn version(&self) -> u32;
    fn check(&self) -> io::Result<()> {
        Ok(())
    }
}

impl PipeMessage for UiMsg {
    fn version(&self) -> u32 {
        match self {
            Self::Hello { protocol }
            | Self::SetInitialPin { protocol, .. }
            | Self::UnlockAdmin { protocol, .. }
            | Self::LockAdmin { protocol }
            | Self::AdminActivity { protocol }
            | Self::UpdateUniversal { protocol, .. }
            | Self::ResetAllToUniversal { protocol }
            | Self::CreateBento { protocol, .. }
            | Self::UpdateBento { protocol, .. }
            | Self::SaveBentoGeometry { protocol, .. }
            | Self::SaveBentoLayout { protocol, .. }
            | Self::DeleteBento { protocol, .. }
            | Self::DismissTempShortcut { protocol, .. }
            | Self::DismissAllTempShortcuts { protocol }
            | Self::ImportShortcut { protocol, .. }
            | Self::EditShortcut { protocol, .. }
            | Self::MoveShortcut { protocol, .. }
            | Self::RemoveShortcut { protocol, .. }
            | Self::ToggleDesktopIcons { protocol, .. }
            | Self::ScanDesktopClutter { protocol }
            | Self::CleanDesktopClutter { protocol } => *protocol,
        }
    }

    fn check(&self) -> io::Result<()> {
        match self {
            Self::SetInitialPin { pin, .. } | Self::UnlockAdmin { pin, .. } => {
                if !pin_ok(pin) {
                    return Err(invalid("PIN must be 4 to 12 digits"));
                }
                Ok(())
            }
            Self::CreateBento { title, .. } => {
                chars("bento title", title.trim(), 1, MAX_TITLE_CHARS)
            }
            Self::UpdateBento {
                bento_id, title, ..
            } => {
                check_id("bento_id", bento_id)?;
                chars("bento title", title.trim(), 1, MAX_TITLE_CHARS)
            }
            Self::SaveBentoGeometry { bento_id, .. } | Self::DeleteBento { bento_id, .. } => {
                check_id("bento_id", bento_id)
            }
            Self::SaveBentoLayout { layouts, .. } => {
                if layouts.is_empty() || layouts.len() > MAX_BENTOS {
                    return Err(invalid("invalid layout count"));
                }
                for g in layouts {
                    check_id("bento_id", &g.bento_id)?;
                }
                Ok(())
            }
            Self::DismissTempShortcut { temp_id, .. } => check_id("temp_id", temp_id),
            Self::DismissAllTempShortcuts { .. } => Ok(()),
            Self::ImportShortcut {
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
                check_id("bento_id", bento_id)?;
                chars("title", title.trim(), 1, MAX_TITLE_CHARS)?;
                chars("target", target.trim(), 1, MAX_PATH_CHARS)?;
                chars("args", args, 0, MAX_ARGS_CHARS)?;
                chars("workdir", workdir, 0, MAX_PATH_CHARS)?;
                if let Some(ext) = vault_ext
                    && !matches!(ext.to_ascii_lowercase().as_str(), "lnk" | "url")
                {
                    return Err(invalid("vault_ext must be lnk or url"));
                }
                if let Some(b64) = vault_b64
                    && b64.len() > MAX_B64_VAULT_CHARS
                {
                    return Err(invalid("vault payload exceeds limit"));
                }
                if let Some(b64) = icon_png_b64
                    && b64.len() > MAX_B64_ICON_CHARS
                {
                    return Err(invalid("icon payload exceeds limit"));
                }
                Ok(())
            }
            Self::EditShortcut {
                from_bento_id,
                to_bento_id,
                shortcut_id,
                title,
                target,
                args,
                workdir,
                ..
            } => {
                check_id("from_bento_id", from_bento_id)?;
                check_id("to_bento_id", to_bento_id)?;
                check_id("shortcut_id", shortcut_id)?;
                chars("title", title.trim(), 1, MAX_TITLE_CHARS)?;
                chars("target", target.trim(), 1, MAX_PATH_CHARS)?;
                chars("args", args, 0, MAX_ARGS_CHARS)?;
                chars("workdir", workdir, 0, MAX_PATH_CHARS)
            }
            Self::MoveShortcut {
                bento_id,
                shortcut_id,
                delta,
                ..
            } => {
                check_id("bento_id", bento_id)?;
                check_id("shortcut_id", shortcut_id)?;
                if *delta != -1 && *delta != 1 {
                    return Err(invalid("delta must be -1 or 1"));
                }
                Ok(())
            }
            Self::RemoveShortcut {
                bento_id,
                shortcut_id,
                ..
            } => {
                check_id("bento_id", bento_id)?;
                check_id("shortcut_id", shortcut_id)
            }
            Self::Hello { .. }
            | Self::LockAdmin { .. }
            | Self::AdminActivity { .. }
            | Self::UpdateUniversal { .. }
            | Self::ResetAllToUniversal { .. }
            | Self::ToggleDesktopIcons { .. }
            | Self::ScanDesktopClutter { .. }
            | Self::CleanDesktopClutter { .. } => Ok(()),
        }
    }
}

impl PipeMessage for ServiceMsg {
    fn version(&self) -> u32 {
        match self {
            Self::State { protocol, .. }
            | Self::Notice { protocol, .. }
            | Self::PinError { protocol, .. }
            | Self::DesktopClutterCount { protocol, .. }
            | Self::TempShortcuts { protocol, .. } => *protocol,
        }
    }

    fn check(&self) -> io::Result<()> {
        match self {
            Self::State { data_dir, .. } => chars("data_dir", data_dir, 1, MAX_PATH_CHARS),
            Self::Notice { text, .. } => chars("notice", text, 1, MAX_NOTICE_CHARS),
            Self::PinError { reason, .. } => chars("reason", reason, 1, MAX_NOTICE_CHARS),
            Self::DesktopClutterCount { .. } => Ok(()),
            Self::TempShortcuts { shortcuts, .. } => {
                if shortcuts.len() > MAX_TEMP_SHORTCUTS {
                    return Err(invalid("too many temporary shortcuts"));
                }
                for sc in shortcuts {
                    check_id("temp_id", &sc.id)?;
                    chars("title", sc.title.trim(), 1, MAX_TITLE_CHARS)?;
                    chars("source_path", sc.source_path.trim(), 1, MAX_PATH_CHARS)?;
                    chars("target", &sc.target, 0, MAX_PATH_CHARS)?;
                    chars("args", &sc.args, 0, MAX_ARGS_CHARS)?;
                    chars("workdir", &sc.workdir, 0, MAX_PATH_CHARS)?;
                }
                Ok(())
            }
        }
    }
}

fn invalid(why: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_string())
}

fn check_id(what: &str, id: &str) -> io::Result<()> {
    if !is_safe_id(id) {
        return Err(invalid(format!("invalid {what}")));
    }
    Ok(())
}

fn chars(what: &str, text: &str, min: usize, max: usize) -> io::Result<()> {
    let n = text.chars().count();
    if n < min || n > max {
        return Err(invalid(format!("{what} must be {min} to {max} characters")));
    }
    Ok(())
}

fn validate(msg: &impl PipeMessage) -> io::Result<()> {
    if msg.version() != VERSION {
        return Err(invalid("unsupported Deskpin local pipe protocol version"));
    }
    msg.check()
}

/// Checks frame length before allocating so an oversized or malicious header cannot exhaust memory.
pub async fn read<R: AsyncRead + Unpin, M: PipeMessage>(reader: &mut R) -> io::Result<M> {
    let size = reader.read_u32_le().await? as usize;
    if size == 0 || size > MAX_FRAME_BYTES {
        return Err(invalid("local pipe frame length out of bounds"));
    }
    let mut body = vec![0u8; size];
    reader.read_exact(&mut body).await?;
    let msg: M = serde_json::from_slice(&body).map_err(invalid)?;
    validate(&msg)?;
    Ok(msg)
}

pub async fn write<W: AsyncWrite + Unpin, M: PipeMessage>(
    writer: &mut W,
    msg: &M,
) -> io::Result<()> {
    validate(msg)?;
    let body = serde_json::to_vec(msg).map_err(invalid)?;
    if body.is_empty() || body.len() > MAX_FRAME_BYTES {
        return Err(invalid("local pipe frame length out of bounds"));
    }
    writer.write_u32_le(body.len() as u32).await?;
    writer.write_all(&body).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DeskpinConfig;

    #[tokio::test]
    async fn round_trip_and_rejects_bad_frames_and_versions() {
        let mut wire = Vec::new();
        let cfg = DeskpinConfig::default();
        let msgs = [
            ServiceMsg::State {
                protocol: VERSION,
                config: cfg.to_public(),
                data_dir: r"C:\ProgramData\Deskpin".into(),
                has_pin: true,
                admin_unlocked: false,
                effective_hide_desktop_icons: true,
            },
            ServiceMsg::Notice {
                protocol: VERSION,
                id: 1,
                error: false,
                text: "Saved settings.".into(),
            },
            ServiceMsg::PinError {
                protocol: VERSION,
                id: 2,
                reason: "Wrong PIN.".into(),
            },
            ServiceMsg::DesktopClutterCount {
                protocol: VERSION,
                id: 3,
                count: 12,
            },
            ServiceMsg::TempShortcuts {
                protocol: VERSION,
                shortcuts: vec![TempShortcut {
                    id: "tmp-01".into(),
                    title: "Apex Legends".into(),
                    source_path: r"C:\Users\Public\Desktop\Apex Legends.lnk".into(),
                    target: String::new(),
                    args: String::new(),
                    workdir: String::new(),
                }],
            },
        ];
        for m in &msgs {
            write(&mut wire, m).await.unwrap();
        }
        let mut slice = wire.as_slice();
        for m in msgs {
            assert_eq!(read::<_, ServiceMsg>(&mut slice).await.unwrap(), m);
        }
        assert!(slice.is_empty());

        // Round-trip v2 UiMsgs
        let mut ui_wire = Vec::new();
        let ui_msgs = [
            UiMsg::SaveBentoLayout {
                protocol: VERSION,
                layouts: vec![BentoGeometry {
                    bento_id: "bento-0".into(),
                    x: 64,
                    y: 64,
                    width: 720,
                    height: 480,
                }],
            },
            UiMsg::DismissTempShortcut {
                protocol: VERSION,
                temp_id: "tmp-01".into(),
            },
            UiMsg::DismissAllTempShortcuts { protocol: VERSION },
        ];
        for m in &ui_msgs {
            write(&mut ui_wire, m).await.unwrap();
        }
        let mut ui_slice = ui_wire.as_slice();
        for m in ui_msgs {
            assert_eq!(read::<_, UiMsg>(&mut ui_slice).await.unwrap(), m);
        }
        assert!(ui_slice.is_empty());

        // Oversized header fails immediately without reading body.
        for bad_len in [0u32, MAX_FRAME_BYTES as u32 + 1, u32::MAX] {
            let hdr = bad_len.to_le_bytes();
            assert_eq!(
                read::<_, UiMsg>(&mut hdr.as_slice())
                    .await
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }

        // Unknown field, stale v1 version, bad version, bad PIN, bad delta, empty layout all rejected.
        for body in [
            br#"{"type":"hello","protocol":2,"extra":true}"#.as_slice(),
            br#"{"type":"hello","protocol":1}"#,
            br#"{"type":"hello","protocol":99}"#,
            br#"{"type":"unlock_admin","protocol":2,"pin":"abc"}"#,
            br#"{"type":"move_shortcut","protocol":2,"bento_id":"bento-0","shortcut_id":"sc-1","delta":5}"#,
            br#"{"type":"save_bento_layout","protocol":2,"layouts":[]}"#,
        ] {
            let mut frame = (body.len() as u32).to_le_bytes().to_vec();
            frame.extend_from_slice(body);
            assert!(read::<_, UiMsg>(&mut frame.as_slice()).await.is_err());
        }
    }
}
