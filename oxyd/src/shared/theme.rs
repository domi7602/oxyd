//! Design-Tokens und Themenerkennung fuer die eigene Oberflaeche.
//!
//! Alle sichtbaren Farben, Abstaende und Groessen kommen aus diesem Modul.
//! Damit laesst sich Hell/Dunkel zentral steuern und es gibt keine
//! verteilten Hex-Werte mehr in `chrome.rs`, `bookmarks.rs` oder `simple_app.rs`.
//!
//! Erkennung in dieser Reihenfolge:
//! 1. `OXYD_THEME=light|dark` (explizit, auch zum Testen)
//! 2. `gsettings get org.gnome.desktop.interface color-scheme`
//! 3. `~/.config/gtk-{3.0,4.0}/settings.ini`
//! 4. Dunkel als Default

use cef::{Insets, MenuColorType, Size};
use std::env;
use std::path::PathBuf;
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Light,
    Dark,
}

impl Mode {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "light" | "hell" | "day" => Some(Self::Light),
            "dark" | "dunkel" | "night" => Some(Self::Dark),
            _ => None,
        }
    }

    /// Klassenname fuer die Startseite.
    pub fn class(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub window: u32,
    pub tab_strip: u32,
    pub inactive_tab: u32,
    pub toolbar: u32,
    pub surface: u32,
    pub surface_hover: u32,
    pub border: u32,
    pub text: u32,
    pub text_muted: u32,
    pub accent: u32,
    pub success: u32,
    pub warning: u32,
    pub danger: u32,
    pub private: u32,
    pub tor: u32,
    pub menu_bg: u32,
    pub menu_bg_hover: u32,
    pub menu_text: u32,
    pub menu_text_hover: u32,
}

const DARK: Palette = Palette {
    window: 0xff141518,
    tab_strip: 0xff141518,
    inactive_tab: 0xff1e2024,
    toolbar: 0xff1e2024,
    surface: 0xff2a2d33,
    surface_hover: 0xff34383f,
    border: 0xff3b3f47,
    text: 0xffeeeef2,
    text_muted: 0xffa4a8b1,
    accent: 0xffeda677,
    success: 0xff7fc98a,
    warning: 0xffe0b36a,
    danger: 0xffe07a7a,
    private: 0xff88aacc,
    tor: 0xffb693fa,
    menu_bg: 0xff222429,
    menu_bg_hover: 0xff40434b,
    menu_text: 0xffeeeef2,
    menu_text_hover: 0xffffffff,
};

const LIGHT: Palette = Palette {
    window: 0xffeff2f6,
    tab_strip: 0xffe6eaf0,
    inactive_tab: 0xffe6eaf0,
    toolbar: 0xffffffff,
    surface: 0xffffffff,
    surface_hover: 0xffe3e9f1,
    border: 0xffdce2ea,
    text: 0xff202833,
    text_muted: 0xff566477,
    accent: 0xffb84e20,
    success: 0xff2f7d4f,
    warning: 0xff9a6b12,
    danger: 0xffc0392b,
    private: 0xff33618f,
    tor: 0xff6b3fa0,
    menu_bg: 0xffffffff,
    menu_bg_hover: 0xffe3e9f1,
    menu_text: 0xff202833,
    menu_text_hover: 0xff202833,
};

// Abstaende und Groessen. CEF arbeitet mit i32-Pixeln.
pub const SPACE_XS: i32 = 2;
pub const SPACE_SM: i32 = 4;
pub const SPACE_MD: i32 = 8;
pub const SPACE_LG: i32 = 12;

pub const TOOLBAR_INSETS: Insets = Insets {
    top: 5,
    left: 8,
    bottom: 5,
    right: 8,
};
pub const TOOLBAR_BUTTON: Size = Size {
    width: 34,
    height: 36,
};
pub const BOOKMARK_HEIGHT: i32 = 26;
pub const BOOKMARK_MAX_WIDTH: i32 = 195;

pub const TAB_HEIGHT: i32 = 30;
pub const TAB_MAX_WIDTH: i32 = 220;
pub const TAB_CLOSE: i32 = 24;

/// Setzt den Alphateil einer 0xAARRGGBB-Farbe (nur fuer Flächen).
pub fn with_alpha(color: u32, alpha: u8) -> u32 {
    ((alpha as u32) << 24) | (color & 0x00ff_ffff)
}

static MODE: OnceLock<Mode> = OnceLock::new();
static PALETTE: OnceLock<Palette> = OnceLock::new();

/// Aktueller Modus, erkannt oder per `OXYD_THEME` erzwungen.
pub fn mode() -> Mode {
    *MODE.get_or_init(detect_mode)
}

/// Farbpalette des aktuellen Modus.
pub fn palette() -> &'static Palette {
    PALETTE.get_or_init(|| match mode() {
        Mode::Light => LIGHT,
        Mode::Dark => DARK,
    })
}

/// Farben fuer native Menüs (Text, Text bei Hover, Hintergrund, Hover).
pub fn menu_colors() -> [(MenuColorType, u32); 4] {
    let p = palette();
    [
        (MenuColorType::TEXT, p.menu_text),
        (MenuColorType::TEXT_HOVERED, p.menu_text_hover),
        (MenuColorType::BACKGROUND, p.menu_bg),
        (MenuColorType::BACKGROUND_HOVERED, p.menu_bg_hover),
    ]
}

fn detect_mode() -> Mode {
    if let Ok(value) = env::var("OXYD_THEME") {
        if let Some(mode) = Mode::parse(&value) {
            return mode;
        }
    }
    if let Some(mode) = gsettings_color_scheme() {
        return mode;
    }
    if let Some(mode) = gtk_settings_mode() {
        return mode;
    }
    Mode::Dark
}

fn gsettings_value(key: &str) -> Option<String> {
    let output = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", key])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let value = value.trim_matches('\'').trim_matches('"').to_lowercase();
    (!value.is_empty()).then_some(value)
}

fn gsettings_color_scheme() -> Option<Mode> {
    let scheme = gsettings_value("color-scheme")?;
    if scheme.contains("dark") {
        Some(Mode::Dark)
    } else {
        // "default" und "prefer-light" werden als hell behandelt.
        Some(Mode::Light)
    }
}

fn gtk_settings_mode() -> Option<Mode> {
    let home = PathBuf::from(env::var_os("HOME")?);
    for version in ["gtk-3.0", "gtk-4.0"] {
        let path = home.join(".config").join(version).join("settings.ini");
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Some(mode) = mode_from_gtk_settings(&text) {
                return Some(mode);
            }
        }
    }
    None
}

/// Wertet die `[Settings]`-Zeilen einer GTK-settings.ini aus.
pub(crate) fn mode_from_gtk_settings(text: &str) -> Option<Mode> {
    let mut prefer_dark = None;
    let mut theme_name: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "gtk-application-prefer-dark-theme" => {
                prefer_dark = match value.trim() {
                    "1" | "true" => Some(true),
                    "0" | "false" => Some(false),
                    _ => None,
                };
            }
            "gtk-theme-name" => {
                theme_name = Some(value.trim().to_ascii_lowercase());
            }
            _ => {}
        }
    }
    if let Some(dark) = prefer_dark {
        return Some(if dark { Mode::Dark } else { Mode::Light });
    }
    theme_name.and_then(|name| {
        if name.contains("dark") || name.contains("night") {
            Some(Mode::Dark)
        } else {
            Some(Mode::Light)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn erkennt_explizite_modusnamen() {
        assert_eq!(Mode::parse("light"), Some(Mode::Light));
        assert_eq!(Mode::parse("HELL"), Some(Mode::Light));
        assert_eq!(Mode::parse("dunkel"), Some(Mode::Dark));
        assert_eq!(Mode::parse("unbekannt"), None);
    }

    #[test]
    fn gtk_ini_dunkel_vor_hell() {
        let text = "[Settings]\ngtk-theme-name=Mint-Y\ngtk-application-prefer-dark-theme=1\n";
        assert_eq!(mode_from_gtk_settings(text), Some(Mode::Dark));
        let text = "[Settings]\ngtk-theme-name=Mint-Y-Dark\ngtk-application-prefer-dark-theme=0\n";
        assert_eq!(mode_from_gtk_settings(text), Some(Mode::Light));
    }

    #[test]
    fn gtk_ini_zieht_themenname_heran() {
        let text = "[Settings]\ngtk-theme-name=Adwaita-dark\n";
        assert_eq!(mode_from_gtk_settings(text), Some(Mode::Dark));
        let text = "[Settings]\ngtk-theme-name=Adwaita\n";
        assert_eq!(mode_from_gtk_settings(text), Some(Mode::Light));
    }

    #[test]
    fn alpha_erhaelt_rgb() {
        assert_eq!(with_alpha(0xffb4572f, 0x29), 0x29b4572f);
    }
}
