//! Leichtgewichtiger Mod-Loader kompatibel mit Opera GX `manifest.json`
//! (`mod.payload.{theme, wallpaper, page_styles}`) sowie optionalen
//! Oxyd-Erweiterungen wie einfarbigen Hintergründen (`wallpaper.*.color`).

use super::{session, theme};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

const MAX_WALLPAPER_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CSS_BYTES: u64 = 256 * 1024;
const MAX_MOD_NAME_LEN: usize = 64;

/// Persistierte Auswahl, welcher Mod und welche Bausteine aktiv sind.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ModState {
    pub active: Option<String>,
    pub enable_theme: bool,
    pub enable_wallpaper: bool,
    pub enable_page_styles: bool,
    /// `"default"` (Oxyd-Landschaft), `"solid"`, `"gradient"` oder `"image"`.
    pub background_mode: String,
    pub background_color: String,
    pub background_gradient: String,
    pub background_image_mod: Option<String>,
}

impl Default for ModState {
    fn default() -> Self {
        Self {
            active: None,
            enable_theme: true,
            enable_wallpaper: true,
            enable_page_styles: true,
            background_mode: "default".to_owned(),
            background_color: "#000000".to_owned(),
            background_gradient: "linear-gradient(135deg, #2b2d9e 0%, #9b2c9b 100%)".to_owned(),
            background_image_mod: None,
        }
    }
}

/// Kompakte Darstellung für `oxyd://mods`.
#[derive(Debug, Clone, Serialize)]
pub struct ModSummary {
    pub id: String,
    pub name: String,
    pub version: String,
    pub developer: String,
    pub description: String,
    pub has_theme: bool,
    pub has_wallpaper: bool,
    pub has_page_styles: bool,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModThemeColors {
    pub accent: String,
    pub bright: String,
    pub on_accent: String,
    pub secondary_base: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModWallpaper {
    pub color: Option<String>,
    pub gradient: Option<String>,
    pub image_data_url: Option<String>,
    pub text_color: Option<String>,
    pub text_shadow: Option<String>,
}

/// Speicherort für Mods: `<data_dir>/mods` (in privaten Sitzungen nicht schreibend).
pub fn mods_dir() -> Option<PathBuf> {
    if session::private() {
        return None;
    }
    Some(super::data_dir()?.join("mods"))
}

fn state_path() -> Option<PathBuf> {
    Some(mods_dir()?.join("state.json"))
}

pub fn load_state() -> ModState {
    let Some(path) = state_path() else {
        return ModState::default();
    };
    crate::shared::read_bounded(&path, 256 * 1024)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save_state(state: &ModState) -> io::Result<()> {
    let path = state_path().ok_or_else(|| io::Error::other("Mods sind in privaten Sitzungen schreibgeschützt."))?;
    let data = serde_json::to_vec_pretty(state)?;
    crate::shared::atomic_write(&path, &data)
}

pub fn set_active(id: Option<&str>) -> io::Result<()> {
    let mut state = load_state();
    if let Some(target) = id {
        if !is_safe_id(target) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Ungültige Mod-ID."));
        }
        let manifest = mods_dir()
            .ok_or_else(|| io::Error::other("Mod-Verzeichnis nicht verfügbar."))?
            .join(target)
            .join("manifest.json");
        if !manifest.is_file() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "Mod nicht gefunden."));
        }
        state.active = Some(target.to_owned());
    } else {
        state.active = None;
    }
    save_state(&state)
}

pub fn set_toggle(key: &str, value: bool) -> io::Result<()> {
    let mut state = load_state();
    match key {
        "enable_theme" => state.enable_theme = value,
        "enable_wallpaper" => state.enable_wallpaper = value,
        "enable_page_styles" => state.enable_page_styles = value,
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "Unbekannte Mod-Option.")),
    }
    save_state(&state)
}

pub const SOLID_PRESETS: &[(&str, &str)] = &[
    ("Graphit", "#5e6068"),
    ("OLED Schwarz", "#000000"),
    ("Nachtblau", "#1b288f"),
    ("Himmelblau", "#2f9df0"),
    ("Cyan", "#28bedb"),
    ("Petrol", "#145e78"),
    ("Mint", "#6ed6b0"),
    ("Smaragd", "#117a53"),
    ("Moos", "#4a7a1f"),
    ("Weinrot", "#5e1c34"),
];

pub const GRADIENT_PRESETS: &[(&str, &str)] = &[
    (
        "Neon Violett",
        "linear-gradient(135deg, #2b2d9e 0%, #8f2ca8 55%, #d63384 100%)",
    ),
    (
        "Oxyd Dusk",
        "linear-gradient(135deg, #161d2f 0%, #4d3252 55%, #c96f4a 100%)",
    ),
    (
        "Ocean",
        "linear-gradient(135deg, #0b2545 0%, #136f8a 55%, #37b7c3 100%)",
    ),
    (
        "Aurora",
        "linear-gradient(135deg, #0f172a 0%, #134e4a 55%, #22c55e 100%)",
    ),
    (
        "Ember",
        "linear-gradient(135deg, #1f1421 0%, #7c2d12 55%, #f59e0b 100%)",
    ),
    (
        "Midnight",
        "linear-gradient(135deg, #090d16 0%, #1e293b 55%, #334155 100%)",
    ),
];

pub fn set_background(mode: &str, value: Option<&str>) -> io::Result<()> {
    let mut state = load_state();
    match mode {
        "default" => {
            state.background_mode = "default".to_owned();
        }
        "solid" => {
            let color = value
                .and_then(|v| sanitize_css_color(&Value::String(v.to_owned())))
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Ungültige Hex-Farbe."))?;
            state.background_mode = "solid".to_owned();
            state.background_color = color;
        }
        "gradient" => {
            let grad = value
                .and_then(|v| {
                    GRADIENT_PRESETS
                        .iter()
                        .find(|(_, css)| *css == v)
                        .map(|(_, css)| (*css).to_owned())
                })
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Unbekannter Verlauf."))?;
            state.background_mode = "gradient".to_owned();
            state.background_gradient = grad;
        }
        "image" => {
            let mod_id = value
                .filter(|id| is_safe_id(id))
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Ungültiges Bild."))?;
            let dir = mods_dir()
                .ok_or_else(|| io::Error::other("Mod-Verzeichnis nicht verfügbar."))?
                .join(mod_id);
            if !dir.join("manifest.json").is_file() {
                return Err(io::Error::new(io::ErrorKind::NotFound, "Wallpaper-Mod nicht gefunden."));
            }
            state.background_mode = "image".to_owned();
            state.background_image_mod = Some(mod_id.to_owned());
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Unbekannter Hintergrund-Modus.",
            ));
        }
    }
    save_state(&state)
}

fn contrast_text_for_hex(hex: &str) -> &'static str {
    let h = hex.trim_start_matches('#');
    if h.len() != 6 {
        return "#f5f8ff";
    }
    let r = u8::from_str_radix(&h[0..2], 16).unwrap_or(0) as f64;
    let g = u8::from_str_radix(&h[2..4], 16).unwrap_or(0) as f64;
    let b = u8::from_str_radix(&h[4..6], 16).unwrap_or(0) as f64;
    let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    if lum >= 150.0 { "#141820" } else { "#f5f8ff" }
}

fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_MOD_NAME_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !id.contains("..")
}

/// Nur echte Verzeichnisse, keine Symlinks (Mod-Ordner bleiben im Mods-Baum).
fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

/// Prüft, dass ein relativer Pfad aus `manifest.json` das Mod-Verzeichnis nicht verlässt.
pub fn safe_rel_path(base: &Path, rel: &str) -> Option<PathBuf> {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return None;
    }
    for comp in rel_path.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            _ => return None,
        }
    }
    Some(base.join(rel_path))
}

fn read_manifest(dir: &Path) -> Option<Value> {
    let path = dir.join("manifest.json");
    let bytes = crate::shared::read_bounded(&path, MAX_CSS_BYTES)?;
    let text = String::from_utf8(bytes).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn list_mods() -> Vec<ModSummary> {
    let Some(root) = mods_dir() else {
        return Vec::new();
    };
    let state = load_state();
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut mods = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_real_dir(&path) {
            continue;
        }
        let Some(id) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !is_safe_id(id) {
            continue;
        }
        let Some(manifest) = read_manifest(&path) else {
            continue;
        };
        let payload = &manifest["mod"]["payload"];
        let name = manifest["name"].as_str().unwrap_or(id).to_owned();
        let version = manifest["version"].as_str().unwrap_or("1.0").to_owned();
        let developer = manifest["developer"]["name"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let description = manifest["description"].as_str().unwrap_or("").to_owned();
        mods.push(ModSummary {
            active: state.active.as_deref() == Some(id),
            id: id.to_owned(),
            name,
            version,
            developer,
            description,
            has_theme: payload["theme"].is_object(),
            has_wallpaper: payload["wallpaper"].is_object(),
            has_page_styles: payload["page_styles"]
                .as_array()
                .is_some_and(|a| !a.is_empty()),
        });
    }
    mods.sort_by_key(|m| m.name.to_lowercase());
    mods
}

fn active_mod() -> Option<(PathBuf, Value, ModState)> {
    if session::private() {
        return None;
    }
    let state = load_state();
    let id = state.active.as_deref()?;
    if !is_safe_id(id) {
        return None;
    }
    let dir = mods_dir()?.join(id);
    if !is_real_dir(&dir) {
        return None;
    }
    let manifest = read_manifest(&dir)?;
    Some((dir, manifest, state))
}

/// Konvertiert HSL (`h` 0..=360, `s` 0..=100, `l` 0..=100) nach RGB (`#rrggbb`).
pub fn hsl_to_hex(h: f64, s: f64, l: f64) -> String {
    let h = ((h % 360.0) + 360.0) % 360.0;
    let s = (s / 100.0).clamp(0.0, 1.0);
    let l = (l / 100.0).clamp(0.0, 1.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r1, g1, b1) = match h {
        h if h < 60.0 => (c, x, 0.0),
        h if h < 120.0 => (x, c, 0.0),
        h if h < 180.0 => (0.0, c, x),
        h if h < 240.0 => (0.0, x, c),
        h if h < 300.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to_u8 = |v: f64| ((v + m).clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", to_u8(r1), to_u8(g1), to_u8(b1))
}

fn parse_hsl_field(val: &Value) -> Option<(f64, f64, f64)> {
    let h = val["h"].as_f64()?;
    let s = val["s"].as_f64()?;
    let l = val["l"].as_f64()?;
    Some((h, s, l))
}

fn sanitize_css_color(value: &Value) -> Option<String> {
    let s = value.as_str()?.trim();
    if let Some(hex) = s.strip_prefix('#')
        && matches!(hex.len(), 3 | 4 | 6 | 8)
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Some(format!("#{hex}"));
    }
    None
}

fn contrast_text_for_hsl(l: f64) -> &'static str {
    if l >= 55.0 { "#141820" } else { "#ffffff" }
}

pub fn active_theme_colors(mode: theme::Mode) -> Option<ModThemeColors> {
    let (_, manifest, state) = active_mod()?;
    if !state.enable_theme {
        return None;
    }
    let key = mode.class();
    let entry = &manifest["mod"]["payload"]["theme"][key];
    let (h, s, l) = parse_hsl_field(&entry["gx_accent"])?;
    let accent = hsl_to_hex(h, s, l);
    let bright = hsl_to_hex(h, (s * 0.9).min(100.0), (l + 14.0).min(95.0));
    let on_accent = contrast_text_for_hsl(l).to_owned();
    let secondary_base = parse_hsl_field(&entry["gx_secondary_base"])
        .map(|(sh, ss, sl)| hsl_to_hex(sh, ss, sl))
        .unwrap_or_else(|| {
            if mode == theme::Mode::Dark {
                "#151921".to_owned()
            } else {
                "#f5f7fa".to_owned()
            }
        });
    Some(ModThemeColors {
        accent,
        bright,
        on_accent,
        secondary_base,
    })
}

fn mime_for_image(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let (chunks, rem) = input.as_chunks::<3>();
    for chunk in chunks {
        let n = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | chunk[2] as u32;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push(TABLE[(n & 63) as usize] as char);
    }
    match rem {
        [a] => {
            let n = (*a as u32) << 16;
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            out.push_str("==");
        }
        [a, b] => {
            let n = ((*a as u32) << 16) | ((*b as u32) << 8);
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

fn load_mod_wallpaper_from_dir(dir: &Path, manifest: &Value, mode: theme::Mode) -> Option<ModWallpaper> {
    let key = mode.class();
    let entry = &manifest["mod"]["payload"]["wallpaper"][key];
    if !entry.is_object() {
        return None;
    }
    let color = sanitize_css_color(&entry["color"]);
    let image_data_url = entry["image"].as_str().and_then(|rel| {
        // Symlinks duerfen das Mod-Verzeichnis nicht verlassen (sonst koennte
        // ein Manifest beliebige lokale Dateien als Bild einlesen).
        let base = fs::canonicalize(dir).ok()?;
        let path = safe_rel_path(dir, rel)?;
        let resolved = fs::canonicalize(&path).ok()?;
        if !resolved.starts_with(&base) {
            return None;
        }
        let mime = mime_for_image(&resolved)?;
        let meta = fs::metadata(&resolved).ok()?;
        if !meta.is_file() || meta.len() > MAX_WALLPAPER_BYTES {
            return None;
        }
        let bytes = fs::read(&resolved).ok()?;
        Some(format!("data:{mime};base64,{}", base64_encode(&bytes)))
    });
    if color.is_none() && image_data_url.is_none() {
        return None;
    }
    Some(ModWallpaper {
        color,
        gradient: None,
        image_data_url,
        text_color: sanitize_css_color(&entry["text_color"]),
        text_shadow: sanitize_css_color(&entry["text_shadow"]),
    })
}

fn list_wallpaper_presets(mode: theme::Mode) -> Vec<Value> {
    let Some(root) = mods_dir() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut presets = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_real_dir(&path) {
            continue;
        }
        let Some(id) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !is_safe_id(id) {
            continue;
        }
        let Some(manifest) = read_manifest(&path) else {
            continue;
        };
        let Some(wp) = load_mod_wallpaper_from_dir(&path, &manifest, mode) else {
            continue;
        };
        if let Some(image) = wp.image_data_url {
            let name = manifest["name"].as_str().unwrap_or(id).to_owned();
            presets.push((name.to_lowercase(), json!({
                "id": id,
                "name": name,
                "image": image,
                "color": wp.color,
            })));
        }
    }
    presets.sort_by_key(|(k, _)| k.clone());
    presets.into_iter().map(|(_, v)| v).collect()
}

pub fn active_wallpaper(mode: theme::Mode) -> Option<ModWallpaper> {
    if !session::private() {
        let state = load_state();
        match state.background_mode.as_str() {
            "solid" => {
                let color = sanitize_css_color(&Value::String(state.background_color))?;
                let text = contrast_text_for_hex(&color).to_owned();
                return Some(ModWallpaper {
                    color: Some(color),
                    gradient: None,
                    image_data_url: None,
                    text_color: Some(text),
                    text_shadow: None,
                });
            }
            "gradient" => {
                return Some(ModWallpaper {
                    color: None,
                    gradient: Some(state.background_gradient),
                    image_data_url: None,
                    text_color: Some("#f5f8ff".to_owned()),
                    text_shadow: None,
                });
            }
            "image" => {
                if let Some(mod_id) = state.background_image_mod.as_deref()
                    && is_safe_id(mod_id)
                    && let Some(root) = mods_dir()
                {
                    let dir = root.join(mod_id);
                    if is_real_dir(&dir)
                        && let Some(manifest) = read_manifest(&dir)
                    {
                        return load_mod_wallpaper_from_dir(&dir, &manifest, mode);
                    }
                }
            }
            _ => {}
        }
    }
    let (dir, manifest, state) = active_mod()?;
    if !state.enable_wallpaper {
        return None;
    }
    load_mod_wallpaper_from_dir(&dir, &manifest, mode)
}

/// Match-Pattern im Chrome-/Opera-Stil (`https://*.example.com/*`, `*://*/*`).
pub fn url_matches_pattern(pattern: &str, url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    let Some((scheme_pat, rest)) = pattern.split_once("://") else {
        return false;
    };
    let scheme = parsed.scheme();
    if scheme_pat != "*" {
        if scheme_pat != scheme {
            return false;
        }
    } else if !matches!(scheme, "http" | "https") {
        return false;
    }
    let (host_pat, path_pat) = match rest.split_once('/') {
        Some((h, p)) => (h, format!("/{p}")),
        None => (rest, "/*".to_owned()),
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host_ok = if host_pat == "*" {
        true
    } else if let Some(suffix) = host_pat.strip_prefix("*.") {
        host == suffix || host.ends_with(&format!(".{suffix}"))
    } else {
        host.eq_ignore_ascii_case(host_pat)
    };
    if !host_ok {
        return false;
    }
    let path = parsed.path();
    wildcard_match(&path_pat, path)
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    if pattern == "*" || pattern == "/*" {
        return true;
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let mut rest = text;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            if let Some(after) = rest.strip_prefix(part) {
                rest = after;
            } else {
                return false;
            }
        } else if i == parts.len() - 1 {
            return rest.ends_with(part);
        } else if let Some(idx) = rest.find(part) {
            rest = &rest[idx + part.len()..];
        } else {
            return false;
        }
    }
    true
}

fn page_styles_css_from_dir(dir: &Path, manifest: &Value, url: &str) -> Option<String> {
    let base = fs::canonicalize(dir).ok()?;
    let styles = manifest["mod"]["payload"]["page_styles"].as_array()?;
    let mut combined = String::new();
    for entry in styles {
        let Some(matches) = entry["matches"].as_array() else {
            continue;
        };
        if !matches
            .iter()
            .filter_map(Value::as_str)
            .any(|p| url_matches_pattern(p, url))
        {
            continue;
        }
        let Some(css_files) = entry["css"].as_array() else {
            continue;
        };
        for file in css_files.iter().filter_map(Value::as_str) {
            // Symlinks/Junctions duerfen das Mod-Verzeichnis nicht verlassen.
            let Some(path) = safe_rel_path(dir, file) else {
                continue;
            };
            let Ok(resolved) = fs::canonicalize(&path) else {
                continue;
            };
            if !resolved.starts_with(&base) {
                continue;
            }
            if let Some(bytes) = crate::shared::read_bounded(&resolved, MAX_CSS_BYTES)
                && let Ok(css) = String::from_utf8(bytes)
            {
                combined.push_str(&css);
                combined.push('\n');
            }
        }
    }
    (!combined.trim().is_empty()).then_some(combined)
}

/// Liefert das kombinierte Mod-CSS für eine Website (leer / `None` im Tor-Modus).
pub fn page_styles_css_for(url: &str) -> Option<String> {
    if session::tor() || session::private() {
        return None;
    }
    let (dir, manifest, state) = active_mod()?;
    if !state.enable_page_styles {
        return None;
    }
    page_styles_css_from_dir(&dir, &manifest, url)
}

/// JSON-Payload für `home.html` und `library.html`.
pub fn ui_state(mode: theme::Mode) -> Value {
    let dir = mods_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let state = load_state();
    let theme_json = active_theme_colors(mode).map(|t| {
        json!({
            "accent": t.accent,
            "bright": t.bright,
            "on_accent": t.on_accent,
            "secondary_base": t.secondary_base,
        })
    });
    let wallpaper_json = active_wallpaper(mode).map(|w| {
        json!({
            "color": w.color,
            "gradient": w.gradient,
            "image": w.image_data_url,
            "text_color": w.text_color,
            "text_shadow": w.text_shadow,
        })
    });
    let solid_presets: Vec<Value> = SOLID_PRESETS
        .iter()
        .map(|(name, hex)| json!({ "name": name, "color": hex }))
        .collect();
    let gradient_presets: Vec<Value> = GRADIENT_PRESETS
        .iter()
        .map(|(name, css)| json!({ "name": name, "css": css }))
        .collect();
    json!({
        "dir": dir,
        "state": state,
        "items": list_mods(),
        "solid_presets": solid_presets,
        "gradient_presets": gradient_presets,
        "wallpaper_presets": list_wallpaper_presets(mode),
        "active_theme": theme_json,
        "active_wallpaper": wallpaper_json,
    })
}

/// Legt einen direkt editierbaren Beispiel-Mod unter `<data_dir>/mods/beispiel-mod` an.
pub fn create_starter_mod() -> io::Result<PathBuf> {
    let root = mods_dir().ok_or_else(|| io::Error::other("Mods sind in privaten Sitzungen schreibgeschützt."))?;
    let dir = root.join("beispiel-mod");
    fs::create_dir_all(dir.join("webmodding"))?;
    let manifest_path = dir.join("manifest.json");
    if !manifest_path.exists() {
        let manifest = json!({
            "name": "Nord OLED (Beispiel)",
            "description": "Einfarbiger Hintergrund, Nord-Akzent und optionales Beispiel-CSS.",
            "developer": { "name": "Oxyd" },
            "manifest_version": 3,
            "version": "1.0",
            "mod": {
                "payload": {
                    "theme": {
                        "dark": {
                            "gx_accent": { "h": 193, "s": 43, "l": 67 },
                            "gx_secondary_base": { "h": 220, "s": 16, "l": 12 }
                        },
                        "light": {
                            "gx_accent": { "h": 213, "s": 32, "l": 52 },
                            "gx_secondary_base": { "h": 218, "s": 27, "l": 94 }
                        }
                    },
                    "wallpaper": {
                        "dark": { "color": "#0e1116", "text_color": "#eceff4" },
                        "light": { "color": "#eceff4", "text_color": "#2e3440" }
                    },
                    "page_styles": [
                        {
                            "matches": ["https://example.com/*"],
                            "css": ["webmodding/example.css"]
                        }
                    ]
                }
            }
        });
        fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;
    }
    let css_path = dir.join("webmodding/example.css");
    if !css_path.exists() {
        fs::write(
            &css_path,
            "/* Beispiel für Oxyd Web-Modding (page_styles) */\nbody { border-top: 3px solid #88c0d0; }\n",
        )?;
    }
    Ok(dir)
}

/// Ergebnis eines BetterDiscord-`.theme.css`-Imports.
#[derive(Debug, Clone)]
pub struct BdImportResult {
    pub id: String,
    pub name: String,
    pub accent: String,
    pub background: String,
    pub skipped_imports: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BdThemeParsed {
    name: String,
    author: String,
    version: String,
    description: String,
    accent: String,
    background: String,
    text_color: String,
    sanitized_css: String,
    skipped_imports: usize,
}

fn hex_to_hsl(hex: &str) -> (f64, f64, f64) {
    let h = hex.trim_start_matches('#');
    if h.len() != 6 {
        return (209.0, 100.0, 79.0);
    }
    let r = u8::from_str_radix(&h[0..2], 16).unwrap_or(0) as f64 / 255.0;
    let g = u8::from_str_radix(&h[2..4], 16).unwrap_or(0) as f64 / 255.0;
    let b = u8::from_str_radix(&h[4..6], 16).unwrap_or(0) as f64 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0, (l * 100.0).round());
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let hue = if (max - r).abs() < f64::EPSILON {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() < f64::EPSILON {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (((hue * 60.0).round()), (s * 100.0).round(), (l * 100.0).round())
}

fn parse_css_color_to_hex(raw: &str) -> Option<String> {
    let s = raw.split("!important").next()?.trim();
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let mut out = String::with_capacity(7);
            out.push('#');
            for ch in hex.chars() {
                out.push(ch.to_ascii_lowercase());
                out.push(ch.to_ascii_lowercase());
            }
            return Some(out);
        }
        if matches!(hex.len(), 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(format!("#{}", hex[..6].to_ascii_lowercase()));
        }
        return None;
    }
    let lower = s.to_ascii_lowercase();
    let inner = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))?
        .strip_suffix(')')?;
    let nums: Vec<u8> = inner
        .split([',', '/', ' '])
        .filter(|part| !part.is_empty())
        .take(3)
        .map(|part| part.trim().parse::<u8>().ok())
        .collect::<Option<Vec<_>>>()?;
    if nums.len() == 3 {
        return Some(format!("#{:02x}{:02x}{:02x}", nums[0], nums[1], nums[2]));
    }
    None
}

fn slugify_bd_id(name: &str) -> String {
    let mut slug = String::from("bd-");
    let mut last_dash = true;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
        if slug.len() >= MAX_MOD_NAME_LEN - 1 {
            break;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.len() <= 3 {
        "bd-theme".to_owned()
    } else {
        slug
    }
}

fn is_css_ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '\\') || !ch.is_ascii()
}

fn is_css_ws(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

/// Liest ein CSS-Identifier-Token (inkl. `\xx`-Hex-Escapes) ab `start`.
/// Liefert `(dekodierter_text, byte_ende)`.
fn read_css_ident(input: &str, start: usize) -> (String, usize) {
    let mut out = String::new();
    let mut i = start;
    let bytes = input.as_bytes();
    while i < bytes.len() {
        let ch = input[i..].chars().next().unwrap();
        if ch == '\\' {
            let after = i + 1;
            if after >= bytes.len() {
                break;
            }
            let next = input[after..].chars().next().unwrap();
            if next == '\n' || next == '\r' || next == '\x0c' {
                break;
            }
            if next.is_ascii_hexdigit() {
                let mut end = after;
                let mut count = 0usize;
                while end < bytes.len() && count < 6 && bytes[end].is_ascii_hexdigit() {
                    end += 1;
                    count += 1;
                }
                let code = u32::from_str_radix(&input[after..end], 16).unwrap_or(0);
                let decoded = char::from_u32(code).filter(|c| *c != '\0').unwrap_or('\u{FFFD}');
                out.push(decoded);
                if end < bytes.len() {
                    let ws = input[end..].chars().next().unwrap();
                    if ws == '\r' && input[end..].starts_with("\r\n") {
                        end += 2;
                    } else if is_css_ws(ws) {
                        end += ws.len_utf8();
                    }
                }
                i = end;
            } else {
                out.push(next);
                i = after + next.len_utf8();
            }
        } else if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') || !ch.is_ascii() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    (out, i)
}

fn unescape_css_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    let bytes = raw.as_bytes();
    while i < bytes.len() {
        let ch = raw[i..].chars().next().unwrap();
        if ch == '\\' && i + 1 < bytes.len() {
            let after = i + 1;
            let next = raw[after..].chars().next().unwrap();
            if next == '\r' && raw[after..].starts_with("\r\n") {
                i = after + 2;
                continue;
            }
            if matches!(next, '\n' | '\r' | '\x0c') {
                i = after + next.len_utf8();
                continue;
            }
            if next.is_ascii_hexdigit() {
                let mut end = after;
                let mut count = 0usize;
                while end < bytes.len() && count < 6 && bytes[end].is_ascii_hexdigit() {
                    end += 1;
                    count += 1;
                }
                let code = u32::from_str_radix(&raw[after..end], 16).unwrap_or(0);
                out.push(char::from_u32(code).filter(|c| *c != '\0').unwrap_or('\u{FFFD}'));
                if end < bytes.len() {
                    let ws = raw[end..].chars().next().unwrap();
                    if ws == '\r' && raw[end..].starts_with("\r\n") {
                        end += 2;
                    } else if is_css_ws(ws) {
                        end += ws.len_utf8();
                    }
                }
                i = end;
                continue;
            }
            out.push(next);
            i = after + next.len_utf8();
        } else {
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn is_external_css_url(raw: &str) -> bool {
    let decoded = unescape_css_value(raw.trim());
    let compact: String = decoded
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !c.is_ascii_control() && !is_css_ws(*c))
        .collect();
    compact.starts_with("http://") || compact.starts_with("https://") || compact.starts_with("//")
}

/// Findet das Ende eines CSS-Kommentars ab `/*` (inkl. `*/`, sonst EOF).
fn skip_css_comment(input: &str, start: usize) -> usize {
    input[start + 2..]
        .find("*/")
        .map_or(input.len(), |rel| start + 2 + rel + 2)
}

/// Findet das Ende eines quotierten CSS-Strings ab `'`/`"` (inkl. Schlussquote).
fn skip_css_string(input: &str, start: usize, quote: char) -> usize {
    let mut i = start + quote.len_utf8();
    let bytes = input.as_bytes();
    while i < bytes.len() {
        let ch = input[i..].chars().next().unwrap();
        if ch == '\\' {
            i += 1;
            if i < bytes.len() {
                let escaped = input[i..].chars().next().unwrap();
                i += escaped.len_utf8();
            }
            continue;
        }
        i += ch.len_utf8();
        if ch == quote {
            break;
        }
    }
    i
}

/// Liest die Ziel-URL aus einer CSS-`url(...)`-Funktion ab dem Index hinter `(`.
/// Liefert `(url_text, byte_ende_inkl_klammer)` oder `None` bei ungeschlossener Klammer.
fn read_css_url_call(input: &str, after_open: usize) -> Option<(String, usize)> {
    let mut i = after_open;
    let bytes = input.as_bytes();
    while i < bytes.len() {
        if input[i..].starts_with("/*") {
            i = skip_css_comment(input, i);
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        if is_css_ws(ch) {
            i += ch.len_utf8();
            continue;
        }
        if ch == '"' || ch == '\'' {
            let str_end = skip_css_string(input, i, ch);
            let inner_end = if str_end > i + 1 && input[..str_end].ends_with(ch) {
                str_end - 1
            } else {
                str_end
            };
            let url = input[i + 1..inner_end].to_owned();
            let mut j = str_end;
            while j < bytes.len() {
                if input[j..].starts_with("/*") {
                    j = skip_css_comment(input, j);
                    continue;
                }
                let next = input[j..].chars().next().unwrap();
                if is_css_ws(next) {
                    j += next.len_utf8();
                    continue;
                }
                if next == ')' {
                    return Some((url, j + 1));
                }
                return None;
            }
            return None;
        }
        let mut raw = String::new();
        while i < bytes.len() {
            if input[i..].starts_with("/*") {
                i = skip_css_comment(input, i);
                continue;
            }
            let next = input[i..].chars().next().unwrap();
            if next == '\\' {
                raw.push(next);
                i += 1;
                if i < bytes.len() {
                    let escaped = input[i..].chars().next().unwrap();
                    raw.push(escaped);
                    i += escaped.len_utf8();
                }
                continue;
            }
            if next == ')' {
                return Some((raw.trim().to_owned(), i + 1));
            }
            raw.push(next);
            i += next.len_utf8();
        }
        return None;
    }
    None
}

/// Parst eine `@import`-Regel ab dem Byte hinter `@import`.
/// Liefert `(ist_extern, byte_ende_inkl_semikolon)`.
fn inspect_at_import(input: &str, after_import: usize) -> (bool, usize) {
    let bytes = input.as_bytes();
    let mut i = after_import;
    let mut target: Option<String> = None;

    while i < bytes.len() {
        if input[i..].starts_with("/*") {
            i = skip_css_comment(input, i);
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        if is_css_ws(ch) {
            i += ch.len_utf8();
            continue;
        }
        if target.is_none() {
            if ch == '"' || ch == '\'' {
                let str_end = skip_css_string(input, i, ch);
                let inner_end = if str_end > i + 1 && input[..str_end].ends_with(ch) {
                    str_end - 1
                } else {
                    str_end
                };
                target = Some(input[i + 1..inner_end].to_owned());
                i = str_end;
                continue;
            }
            let (ident, ident_end) = read_css_ident(input, i);
            if ident.eq_ignore_ascii_case("url") && input[ident_end..].starts_with('(') {
                if let Some((url, url_end)) = read_css_url_call(input, ident_end + 1) {
                    target = Some(url);
                    i = url_end;
                    continue;
                }
                // Fehlerhafte/ungeschlossene url()-Syntax in @import fail-closed behandeln.
                target = Some("https://invalid.local".to_owned());
                i = ident_end + 1;
                continue;
            }
        }
        break;
    }

    let mut depth = 0usize;
    while i < bytes.len() {
        if input[i..].starts_with("/*") {
            i = skip_css_comment(input, i);
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        if ch == '"' || ch == '\'' {
            i = skip_css_string(input, i, ch);
            continue;
        }
        if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth = depth.saturating_sub(1);
        } else if ch == ';' && depth == 0 {
            i += 1;
            break;
        }
        i += ch.len_utf8();
    }

    let external = target.is_some_and(|u| is_external_css_url(&u));
    (external, i)
}

fn strip_external_imports(css: &str) -> (String, usize) {
    let mut out = String::with_capacity(css.len());
    let mut skipped = 0usize;
    let mut i = 0;
    let mut prev_ident = false;
    let bytes = css.as_bytes();

    while i < bytes.len() {
        if css[i..].starts_with("/*") {
            let end = skip_css_comment(css, i);
            out.push_str(&css[i..end]);
            i = end;
            prev_ident = false;
            continue;
        }
        let ch = css[i..].chars().next().unwrap();
        if ch == '"' || ch == '\'' {
            let end = skip_css_string(css, i, ch);
            out.push_str(&css[i..end]);
            i = end;
            prev_ident = false;
            continue;
        }
        if ch == '@' && !prev_ident {
            let (ident, ident_end) = read_css_ident(css, i + 1);
            let next_is_ident = css[ident_end..]
                .chars()
                .next()
                .is_some_and(is_css_ident_char);
            if ident.eq_ignore_ascii_case("import") && !next_is_ident {
                let (external, rule_end) = inspect_at_import(css, ident_end);
                if external {
                    skipped += 1;
                    out.push_str(
                        "/* [Oxyd] Externer @import aus Datenschutz-/Offline-Gründen entfernt */",
                    );
                } else {
                    out.push_str(&css[i..rule_end]);
                }
                i = rule_end;
                prev_ident = false;
                continue;
            }
        }
        if !prev_ident && (ch.is_ascii_alphabetic() || ch == '\\') {
            let (ident, ident_end) = read_css_ident(css, i);
            if ident.eq_ignore_ascii_case("url")
                && css[ident_end..].starts_with('(')
                && let Some((url, url_end)) = read_css_url_call(css, ident_end + 1)
            {
                if is_external_css_url(&url) {
                    skipped += 1;
                    out.push_str("url(\"data:,\")");
                } else {
                    out.push_str(&css[i..url_end]);
                }
                i = url_end;
                prev_ident = false;
                continue;
            }
            if ident_end > i {
                out.push_str(&css[i..ident_end]);
                i = ident_end;
                prev_ident = true;
                continue;
            }
        }
        out.push(ch);
        i += ch.len_utf8();
        prev_ident = is_css_ident_char(ch);
    }

    (out, skipped)
}

fn parse_betterdiscord_theme(css: &str, fallback_name: &str) -> BdThemeParsed {
    let mut name = String::new();
    let mut author = String::new();
    let mut version = String::new();
    let mut description = String::new();

    if let Some(start) = css.find("/**")
        && let Some(end_rel) = css[start..].find("*/")
    {
        let meta = &css[start + 3..start + end_rel];
        for line in meta.lines() {
            let trimmed = line.trim().trim_start_matches('*').trim();
            if let Some(val) = trimmed.strip_prefix("@name ") {
                name = val.trim().to_owned();
            } else if let Some(val) = trimmed.strip_prefix("@author ") {
                author = val.trim().to_owned();
            } else if let Some(val) = trimmed.strip_prefix("@version ") {
                version = val.trim().to_owned();
            } else if let Some(val) = trimmed.strip_prefix("@description ") {
                description = val.trim().to_owned();
            }
        }
    }
    if name.is_empty() {
        name = fallback_name.to_owned();
    }
    if version.is_empty() {
        version = "1.0".to_owned();
    }
    if author.is_empty() {
        author = "BetterDiscord".to_owned();
    }

    let mut vars: Vec<(String, String)> = Vec::new();
    let mut in_comment = false;
    for raw_line in css.lines() {
        let mut line = raw_line.trim();
        if in_comment {
            if let Some((_, after)) = line.split_once("*/") {
                in_comment = false;
                line = after.trim();
            } else {
                continue;
            }
        }
        if let Some((before, _)) = line.split_once("/*") {
            if !line.contains("*/") {
                in_comment = true;
            }
            line = before.trim();
        }
        if !line.starts_with("--") {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.split(';').next().unwrap_or("").trim();
            if let Some(hex) = parse_css_color_to_hex(val) {
                vars.push((key, hex));
            }
        }
    }

    let pick = |candidates: &[&str]| -> Option<String> {
        for cand in candidates {
            if let Some((_, hex)) = vars.iter().find(|(k, _)| k == cand) {
                return Some(hex.clone());
            }
        }
        None
    };

    let accent = pick(&[
        "--brand-experiment",
        "--accent",
        "--accent-color",
        "--main-color",
        "--theme-color",
        "--bd-blue",
        "--highlight",
        "--primary-color",
        "--main-accent",
    ])
    .unwrap_or_else(|| "#92caff".to_owned());

    let background = pick(&[
        "--background-primary",
        "--bg-primary",
        "--background-color",
        "--main-background",
        "--background",
        "--surface-background",
        "--primary-background",
        "--background-secondary",
    ])
    .unwrap_or_else(|| "#151921".to_owned());

    let text_color = pick(&["--text-normal", "--text-color", "--main-text", "--fg"])
        .unwrap_or_else(|| contrast_text_for_hex(&background).to_owned());

    let (sanitized_css, skipped_imports) = strip_external_imports(css);

    BdThemeParsed {
        name,
        author,
        version,
        description,
        accent,
        background,
        text_color,
        sanitized_css,
        skipped_imports,
    }
}

/// Importiert eine BetterDiscord-`.theme.css`-Datei als lokalen Oxyd-Mod.
/// Extrahiert Metadaten und Farbpalette für Oxyd und legt das (um externe
/// `@import`-URLs bereinigte) Stylesheet als `page_styles` für `discord.com` ab.
pub fn import_betterdiscord_theme(path: &Path) -> io::Result<BdImportResult> {
    let root = mods_dir()
        .ok_or_else(|| io::Error::other("Mods sind in privaten Sitzungen schreibgeschützt."))?;
    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Die gewählte Datei ist kein reguläres Stylesheet.",
        ));
    }
    if meta.len() > MAX_CSS_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Theme-Datei ist größer als 256 KiB.",
        ));
    }
    let css = fs::read_to_string(path)?;
    let fallback_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Theme")
        .trim_end_matches(".theme.css")
        .trim_end_matches(".css");
    let parsed = parse_betterdiscord_theme(&css, fallback_name);
    let id = slugify_bd_id(&parsed.name);
    if !is_safe_id(&id) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Konnte keine gültige Mod-ID erzeugen.",
        ));
    }
    let dir = root.join(&id);
    if dir.symlink_metadata().is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(io::Error::other("Mod-Zielpfad ist ein Symlink."));
    }
    fs::create_dir_all(dir.join("webmodding"))?;

    let (ah, asat, al) = hex_to_hsl(&parsed.accent);
    let (bh, bsat, bl) = hex_to_hsl(&parsed.background);
    let desc = if parsed.description.is_empty() {
        "Aus BetterDiscord (.theme.css) importiert.".to_owned()
    } else {
        parsed.description.clone()
    };

    let manifest = json!({
        "name": parsed.name,
        "description": desc,
        "developer": { "name": parsed.author },
        "manifest_version": 3,
        "version": parsed.version,
        "mod": {
            "payload": {
                "theme": {
                    "dark": {
                        "gx_accent": { "h": ah, "s": asat, "l": al },
                        "gx_secondary_base": { "h": bh, "s": bsat, "l": bl }
                    },
                    "light": {
                        "gx_accent": { "h": ah, "s": asat, "l": al.min(55.0) },
                        "gx_secondary_base": { "h": bh, "s": bsat.min(30.0), "l": 94.0 }
                    }
                },
                "wallpaper": {
                    "dark": { "color": parsed.background, "text_color": parsed.text_color },
                    "light": { "color": "#f5f7fa", "text_color": "#141820" }
                },
                "page_styles": [
                    {
                        "matches": ["https://discord.com/*", "https://*.discord.com/*"],
                        "css": ["webmodding/discord.css"]
                    }
                ]
            }
        }
    });

    fs::write(dir.join("manifest.json"), serde_json::to_vec_pretty(&manifest)?)?;
    fs::write(dir.join("webmodding/discord.css"), parsed.sanitized_css)?;
    let _ = set_active(Some(&id));

    Ok(BdImportResult {
        id,
        name: parsed.name,
        accent: parsed.accent,
        background: parsed.background,
        skipped_imports: parsed.skipped_imports,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_hsl_to_hex() {
        assert_eq!(hsl_to_hex(0.0, 100.0, 50.0), "#ff0000");
        assert_eq!(hsl_to_hex(120.0, 100.0, 50.0), "#00ff00");
        assert_eq!(hsl_to_hex(240.0, 100.0, 50.0), "#0000ff");
        assert_eq!(hsl_to_hex(0.0, 0.0, 0.0), "#000000");
        assert_eq!(hsl_to_hex(0.0, 0.0, 100.0), "#ffffff");
    }

    #[test]
    fn rejects_path_traversal() {
        let base = Path::new("/tmp/oxyd-mod");
        assert!(safe_rel_path(base, "../secret.css").is_none());
        assert!(safe_rel_path(base, "/etc/passwd").is_none());
        assert!(safe_rel_path(base, "sub/../../x").is_none());
        assert_eq!(
            safe_rel_path(base, "webmodding/style.css"),
            Some(PathBuf::from("/tmp/oxyd-mod/webmodding/style.css"))
        );
    }

    #[test]
    fn mod_wallpaper_rejects_symlink_escape() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("oxyd-mod-wall-{}-{unique}", std::process::id()));
        let dir = root.join("mods").join("m");
        std::fs::create_dir_all(&dir).unwrap();
        let outside = root.join("geheim.png");
        std::fs::write(&outside, b"secret").unwrap();
        if let Err(error) = std::os::windows::fs::symlink_file(&outside, dir.join("link.png")) {
            let _ = std::fs::remove_dir_all(&root);
            if error.raw_os_error() == Some(1314) {
                return; // Ohne Symlink-Berechtigung keine Prüfung möglich.
            }
            panic!("Symlink-Anlage fehlgeschlagen: {error}");
        }
        let manifest = serde_json::json!({
            "mod": {"payload": {"wallpaper": {"dark": {"image": "link.png"}}}}
        });
        assert!(
            load_mod_wallpaper_from_dir(&dir, &manifest, theme::Mode::Dark).is_none(),
            "Symlink ausserhalb des Mod-Ordners darf nicht gelesen werden"
        );
        // Ein regulaeres Bild im Mod-Ordner funktioniert weiterhin.
        std::fs::write(dir.join("ok.png"), b"png").unwrap();
        let manifest = serde_json::json!({
            "mod": {"payload": {"wallpaper": {"dark": {"image": "ok.png"}}}}
        });
        let ok = load_mod_wallpaper_from_dir(&dir, &manifest, theme::Mode::Dark).unwrap();
        assert!(
            ok.image_data_url
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn matches_chrome_style_url_patterns() {
        assert!(url_matches_pattern(
            "https://*.example.com/*",
            "https://docs.example.com/intro"
        ));
        assert!(url_matches_pattern(
            "https://*.example.com/*",
            "https://example.com/"
        ));
        assert!(!url_matches_pattern(
            "https://*.example.com/*",
            "http://example.com/"
        ));
        assert!(!url_matches_pattern(
            "https://*.example.com/*",
            "https://evil-example.com/"
        ));
        assert!(url_matches_pattern(
            "*://example.org/app/*",
            "https://example.org/app/view"
        ));
        assert!(!url_matches_pattern(
            "*://example.org/app/*",
            "https://example.org/other"
        ));
    }

    #[test]
    fn base64_encodes_properly() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"Oxyd"), "T3h5ZA==");
    }

    #[test]
    fn converts_hex_to_hsl() {
        assert_eq!(hex_to_hsl("#ff0000"), (0.0, 100.0, 50.0));
        assert_eq!(hex_to_hsl("#00ff00"), (120.0, 100.0, 50.0));
        assert_eq!(hex_to_hsl("#0000ff"), (240.0, 100.0, 50.0));
        assert_eq!(hex_to_hsl("#000000"), (0.0, 0.0, 0.0));
    }

    #[test]
    fn parses_css_colors() {
        assert_eq!(parse_css_color_to_hex("#abc"), Some("#aabbcc".to_owned()));
        assert_eq!(
            parse_css_color_to_hex("#112233cc !important"),
            Some("#112233".to_owned())
        );
        assert_eq!(
            parse_css_color_to_hex("rgb(16, 32, 48)"),
            Some("#102030".to_owned())
        );
        assert_eq!(
            parse_css_color_to_hex("rgba(255, 128, 0, 0.5)"),
            Some("#ff8000".to_owned())
        );
        assert_eq!(parse_css_color_to_hex("var(--other)"), None);
    }

    #[test]
    fn parses_betterdiscord_theme_and_strips_remote_imports() {
        let sample = r#"/**
 * @name Midnight OLED
 * @author Dominik
 * @version 2.1.0
 * @description Tiefschwarz mit Blau-Akzent
 */
@import url("https://example.com/remote.css");
:root {
  /* --accent: #ff0000; */
  --background-primary: #0a0c10;
  --brand-experiment: #5865f2;
  --text-normal: rgb(235, 238, 245);
}
"#;
        let parsed = parse_betterdiscord_theme(sample, "fallback");
        assert_eq!(parsed.name, "Midnight OLED");
        assert_eq!(parsed.author, "Dominik");
        assert_eq!(parsed.version, "2.1.0");
        assert_eq!(parsed.description, "Tiefschwarz mit Blau-Akzent");
        assert_eq!(parsed.background, "#0a0c10");
        assert_eq!(parsed.accent, "#5865f2");
        assert_eq!(parsed.text_color, "#ebeef5");
        assert_eq!(parsed.skipped_imports, 1);
        assert!(!parsed.sanitized_css.contains("https://example.com/remote.css"));
    }

    #[test]
    fn page_styles_reject_traversal_missing_base_and_junction_escape() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("oxyd-mod-css-{}-{unique}", std::process::id()));
        let dir = root.join("mods").join("m");
        let outside = root.join("outside");
        std::fs::create_dir_all(dir.join("webmodding")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(dir.join("webmodding/ok.css"), "body { color: red; }").unwrap();
        std::fs::write(outside.join("secret.css"), "body { content: 'secret'; }").unwrap();

        let manifest = serde_json::json!({
            "mod": {"payload": {"page_styles": [{
                "matches": ["https://example.com/*"],
                "css": ["webmodding/ok.css", "../../outside/secret.css"]
            }]}}
        });
        let css = page_styles_css_from_dir(&dir, &manifest, "https://example.com/test").unwrap();
        assert!(css.contains("color: red"));
        assert!(!css.contains("secret"));

        assert!(page_styles_css_from_dir(&root.join("missing"), &manifest, "https://example.com/").is_none());

        #[cfg(windows)]
        {
            let junction = dir.join("escape");
            let status = std::process::Command::new("cmd.exe")
                .args(["/C", "mklink", "/J"])
                .arg(&junction)
                .arg(&outside)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            if status.is_ok_and(|s| s.success()) {
                let j_manifest = serde_json::json!({
                    "mod": {"payload": {"page_styles": [{
                        "matches": ["https://example.com/*"],
                        "css": ["escape/secret.css"]
                    }]}}
                });
                assert!(
                    page_styles_css_from_dir(&dir, &j_manifest, "https://example.com/test").is_none(),
                    "Junction aus dem Mod-Ordner darf nicht gelesen werden"
                );
                let _ = std::fs::remove_dir(&junction);
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn strip_external_imports_blocks_obfuscated_imports_and_external_urls() {
        let css = r#"/** @name Test @import url("https://meta.invalid/skip") */
  /* c */ @IMPORT /* c */ URL( "https://example.com/a.css" ) screen;
body { color: #fff; } @import '//cdn.example.com/b.css'; a { background: #000; }
@\69mport url('http://example.com/c.css');
@import
  url("https://example.com/multi.css")
  all;
@import url("./local.css");
@import "sub/theme.css";
@import url("data:text/css,body{margin:0}");
@font-face { src: url("https://fonts.example/f.woff2") format("woff2"); }
.ok {
  background: url("./bg.png");
  mask: url("data:image/svg+xml;base64,AAAA");
  content: "url(https://literal.example/not-fetched)";
}
.bad {
  background-image: \75rl(https://tracker.example/p.png);
  cursor: url( //tracker.example/c.cur ), auto;
  color: var(--x);
}
/* @import url("https://commented.example/ignored.css"); */
.fn { custom: my-url("https://not-css-url.example/keep"); }
"#;
        let (cleaned, skipped) = strip_external_imports(css);
        assert_eq!(skipped, 7, "cleaned:\n{cleaned}");
        assert!(!cleaned.contains("example.com/a.css"));
        assert!(!cleaned.contains("cdn.example.com/b.css"));
        assert!(!cleaned.contains("example.com/c.css"));
        assert!(!cleaned.contains("example.com/multi.css"));
        assert!(!cleaned.contains("fonts.example/f.woff2"));
        assert!(!cleaned.contains("tracker.example/p.png"));
        assert!(!cleaned.contains("tracker.example/c.cur"));
        assert!(cleaned.contains("@import url(\"./local.css\");"));
        assert!(cleaned.contains("@import \"sub/theme.css\";"));
        assert!(cleaned.contains("@import url(\"data:text/css,body{margin:0}\");"));
        assert!(cleaned.contains("url(\"./bg.png\")"));
        assert!(cleaned.contains("url(\"data:image/svg+xml;base64,AAAA\")"));
        assert!(cleaned.contains("content: \"url(https://literal.example/not-fetched)\";"));
        assert!(cleaned.contains("body { color: #fff; }"));
        assert!(cleaned.contains("a { background: #000; }"));
        assert!(cleaned.contains("meta.invalid/skip"));
        assert!(cleaned.contains("commented.example/ignored.css"));
        assert!(cleaned.contains("my-url(\"https://not-css-url.example/keep\")"));
    }

    #[test]
    fn slugifies_bd_ids_safely() {
        assert_eq!(slugify_bd_id("Midnight OLED (v2)!"), "bd-midnight-oled-v2");
        assert_eq!(slugify_bd_id("!!!"), "bd-theme");
        assert!(is_safe_id(&slugify_bd_id("Frosted Glass 2.0")));
    }
}
