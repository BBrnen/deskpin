//! Pure-Rust shortcut file validation, display-name derivation, and `.url` INI parsing.
//! Win32 COM `.lnk` parsing and icon extraction build on top of these types in `crates/ui`.

use std::path::Path;

use anyhow::{Result, bail};

use crate::config::MAX_TITLE_CHARS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropKind {
    Lnk,
    Url,
    Exe,
}

/// Validates whether a file path is an importable shortcut target (`.lnk`, `.url`, or `.exe`).
pub fn classify_drop_path(path: &Path) -> Option<DropKind> {
    let ext = path.extension()?.to_str()?;
    if ext.eq_ignore_ascii_case("lnk") {
        Some(DropKind::Lnk)
    } else if ext.eq_ignore_ascii_case("url") {
        Some(DropKind::Url)
    } else if ext.eq_ignore_ascii_case("exe") {
        Some(DropKind::Exe)
    } else {
        None
    }
}

/// Derives a clean default tile display name from a dropped file's stem.
pub fn title_from_path(path: &Path) -> String {
    let raw = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("App");
    raw.chars().take(MAX_TITLE_CHARS).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUrlShortcut {
    pub url: String,
    pub icon_file: Option<String>,
    pub icon_index: i32,
}

/// Parses a Windows Internet Shortcut (`.url`) INI file (e.g. Steam `steam://rungameid/730`).
pub fn parse_url_shortcut(contents: &str) -> Result<ParsedUrlShortcut> {
    let mut in_section = false;
    let mut url: Option<String> = None;
    let mut icon_file: Option<String> = None;
    let mut icon_index: i32 = 0;

    for raw_line in contents.lines() {
        let line = raw_line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_section = line[1..line.len() - 1].eq_ignore_ascii_case("InternetShortcut");
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("URL") && !val.is_empty() {
                url = Some(val.to_owned());
            } else if key.eq_ignore_ascii_case("IconFile") && !val.is_empty() {
                icon_file = Some(val.to_owned());
            } else if key.eq_ignore_ascii_case("IconIndex")
                && let Ok(idx) = val.parse::<i32>()
            {
                icon_index = idx;
            }
        }
    }

    let Some(url) = url else {
        bail!("missing URL= entry in [InternetShortcut]");
    };
    if !is_allowed_url_scheme(&url) {
        bail!("unsupported URL scheme in .url file: {url:?}");
    }
    Ok(ParsedUrlShortcut {
        url,
        icon_file,
        icon_index,
    })
}

/// Permits standard desktop launcher URL schemes while rejecting script/control-char injection.
pub fn is_allowed_url_scheme(url: &str) -> bool {
    if url.chars().any(|c| c.is_control()) {
        return false;
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if rest.is_empty() || scheme.is_empty() || scheme.len() > 32 {
        return false;
    }
    if scheme.eq_ignore_ascii_case("javascript") || scheme.eq_ignore_ascii_case("vbscript") {
        return false;
    }
    scheme
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_supported_extensions_case_insensitively() {
        assert_eq!(
            classify_drop_path(Path::new(r"C:\Desktop\Valorant.LNK")),
            Some(DropKind::Lnk)
        );
        assert_eq!(
            classify_drop_path(Path::new(r"C:\Desktop\CS2.url")),
            Some(DropKind::Url)
        );
        assert_eq!(
            classify_drop_path(Path::new(r"C:\Games\game.exe")),
            Some(DropKind::Exe)
        );
        assert_eq!(classify_drop_path(Path::new(r"C:\Desktop\notes.txt")), None);
        assert_eq!(classify_drop_path(Path::new(r"C:\Desktop\doc.docx")), None);
    }

    #[test]
    fn parses_steam_url_shortcut_and_rejects_bad_schemes() {
        let sample = "\u{feff}[InternetShortcut]\r\nURL=steam://rungameid/730\r\nIconIndex=0\r\nIconFile=C:\\Program Files (x86)\\Steam\\steam\\games\\cs2.ico\r\n";
        let parsed = parse_url_shortcut(sample).unwrap();
        assert_eq!(parsed.url, "steam://rungameid/730");
        assert_eq!(
            parsed.icon_file.as_deref(),
            Some(r"C:\Program Files (x86)\Steam\steam\games\cs2.ico")
        );
        assert_eq!(parsed.icon_index, 0);

        assert!(parse_url_shortcut("[InternetShortcut]\nURL=javascript://alert(1)").is_err());
        assert!(parse_url_shortcut("[Other]\nURL=https://example.com").is_err());
    }
}
