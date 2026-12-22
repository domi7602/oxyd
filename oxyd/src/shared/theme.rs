//! Design-Tokens und Themenerkennung fuer die eigene Oberflaeche.
//!
//! Alle sichtbaren Farben, Abstaende und Groessen kommen aus diesem Modul.
//! Damit laesst sich Hell/Dunkel zentral steuern und es gibt keine
//! verteilten Hex-Werte mehr in `chrome.rs`, `bookmarks.rs` oder `simple_app.rs`.
//!
//! Erkennung in dieser Reihenfolge:
//! 1. `OXYD_THEME=light|dark` (explizit, auch zum Testen)
//! 2. Windows: `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme`
//! 3. Linux/Unix: `gsettings get org.gnome.desktop.interface color-scheme`
//! 4. Linux/Unix: `~/.config/gtk-{3.0,4.0}/settings.ini`
//! 5. Dunkel als Default

use cef::{ColorId, ImplWindow, Insets, MenuColorType, Size, Window};
use std::env;
#[cfg(not(target_os = "windows"))]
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
    pub toolbar: u32,
    pub field: u32,
    pub surface: u32,
    pub surface_hover: u32,
    pub border: u32,
    pub text: u32,
    pub text_muted: u32,
    pub accent: u32,
    pub cool: u32,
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
    window: 0xff151921,
    tab_strip: 0xff141820,
    toolbar: 0xff222731,
    field: 0xff171c25,
    surface: 0xff222731,
    surface_hover: 0xff343d4c,
    border: 0xff394150,
    text: 0xfff0f3f8,
    text_muted: 0xffb1bdcf,
    accent: 0xffffac77,
    cool: 0xff92caff,
    success: 0xff7fc98a,
    warning: 0xffe0b36a,
    danger: 0xffe07a7a,
    private: 0xff88aacc,
    tor: 0xffb693fa,
    menu_bg: 0xff222731,
    menu_bg_hover: 0xff343d4c,
    menu_text: 0xfff0f3f8,
    menu_text_hover: 0xffffffff,
};

const LIGHT: Palette = Palette {
    window: 0xfff5f7fa,
    tab_strip: 0xffe5eaf2,
    toolbar: 0xffffffff,
    field: 0xfff0f3f8,
    surface: 0xffffffff,
    surface_hover: 0xffe9eef6,
    border: 0xffdae1eb,
    text: 0xff1b273b,
    text_muted: 0xff526179,
    accent: 0xffb5481b,
    cool: 0xff1769ad,
    success: 0xff2f7d4f,
    warning: 0xff9a6b12,
    danger: 0xffc0392b,
    private: 0xff33618f,
    tor: 0xff6b3fa0,
    menu_bg: 0xffffffff,
    menu_bg_hover: 0xffe9eef6,
    menu_text: 0xff1b273b,
    menu_text_hover: 0xff1b273b,
};

// Abstaende und Groessen. CEF arbeitet mit i32-Pixeln.
pub const SPACE_XS: i32 = 2;
pub const SPACE_SM: i32 = 4;
pub const SPACE_MD: i32 = 8;
pub const SPACE_LG: i32 = 12;

pub const TOOLBAR_INSETS: Insets = Insets {
    top: SPACE_MD,
    left: SPACE_MD,
    bottom: SPACE_SM,
    right: SPACE_MD,
};
pub const TOOLBAR_BUTTON: Size = Size {
    width: 34,
    height: 36,
};
pub const COMPACT_WIDTH: i32 = 560;
pub const COMPACT_BUTTON: Size = Size {
    width: 26,
    ..TOOLBAR_BUTTON
};
pub const BOOKMARK_BAR_HEIGHT: i32 = 32;

pub const TAB_HEIGHT: i32 = 36;
pub const TAB_MAX_WIDTH: i32 = 220;
/// Der aktive Tab darf wachsen, soll aber nicht die ganze Leiste als Fläche markieren.
pub const TAB_ACTIVE_MAX_WIDTH: i32 = 360;
pub const TAB_CLOSE: i32 = 26;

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

/// CEF 158 renders the cursor, selection and placeholder itself. Set the
/// matching colors together, including when Oxyd overrides the GTK theme.
pub fn apply_field_colors(window: &Window, cool: bool) {
    let p = palette();
    let accent = if cool { p.cool } else { p.accent };
    for (id, color) in [
        (ColorId::COLOR_TEXTFIELD_BACKGROUND, p.field),
        (ColorId::COLOR_TEXTFIELD_FOREGROUND, p.text),
        (
            ColorId::COLOR_TEXTFIELD_FOREGROUND_PLACEHOLDER,
            p.text_muted,
        ),
        (ColorId::COLOR_TEXTFIELD_OUTLINE, p.border),
        (ColorId::COLOR_TEXTFIELD_SELECTION_BACKGROUND, accent),
        (ColorId::COLOR_TEXTFIELD_SELECTION_FOREGROUND, p.toolbar),
        (ColorId::COLOR_FOCUSABLE_BORDER_FOCUSED, accent),
        (ColorId::COLOR_SYS_STATE_FOCUS_RING, accent),
    ] {
        // CEF enum raw type is `u32` on Linux and `i32` on Windows.
        #[allow(clippy::unnecessary_cast)]
        window.set_theme_color(id.get_raw() as i32, color);
    }
}

/// Shared by the tab strip, bookmarks and star, which are separate CEF views.
pub fn chrome_html(template: &str) -> String {
    let p = palette();
    let rgb = |color| color & 0x00ff_ffff;
    let css = format!(
        ":root {{ color-scheme:{}; --strip:#{:06x}; --toolbar:#{:06x}; --hover:#{:06x};
         --line:#{:06x}; --fg:#{:06x}; --muted:#{:06x}; --accent:#{:06x};
         --surface:#{:06x}; --success:#{:06x}; --warning:#{:06x}; --danger:#{:06x} }}
         :root.cool {{ --accent:#{:06x} }}",
        mode().class(),
        rgb(p.tab_strip),
        rgb(p.toolbar),
        rgb(p.surface_hover),
        rgb(p.border),
        rgb(p.text),
        rgb(p.text_muted),
        rgb(p.accent),
        rgb(p.surface),
        rgb(p.success),
        rgb(p.warning),
        rgb(p.danger),
        rgb(p.cool),
    );
    template.replace("__PALETTE__", &css)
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
    if let Ok(value) = env::var("OXYD_THEME")
        && let Some(mode) = Mode::parse(&value) {
            return mode;
        }
    #[cfg(target_os = "windows")]
    if let Some(mode) = windows_registry_mode() {
        return mode;
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(mode) = gsettings_color_scheme() {
            return mode;
        }
        if let Some(mode) = gtk_settings_mode() {
            return mode;
        }
    }
    Mode::Dark
}

#[cfg(any(target_os = "windows", test))]
fn mode_from_windows_reg_output(output: &str) -> Option<Mode> {
    for line in output.lines() {
        if !line.to_ascii_lowercase().contains("appsuselighttheme") {
            continue;
        }
        let val = line.split_whitespace().last()?;
        return match val.to_ascii_lowercase().as_str() {
            "0x0" | "0" => Some(Mode::Dark),
            "0x1" | "1" => Some(Mode::Light),
            _ => None,
        };
    }
    None
}

#[cfg(target_os = "windows")]
fn windows_registry_mode() -> Option<Mode> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = super::command("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "/v",
            "AppsUseLightTheme",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    mode_from_windows_reg_output(&text)
}

#[cfg(not(target_os = "windows"))]
fn gsettings_value(key: &str) -> Option<String> {
    let output = super::command("gsettings")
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

#[cfg(not(target_os = "windows"))]
fn gsettings_color_scheme() -> Option<Mode> {
    let scheme = gsettings_value("color-scheme")?;
    if scheme.contains("dark") {
        Some(Mode::Dark)
    } else {
        // "default" und "prefer-light" werden als hell behandelt.
        Some(Mode::Light)
    }
}

#[cfg(not(target_os = "windows"))]
fn gtk_settings_mode() -> Option<Mode> {
    let home = PathBuf::from(env::var_os("HOME")?);
    for version in ["gtk-3.0", "gtk-4.0"] {
        let path = home.join(".config").join(version).join("settings.ini");
        if let Ok(text) = std::fs::read_to_string(path)
            && let Some(mode) = mode_from_gtk_settings(&text) {
                return Some(mode);
            }
    }
    None
}

/// Wertet die `[Settings]`-Zeilen einer GTK-settings.ini aus.
#[cfg(any(not(target_os = "windows"), test))]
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
    theme_name.map(|name| {
        if name.contains("dark") || name.contains("night") {
            Mode::Dark
        } else {
            Mode::Light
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

    #[test]
    fn windows_registry_ausgabe_erkennen() {
        let dark = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\r\n    AppsUseLightTheme    REG_DWORD    0x0\r\n";
        let light = "    AppsUseLightTheme    REG_DWORD    0x1\n";
        assert_eq!(mode_from_windows_reg_output(dark), Some(Mode::Dark));
        assert_eq!(mode_from_windows_reg_output(light), Some(Mode::Light));
        assert_eq!(mode_from_windows_reg_output("kein wert"), None);
    }
}
