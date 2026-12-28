//! Dialog-Handler für JavaScript (`alert`/`confirm`/`prompt`/`beforeunload`),
//! Berechtigungsanfragen (`PermissionHandler`) und den PDF-Export beim Drucken
//! (`Strg+P` / `window.print()`).
//!
//! Hintergrund: Oxyds Inhalts-Tabs laufen mit `RuntimeStyle::ALLOY` und einer
//! eigenen Tab-Leiste/Omnibox. In Alloy bringt CEF keine Chrome-Bubbles oder
//! modalen JS-Dialoge mit: Ohne eigene Handler blieben `alert()` (Seite friert
//! dauerhaft ein) und `Notification.requestPermission()` ohne Antwort hängen.
//!
//! Alle sichtbaren Dialoge laufen nicht-blockierend über den gemeinsamen
//! `chrome::dialogs`-Host (Tab-Modal-Sheets, verankerte Berechtigungs-Bubbles
//! und kompakte Toasts) auf dem CEF-UI-Thread und rufen jeden CEF-Callback
//! genau einmal. Im Headless-Modus öffnen sie kein Fenster, sondern antworten
//! sofort (nie blockierend, damit Agenten-`goto`/`down` nicht an Dialogen hängt).

use super::chrome::dialogs::{self, DialogResult, ModalSpec};
use cef::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

fn display_origin(origin_url: Option<&CefString>) -> String {
    let raw = origin_url.map(CefString::to_string).unwrap_or_default();
    if let Ok(u) = url::Url::parse(&raw)
        && matches!(u.scheme(), "http" | "https")
        && let Some(host) = u.host_str()
    {
        return match u.port() {
            Some(p) => format!("{host}:{p}"),
            None => host.to_owned(),
        };
    }
    "dieser Oxyd-Seite".to_owned()
}

fn message_text(text: Option<&CefString>, fallback: &str) -> String {
    let s = text.map(CefString::to_string).unwrap_or_default();
    let s = s.replace('\0', " ");
    let s = s.trim();
    if s.is_empty() {
        fallback.to_owned()
    } else {
        s.chars().take(1200).collect()
    }
}

fn default_prompt_value(text: Option<&CefString>) -> String {
    text.map(CefString::to_string)
        .unwrap_or_default()
        .replace('\0', " ")
        .chars()
        .take(2048)
        .collect()
}

// Schutz vor Alert-Spam-Schleifen: Maximal 5 sichtbare Dialoge pro 10 s und Browser.
// WICHTIG: CEF ruft `on_reset_dialog_state` nach JEDEM geschlossenen Custom-Dialog
// (innerhalb von cont() -> DialogClosed -> CancelDialogs) sowie bei echter
// Navigation auf. Deshalb darf `on_reset_dialog_state` aktive (< 10 s) Eintraege
// in DIALOG_TIMES NICHT leeren – das Zeitfenster regelt sich selbst ueber
// `Instant::elapsed()`. DIALOG_GEN verwirft geplante UI-Tasks, die durch ein
// Reset bereits hinfaellig geworden sind.
thread_local! {
    static DIALOG_TIMES: RefCell<HashMap<i32, Vec<Instant>>> = RefCell::new(HashMap::new());
    static DIALOG_GEN: RefCell<HashMap<i32, u64>> = RefCell::new(HashMap::new());
    static RESETTING_JS_BROWSER: Cell<Option<i32>> = const { Cell::new(None) };
    static DISMISSING_PERMISSION_PROMPT: Cell<Option<(i32, u64)>> = const { Cell::new(None) };
    static LAST_PDF_EXPORT: RefCell<HashMap<(i32, bool), Instant>> = RefCell::new(HashMap::new());
}

struct ScopedCell<T: Copy + 'static> {
    cell: &'static std::thread::LocalKey<Cell<Option<T>>>,
    prev: Option<T>,
}

impl<T: Copy + 'static> ScopedCell<T> {
    fn set(cell: &'static std::thread::LocalKey<Cell<Option<T>>>, value: T) -> Self {
        let prev = cell.with(|c| c.replace(Some(value)));
        Self { cell, prev }
    }
}

impl<T: Copy + 'static> Drop for ScopedCell<T> {
    fn drop(&mut self) {
        self.cell.with(|c| c.set(self.prev));
    }
}

fn dialog_gen(browser_id: i32) -> u64 {
    DIALOG_GEN.with(|m| m.borrow().get(&browser_id).copied().unwrap_or(0))
}

fn bump_dialog_gen(browser_id: i32) {
    DIALOG_GEN.with(|m| {
        let mut m = m.borrow_mut();
        let entry = m.entry(browser_id).or_insert(0);
        *entry = entry.wrapping_add(1);
    });
}

fn prune_expired_dialog_times(browser_id: i32) {
    DIALOG_TIMES.with(|map| {
        let mut map = map.borrow_mut();
        if let Some(list) = map.get_mut(&browser_id) {
            list.retain(|t| t.elapsed() < Duration::from_secs(10));
            if list.is_empty() {
                map.remove(&browser_id);
            }
        }
    });
}

fn allow_visible_dialog(browser_id: i32) -> bool {
    DIALOG_TIMES.with(|map| {
        let mut map = map.borrow_mut();
        if map.len() > 256 {
            map.retain(|_, v| v.iter().any(|t| t.elapsed() < Duration::from_secs(10)));
        }
        let list = map.entry(browser_id).or_default();
        list.retain(|t| t.elapsed() < Duration::from_secs(10));
        if list.len() >= 5 {
            return false;
        }
        list.push(Instant::now());
        true
    })
}

fn allow_pdf_export(browser_id: i32, user_initiated: bool) -> bool {
    let min_gap = if user_initiated {
        Duration::from_secs(2)
    } else {
        Duration::from_secs(15)
    };
    LAST_PDF_EXPORT.with(|map| {
        let mut map = map.borrow_mut();
        if map.len() > 256 {
            map.retain(|_, t| t.elapsed() < Duration::from_secs(120));
        }
        if let Some(last) = map.get(&(browser_id, user_initiated))
            && last.elapsed() < min_gap
        {
            return false;
        }
        map.insert((browser_id, user_initiated), Instant::now());
        true
    })
}

fn default_js_success(is_before_unload: bool, dialog_type: JsdialogType) -> i32 {
    if is_before_unload || dialog_type == JsdialogType::ALERT {
        1
    } else {
        0
    }
}

// Sichtbare JS-Dialoge starten in einem eigenen UI-Task (nach dem Return des
// CEF-Handlers), damit CEF seinen internen Dialog-State (z. B. innerhalb von
// `try_close_browser`) erst vollstaendig abschliesst, bevor das Tab-Modal-
// Fenster angelegt wird.
#[derive(Clone)]
struct JsDialogParams {
    origin: String,
    dialog_type: JsdialogType,
    text: String,
    default_text: String,
    is_before_unload: bool,
}

wrap_task! {
    struct JsDialogRunTask {
        browser_id: Option<i32>,
        params: JsDialogParams,
        generation: u64,
        callback: JsdialogCallback,
    }
    impl Task {
        fn execute(&self) {
            let key_id = self.browser_id.unwrap_or(0);
            let fallback_ok = default_js_success(self.params.is_before_unload, self.params.dialog_type);
            // Nach einem Reset (z. B. Navigation oder CDP handleJavaScriptDialog) ist der
            // Dialog bereits abgebrochen bzw. veraltet: Callback genau einmal explizit
            // mit sicherem Standard beenden, statt ein veraltetes Modal anzuzeigen.
            if dialog_gen(key_id) != self.generation || super::headless_active() {
                self.callback.cont(fallback_ok, None);
                return;
            }

            let spec = if self.params.is_before_unload {
                let body = if self.params.text.is_empty() {
                    "Möchtest du diese Seite wirklich verlassen?\nNicht gespeicherte Änderungen gehen möglicherweise verloren.".to_owned()
                } else {
                    format!("{}\n\nMöchtest du diese Seite wirklich verlassen?", self.params.text)
                };
                ModalSpec::before_unload(body)
            } else {
                match self.params.dialog_type {
                    JsdialogType::ALERT => ModalSpec::alert(
                        format!("Meldung von {}", self.params.origin),
                        self.params.text.clone(),
                    ),
                    JsdialogType::CONFIRM => ModalSpec::confirm(
                        format!("Frage von {}", self.params.origin),
                        self.params.text.clone(),
                        "OK",
                        "Abbrechen",
                    ),
                    JsdialogType::PROMPT => ModalSpec::prompt(
                        format!("Eingabe von {}", self.params.origin),
                        self.params.text.clone(),
                        self.params.default_text.clone(),
                    ),
                    _ => {
                        self.callback.cont(fallback_ok, None);
                        return;
                    }
                }
            };

            let cb = self.callback.clone();
            let is_before_unload = self.params.is_before_unload;
            let dialog_type = self.params.dialog_type;
            dialogs::show_modal(self.browser_id, spec, move |res| {
                let reset = RESETTING_JS_BROWSER.with(|r| r.get()) == Some(key_id);
                if is_before_unload {
                    // Dismiss (implizites Schliessen oder Queue-Purge) darf ohne
                    // sichtbare Nutzerbestaetigung nie „Verlassen“ ausloesen.
                    let ok = if matches!(res, DialogResult::Dismiss) {
                        0
                    } else if reset {
                        fallback_ok
                    } else {
                        i32::from(matches!(res, DialogResult::Submit(_)))
                    };
                    cb.cont(ok, None);
                    return;
                }
                match dialog_type {
                    JsdialogType::ALERT => cb.cont(1, None),
                    JsdialogType::CONFIRM => {
                        let ok = i32::from(!reset && matches!(res, DialogResult::Submit(_)));
                        cb.cont(ok, None);
                    }
                    JsdialogType::PROMPT => {
                        if reset {
                            cb.cont(0, None);
                        } else if let DialogResult::Submit(map) = res {
                            let val = map.get("value").map(String::as_str).unwrap_or("");
                            let val_cef = CefString::from(val);
                            cb.cont(1, Some(&val_cef));
                        } else {
                            cb.cont(0, None);
                        }
                    }
                    _ => cb.cont(fallback_ok, None),
                }
            });
        }
    }
}

wrap_jsdialog_handler! {
    pub struct OxydJsDialogs;
    impl JsdialogHandler {
        fn on_jsdialog(
            &self,
            browser: Option<&mut Browser>,
            origin_url: Option<&CefString>,
            dialog_type: JsdialogType,
            msg: Option<&CefString>,
            default_prompt_text: Option<&CefString>,
            callback: Option<&mut JsdialogCallback>,
            suppress_message: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            let Some(cb) = callback else { return 0; };
            if super::headless_active() {
                let ok = if dialog_type == JsdialogType::ALERT { 1 } else { 0 };
                cb.cont(ok, None);
                return 1;
            }
            let browser_id = browser.as_ref().map(|b| b.identifier());
            let key_id = browser_id.unwrap_or(0);
            if !allow_visible_dialog(key_id) {
                if let Some(s) = suppress_message {
                    *s = 1;
                }
                return 0;
            }
            let params = JsDialogParams {
                origin: display_origin(origin_url),
                dialog_type,
                text: message_text(msg, ""),
                default_text: default_prompt_value(default_prompt_text),
                is_before_unload: false,
            };
            let mut task = JsDialogRunTask::new(
                browser_id,
                params,
                dialog_gen(key_id),
                cb.clone(),
            );
            if post_task(ThreadId::UI, Some(&mut task)) == 0 {
                cb.cont(default_js_success(false, dialog_type), None);
            }
            1
        }

        fn on_before_unload_dialog(
            &self,
            browser: Option<&mut Browser>,
            msg: Option<&CefString>,
            _is_reload: ::std::os::raw::c_int,
            callback: Option<&mut JsdialogCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(cb) = callback else { return 0; };
            if super::headless_active() {
                cb.cont(1, None);
                return 1;
            }
            let browser_id = browser.as_ref().map(|b| b.identifier());
            let key_id = browser_id.unwrap_or(0);
            let params = JsDialogParams {
                origin: display_origin(None),
                dialog_type: JsdialogType::CONFIRM,
                text: message_text(msg, ""),
                default_text: String::new(),
                is_before_unload: true,
            };
            let mut task = JsDialogRunTask::new(
                browser_id,
                params,
                dialog_gen(key_id),
                cb.clone(),
            );
            if post_task(ThreadId::UI, Some(&mut task)) == 0 {
                cb.cont(1, None);
            }
            1
        }

        fn on_reset_dialog_state(&self, browser: Option<&mut Browser>) {
            // Wird von CEF sowohl bei Navigation als auch bei jedem normalen
            // cont() (DialogClosed -> CancelDialogs) aufgerufen. Daher hier nur
            // die Generation erhoehen (verhindert veraltete wartende Tasks),
            // abgelaufene Zeitstempel aufraeumen und offene Tab-Dialoge schliessen –
            // niemals frische (< 10 s) DIALOG_TIMES loeschen.
            let Some(browser) = browser else { return; };
            let id = browser.identifier();
            bump_dialog_gen(id);
            prune_expired_dialog_times(id);
            if !super::headless_active() {
                let _guard = ScopedCell::set(&RESETTING_JS_BROWSER, id);
                dialogs::reset_js_dialogs(id);
            }
        }
    }
}

// Bitwerte aus cef_permission_request_types_t (include/internal/cef_types.h).
const PERM_CAMERA_PTZ: u32 = 1 << 1;
const PERM_CAMERA_STREAM: u32 = 1 << 2;
const PERM_CLIPBOARD: u32 = 1 << 4;
const PERM_GEOLOCATION: u32 = 1 << 8;
const PERM_MIC_STREAM: u32 = 1 << 12;
const PERM_NOTIFICATIONS: u32 = 1 << 15;

// Bitwerte aus cef_media_access_permission_types_t.
const MEDIA_AUDIO_CAPTURE: u32 = 1 << 0;
const MEDIA_VIDEO_CAPTURE: u32 = 1 << 1;
const MEDIA_DESKTOP_AUDIO: u32 = 1 << 2;
const MEDIA_DESKTOP_VIDEO: u32 = 1 << 3;

fn describe_media_permissions(mask: u32) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if mask & MEDIA_AUDIO_CAPTURE != 0 {
        parts.push("dein Mikrofon");
    }
    if mask & MEDIA_VIDEO_CAPTURE != 0 {
        parts.push("deine Kamera");
    }
    if mask & MEDIA_DESKTOP_VIDEO != 0 {
        parts.push("deinen Bildschirm");
    }
    if mask & MEDIA_DESKTOP_AUDIO != 0 {
        parts.push("deinen Systemton");
    }
    if parts.is_empty() {
        return "Medienzugriff".to_owned();
    }
    parts.join(" und ")
}

fn describe_request_permissions(mask: u32) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if mask & PERM_NOTIFICATIONS != 0 {
        parts.push("Benachrichtigungen anzeigen");
    }
    if mask & PERM_GEOLOCATION != 0 {
        parts.push("deinen Standort abfragen");
    }
    if mask & PERM_MIC_STREAM != 0 {
        parts.push("dein Mikrofon verwenden");
    }
    if mask & (PERM_CAMERA_STREAM | PERM_CAMERA_PTZ) != 0 {
        parts.push("deine Kamera verwenden");
    }
    if mask & PERM_CLIPBOARD != 0 {
        parts.push("die Zwischenablage lesen");
    }
    if parts.is_empty() {
        return "eine Website-Berechtigung nutzen".to_owned();
    }
    parts.join(", ")
}

fn permission_icon(mask: u32) -> &'static str {
    let has_notifications = mask & PERM_NOTIFICATIONS != 0;
    let has_location = mask & PERM_GEOLOCATION != 0;
    let has_camera = mask & (PERM_CAMERA_STREAM | PERM_CAMERA_PTZ) != 0;
    let has_mic = mask & PERM_MIC_STREAM != 0;
    let has_clipboard = mask & PERM_CLIPBOARD != 0;
    let known_mask = PERM_NOTIFICATIONS
        | PERM_GEOLOCATION
        | PERM_CAMERA_STREAM
        | PERM_CAMERA_PTZ
        | PERM_MIC_STREAM
        | PERM_CLIPBOARD;
    let has_other = (mask & !known_mask) != 0;
    let category_count = usize::from(has_notifications)
        + usize::from(has_location)
        + usize::from(has_camera)
        + usize::from(has_mic)
        + usize::from(has_clipboard)
        + usize::from(has_other);
    if category_count != 1 {
        return "shield";
    }
    if has_notifications {
        "bell"
    } else if has_location {
        "location"
    } else if has_camera {
        "camera"
    } else if has_mic {
        "mic"
    } else if has_clipboard {
        "clipboard"
    } else {
        "shield"
    }
}

fn media_permission_icon(mask: u32) -> &'static str {
    if mask & (MEDIA_DESKTOP_VIDEO | MEDIA_DESKTOP_AUDIO) != 0 {
        "screen"
    } else if mask & MEDIA_VIDEO_CAPTURE != 0 {
        "camera"
    } else if mask & MEDIA_AUDIO_CAPTURE != 0 {
        "mic"
    } else {
        "shield"
    }
}

fn permission_prompt_result(result: &DialogResult) -> PermissionRequestResult {
    match result {
        DialogResult::Submit(_) => PermissionRequestResult::ACCEPT,
        DialogResult::Secondary => PermissionRequestResult::DENY,
        DialogResult::Dismiss | DialogResult::Danger | DialogResult::Action => {
            PermissionRequestResult::DISMISS
        }
    }
}

wrap_permission_handler! {
    pub struct OxydPermissions;
    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(cb) = callback else { return 0; };
            if super::headless_active() || super::session::tor() {
                cb.cancel();
                return 1;
            }
            let browser_id = browser.as_ref().map(|b| b.identifier()).unwrap_or(0);
            let origin = display_origin(requesting_origin);
            let what = describe_media_permissions(requested_permissions);
            let title = format!("Berechtigung für {origin}");
            let message = format!("„{origin}“ möchte {what} verwenden.");
            let icon = media_permission_icon(requested_permissions);
            let cb = cb.clone();
            dialogs::show_permission(browser_id, None, icon, &title, &message, move |res| {
                let granted = if matches!(res, DialogResult::Submit(_)) {
                    requested_permissions
                } else {
                    0
                };
                cb.cont(granted);
            });
            1
        }

        fn on_show_permission_prompt(
            &self,
            browser: Option<&mut Browser>,
            prompt_id: u64,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(cb) = callback else { return 0; };
            if super::headless_active() {
                cb.cont(PermissionRequestResult::DENY);
                return 1;
            }
            let browser_id = browser.as_ref().map(|b| b.identifier()).unwrap_or(0);
            let origin = display_origin(requesting_origin);
            let what = describe_request_permissions(requested_permissions);
            let title = format!("Berechtigung für {origin}");
            let message = format!("„{origin}“ möchte {what}.");
            let icon = permission_icon(requested_permissions);
            let cb = cb.clone();
            dialogs::show_permission(
                browser_id,
                Some(prompt_id),
                icon,
                &title,
                &message,
                move |res| {
                    // Wenn CEF den Prompt bereits ueber on_dismiss_permission_prompt
                    // beendet hat, den Callback nicht reentrant erneut ausloesen.
                    // Pro Browser scopen: prompt_id ist nur innerhalb eines WebContents eindeutig.
                    if DISMISSING_PERMISSION_PROMPT.with(|p| p.get()) == Some((browser_id, prompt_id)) {
                        return;
                    }
                    cb.cont(permission_prompt_result(&res));
                },
            );
            1
        }

        fn on_dismiss_permission_prompt(
            &self,
            browser: Option<&mut Browser>,
            prompt_id: u64,
            _result: PermissionRequestResult,
        ) {
            let browser_id = browser.as_ref().map(|b| b.identifier()).unwrap_or(0);
            let _guard = ScopedCell::set(&DISMISSING_PERMISSION_PROMPT, (browser_id, prompt_id));
            dialogs::dismiss_permission(prompt_id, browser_id);
        }
    }
}

// ---------------- PDF-Export beim Drucken ----------------

fn is_reserved_dos_stem(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    // Windows behandelt auch die hochgestellten Ziffern ¹²³ wie 123 (COM¹ = COM1).
    let normalized: String = base
        .chars()
        .map(|c| match c {
            '¹' => '1',
            '²' => '2',
            '³' => '3',
            c => c,
        })
        .collect();
    matches!(
        normalized.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    )
}

/// Bereinigt einen Datei- oder Seitennamen-Stamm zu einem sicheren Windows-Namen.
/// Schuetzt auch vor DOS-Geraetenamen wie `CON` oder `LPT1` (auch mit Endung).
fn clean_stem(raw: &str, fallback: &str, max_chars: usize) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '-',
            c if c.is_control() => '-',
            c => c,
        })
        .collect::<String>()
        .trim_matches(|c: char| c.is_whitespace() || c == '.')
        .to_owned();
    if is_reserved_dos_stem(&out) {
        out = format!("Oxyd-{out}");
    }
    if out.chars().count() > max_chars {
        out = out.chars().take(max_chars).collect();
    }
    out = out.trim_end_matches(|c: char| c.is_whitespace() || c == '.').to_owned();
    if out.is_empty() { fallback.to_owned() } else { out }
}

fn safe_pdf_stem(title: &str) -> String {
    clean_stem(title, "Oxyd-Seite", 80)
}

fn clean_ext(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(16)
        .collect()
}

fn join_name(stem: &str, ext: &str) -> String {
    if ext.is_empty() {
        stem.to_owned()
    } else {
        format!("{stem}.{ext}")
    }
}

fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let base = dir.join(join_name(stem, ext));
    if !base.exists() {
        return base;
    }
    for n in 1..500 {
        let candidate = dir.join(join_name(&format!("{stem} ({n})"), ext));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(join_name(
        &format!("{stem}-{}", std::process::id()),
        ext,
    ))
}

fn unique_pdf_path(dir: &Path, stem: &str) -> PathBuf {
    unique_path(dir, stem, "pdf")
}

/// Bestimmt den Zielpfad im Downloads-Ordner (`%USERPROFILE%\Downloads`) fuer
/// einen Download. Uebernimmt vom Server nur den reinen Dateinamen ohne Pfad
/// (Schutz gegen Path-Traversal), trennt die Endung vor dem Kuerzen des Stamms,
/// schuetzt DOS-Geraetenamen und verhindert das Ueberschreiben bestehender
/// Dateien durch angehaengte Zaehler (`(1)`, `(2)`, ...).
pub fn download_target_path(suggested_name: &str) -> PathBuf {
    let dir = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .map(|p| p.join("Downloads"))
        .unwrap_or_else(std::env::temp_dir);
    download_target_in(&dir, suggested_name)
}

fn download_target_in(dir: &Path, suggested_name: &str) -> PathBuf {
    let base_only = suggested_name
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| c.is_whitespace() || c == '.')
        .to_owned();
    if base_only.is_empty() {
        return unique_path(dir, "download", "");
    }
    match base_only.rfind('.') {
        Some(idx) if idx > 0 && idx + 1 < base_only.len() => {
            let ext = clean_ext(&base_only[idx + 1..]);
            if !ext.is_empty() {
                let stem = clean_stem(&base_only[..idx], "download", 80);
                return unique_path(dir, &stem, &ext);
            }
            let stem = clean_stem(&base_only, "download", 80);
            unique_path(dir, &stem, "")
        }
        _ => {
            let stem = clean_stem(&base_only, "download", 80);
            unique_path(dir, &stem, "")
        }
    }
}

pub fn browser_print_token() -> &'static str {
    static TOKEN: OnceLock<String> = OnceLock::new();
    TOKEN.get_or_init(|| {
        format!(
            "{:016x}{:016x}",
            RandomState::new().hash_one("oxyd-print-token-a"),
            RandomState::new().hash_one("oxyd-print-token-b")
        )
    })
}

fn shim_token() -> String {
    // Im Renderer-Prozess kommt das Token per Kommandozeilen-Switch vom
    // Browserprozess (on_before_child_process_launch). Fallback nur fuer Unit-Tests.
    if let Some(cl) = command_line_get_global() {
        let v = CefString::from(&cl.switch_value(Some(&CefString::from("oxyd-print-token")))).to_string();
        if v.len() == 32 && v.chars().all(|c| c.is_ascii_hexdigit()) {
            return v;
        }
    }
    browser_print_token().to_owned()
}

/// JavaScript-Shim fuer `window.print()`, synchron in `on_context_created`
/// ausgefuehrt (vor dem ersten Seitenskript, in jedem Haupt-Frame-Kontext).
/// Haelt Token und den nativen `Image`-Konstruktor nur in der Closure (nicht auf
/// `window` abrufbar) und macht `window.print` unveraenderbar gegen Ueberschreiben.
fn shim_script_for_token(token: &str) -> String {
    format!(
        r#"(() => {{
    if (window.__oxydPrintShimmed) return;
    try {{
        const ImgCtor = window.Image;
        const endpoint = 'oxyd-print://export?token={token}&p=';
        let seq = 0;
        const printFn = function print() {{
            try {{
                const img = new ImgCtor();
                img.src = endpoint + Date.now() + '-' + (++seq);
            }} catch (_) {{}}
        }};
        Object.defineProperty(window, '__oxydPrintShimmed', {{ value: true }});
        Object.defineProperty(window, 'print', {{
            value: printFn,
            writable: false,
            configurable: false,
            enumerable: true
        }});
    }} catch (_) {{}}
}})()"#
    )
}

pub fn print_shim_script() -> String {
    shim_script_for_token(&shim_token())
}

fn is_oxyd_print_url(url: &str) -> bool {
    url.starts_with("oxyd-print:")
}

fn matches_print_token(url: &str) -> bool {
    url.starts_with(&format!("oxyd-print://export?token={}&p=", browser_print_token()))
}

// Lockfreie Vordrosselung bereits auf dem IO-Thread VOR post_task, damit eine
// Webseite (auch mit gestohlenem Token) niemals die UI-Task-Queue fluten kann.
static SCRIPT_PRINT_TICK: AtomicU64 = AtomicU64::new(0);

fn claim_atomic_slot(slot: &AtomicU64, min_interval_ms: u64) -> bool {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    let now = (EPOCH
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis()
        .min(u64::MAX as u128) as u64)
        .saturating_add(1);
    loop {
        let prev = slot.load(Ordering::Relaxed);
        if prev != 0 && now.saturating_sub(prev) < min_interval_ms {
            return false;
        }
        if slot
            .compare_exchange(prev, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            return true;
        }
    }
}

/// Faengt `oxyd-print:`-Anfragen ab (darf niemals ins Netz/DNS/Tor laufen).
/// Gibt `true` zurueck, wenn es eine `oxyd-print:`-URL war (Aufrufer lehnt sie dann
/// immer per `Reject` ab). Loesst den stillen PDF-Export nur aus Bild-Subressourcen
/// (`is_navigation == 0`) mit gueltigem Token aus, hoechstens alle 15 s und bereits
/// vor `post_task` gedrosselt (Verschiebung auf den UI-Thread, da
/// `GetResourceRequestHandler` auf dem IO-Thread laeuft).
pub fn handle_print_scheme(
    browser: Option<&Browser>,
    frame: Option<&Frame>,
    url: &str,
    is_navigation: i32,
) -> bool {
    if !is_oxyd_print_url(url) {
        return false;
    }
    if super::headless_active() {
        // Im Headless ist der Shim ein harmloser No-op (kein Einfrieren, aber auch
        // keine ungefragten PDF-Dateien im Downloads-Ordner).
        return true;
    }
    let _ = frame; // CEF liefert hier bei about:blank-Subressourcen ohnehin den Hauptframe.
    // Nur Nicht-Navigations-Subressourcen mit gueltigem Token. CEF meldet `frame` bei
    // Subressourcen aus about:blank-Frames als Hauptframe, deshalb liegen die
    // verlaesslichen Schranken gegen Skript-Spam in Token + is_navigation == 0 +
    // 15-s-Atomardrosselung VOR post_task + stillem Export ohne modalen Dialog.
    if is_navigation == 0
        && matches_print_token(url)
        && claim_atomic_slot(&SCRIPT_PRINT_TICK, 15_000)
        && let Some(b) = browser
    {
        let mut task = StartPdfExportTask::new(b.clone());
        post_task(ThreadId::UI, Some(&mut task));
    }
    true
}

wrap_task! {
    struct StartPdfExportTask {
        browser: Browser,
    }
    impl Task {
        fn execute(&self) {
            // Aus Webseiten-Skript ausgeloeste Exporte schreiben still ohne modalen
            // Bestaetigungsdialog (so kann eine Seite keinen Popup-Spam erzeugen).
            print_page_as_pdf(Some(&self.browser), false);
        }
    }
}

/// Speichert die aktuelle Seite als PDF in den Windows-Downloads-Ordner
/// (`%USERPROFILE%\Downloads`). Bei `user_initiated` (Strg+P / Menue) folgt eine
/// Bestaetigung mit dem Pfad (max. 1x / 2 s); skriptausgeloest laeuft er still
/// (max. 1x / 15 s).
pub fn print_page_as_pdf(browser: Option<&Browser>, user_initiated: bool) {
    let Some(browser) = browser else { return };
    if !allow_pdf_export(browser.identifier(), user_initiated) {
        return;
    }
    let Some(host) = browser.host() else { return };
    let stem_base = browser
        .main_frame()
        .map(|f| {
            let url = CefString::from(&f.url()).to_string();
            url::Url::parse(&url)
                .ok()
                .and_then(|u| u.host_str().filter(|s| !s.is_empty()).map(str::to_owned))
                .unwrap_or_else(|| "Oxyd-Seite".to_owned())
        })
        .unwrap_or_else(|| "Oxyd-Seite".to_owned());
    let dir = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .map(|p| p.join("Downloads"))
        .unwrap_or_else(std::env::temp_dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("Oxyd: Downloads-Ordner nicht anlegbar ({}): {e}", dir.display());
        return;
    }
    let path = unique_pdf_path(&dir, &safe_pdf_stem(&stem_base));
    let path_str = path.to_string_lossy().to_string();
    let settings = PdfPrintSettings {
        print_background: 1,
        scale: 1.0,
        ..Default::default()
    };
    let target_window_id = super::chrome::for_browser_view(browser.identifier())
        .and_then(|v| v.window())
        .map(|w| w.id())
        .filter(|&id| id != 0);
    let mut cb =
        PdfDoneNotice::new(!super::headless_active() && user_initiated, target_window_id);
    let path_cef = CefString::from(path_str.as_str());
    host.print_to_pdf(Some(&path_cef), Some(&settings), Some(&mut cb));
}

fn format_pdf_saved_message(path: &str) -> String {
    let file_name = Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty());
    match file_name {
        Some(name) if name != path => format!("{name}\n{path}"),
        _ => path.to_owned(),
    }
}

fn strip_verbatim_prefix(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.into_owned()
    }
}

fn format_explorer_select_arg(raw_path: &str) -> Option<String> {
    if raw_path.is_empty()
        || raw_path.ends_with('\\')
        || raw_path.contains('"')
        || raw_path.chars().any(char::is_control)
    {
        return None;
    }
    Some(format!("/select,\"{raw_path}\""))
}

fn reveal_in_explorer(path: &Path) {
    use std::os::windows::process::CommandExt;

    let explorer = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .map(|root| root.join("explorer.exe"))
        .filter(|exe| exe.is_file())
        .unwrap_or_else(|| PathBuf::from("explorer.exe"));

    if let Ok(canonical) = std::fs::canonicalize(path)
        && canonical.is_file()
    {
        let clean = strip_verbatim_prefix(&canonical);
        if let Some(select_arg) = format_explorer_select_arg(&clean) {
            let _ = super::command(&explorer).raw_arg(select_arg).spawn();
            return;
        }
    }

    if let Some(parent) = path.parent()
        && let Ok(canonical_dir) = std::fs::canonicalize(parent)
        && canonical_dir.is_dir()
    {
        let clean = strip_verbatim_prefix(&canonical_dir);
        if !clean.is_empty() && !clean.chars().any(char::is_control) {
            let _ = super::command(&explorer).arg(clean).spawn();
        }
    }
}

wrap_pdf_print_callback! {
    pub struct PdfDoneNotice {
        show_dialog: bool,
        target_window_id: Option<i32>,
    }
    impl PdfPrintCallback {
        fn on_pdf_print_finished(&self, path: Option<&CefString>, ok: ::std::os::raw::c_int) {
            if !self.show_dialog || super::headless_active() {
                return;
            }
            let p = path.map(CefString::to_string).unwrap_or_default();
            if ok != 0 {
                let target = PathBuf::from(&p);
                let msg = format_pdf_saved_message(&p);
                let has_target = !p.is_empty()
                    && (target.is_file() || target.parent().is_some_and(Path::is_dir));
                let action_label = has_target.then_some("Ordner öffnen");
                let on_action: Option<Box<dyn FnOnce()>> = has_target.then(|| {
                    Box::new(move || reveal_in_explorer(&target)) as Box<dyn FnOnce()>
                });
                dialogs::show_toast_targeted(
                    self.target_window_id,
                    "check",
                    "PDF gespeichert",
                    &msg,
                    action_label,
                    8000,
                    on_action,
                );
            } else {
                let msg = if p.is_empty() {
                    "Die Seite konnte nicht als PDF gespeichert werden.".to_owned()
                } else {
                    format!("Die Seite konnte nicht als PDF gespeichert werden:\n{p}")
                };
                dialogs::show_toast_targeted(
                    self.target_window_id,
                    "warning",
                    "PDF-Export fehlgeschlagen",
                    &msg,
                    None,
                    8000,
                    None,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DialogResult, MEDIA_AUDIO_CAPTURE, MEDIA_DESKTOP_AUDIO, MEDIA_DESKTOP_VIDEO,
        MEDIA_VIDEO_CAPTURE, PERM_CAMERA_PTZ, PERM_CAMERA_STREAM, PERM_CLIPBOARD, PERM_GEOLOCATION,
        PERM_MIC_STREAM, PERM_NOTIFICATIONS, PermissionRequestResult, allow_visible_dialog,
        describe_media_permissions, describe_request_permissions, download_target_in,
        format_explorer_select_arg, media_permission_icon, permission_icon,
        permission_prompt_result, safe_pdf_stem, strip_verbatim_prefix, unique_pdf_path,
    };
    use std::collections::HashMap;
    use std::fs;
    use std::path::Path;

    #[test]
    fn pdf_stem_strips_windows_illegal_chars_and_reserved_names() {
        assert_eq!(safe_pdf_stem("Mein Bericht: 2026?"), "Mein Bericht- 2026-");
        assert_eq!(safe_pdf_stem("a/b\\c:d*e"), "a-b-c-d-e");
        assert_eq!(safe_pdf_stem("CON"), "Oxyd-CON");
        assert_eq!(safe_pdf_stem("   ...  "), "Oxyd-Seite");
        let long = "x".repeat(120);
        assert_eq!(safe_pdf_stem(&long).chars().count(), 80);
    }

    #[test]
    fn download_target_uses_only_base_name_and_safe_chars() {
        let dir = std::env::temp_dir().join(format!("oxyd-dl-name-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let p = download_target_in(&dir, "..\\..\\evil:bad\\name?.txt");
        assert_eq!(p.file_name().unwrap().to_string_lossy(), "name-.txt");
        assert_eq!(p.parent().unwrap(), dir.as_path());

        let fallback = download_target_in(&dir, "..");
        assert_eq!(fallback.file_name().unwrap().to_string_lossy(), "download");

        // DOS-Geraetenamen sind auch MIT Dateiendung reserviert.
        for reserved in ["CON.txt", "lpt1.pdf", "COM1", "NUL.log", "COM¹.txt", "LPT².pdf", "CONIN$", "CONOUT$", "CLOCK$"] {
            let rp = download_target_in(&dir, reserved);
            let fname = rp.file_name().unwrap().to_string_lossy().to_string();
            assert!(fname.starts_with("Oxyd-"), "unerwarteter Gerätename: {fname}");
            assert_ne!(fname, reserved);
        }

        // Lange Namen verlieren durch das Kuerzen ihre Endung nicht.
        let long = format!("{}.pdf", "a".repeat(200));
        let lp = download_target_in(&dir, &long);
        let lname = lp.file_name().unwrap().to_string_lossy();
        assert!(lname.ends_with(".pdf"), "Endung verloren: {lname}");
        assert!(lname.len() <= 90, "Dateiname zu lang: {lname}");

        // Endungslose Dateien bekommen kein erfundenes .bin angehaengt.
        fs::write(dir.join("README"), b"x").unwrap();
        let no_ext = download_target_in(&dir, "README");
        assert_eq!(no_ext.file_name().unwrap().to_string_lossy(), "README (1)");

        // Bereits existierende Dateien werden nie ueberschrieben.
        fs::write(dir.join("bericht.pdf"), b"x").unwrap();
        let coll = download_target_in(&dir, "bericht.pdf");
        assert_eq!(coll.file_name().unwrap().to_string_lossy(), "bericht (1).pdf");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unique_pdf_path_does_not_overwrite_existing_files() {
        let dir = std::env::temp_dir().join(format!("oxyd-pdf-path-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Test.pdf"), b"alt").unwrap();
        fs::write(dir.join("Test (1).pdf"), b"alt1").unwrap();
        let p = unique_pdf_path(&dir, "Test");
        assert_eq!(p.file_name().unwrap().to_string_lossy(), "Test (2).pdf");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn print_shim_uses_unguessable_token_and_rejects_wrong_urls() {
        // Reine String-/JS-Erzeugung pruefen, KEINE CEF-Aufrufe: libcef ist hier nicht
        // initialisiert (command_line_get_global waere vor CefInitialize ein CHECK-Breakpoint).
        let token = "0123456789abcdef0123456789abcdef";
        let script = super::shim_script_for_token(token);
        assert!(script.contains(&format!("oxyd-print://export?token={token}&p=")));
        assert!(script.contains("writable: false"));
        assert!(script.contains("configurable: false"));
        assert!(super::is_oxyd_print_url("oxyd-print://export?token=falsch&p=1"));
        assert!(!super::is_oxyd_print_url("https://example.com/"));
        assert!(!super::matches_print_token("oxyd-print://export?token=falsch&p=1"));
        assert!(!super::matches_print_token("oxyd-print://export/falsch?p=1"));
    }

    #[test]
    fn permission_results_map_dialog_outcomes() {
        assert_eq!(
            permission_prompt_result(&DialogResult::Submit(HashMap::new())),
            PermissionRequestResult::ACCEPT
        );
        assert_eq!(
            permission_prompt_result(&DialogResult::Secondary),
            PermissionRequestResult::DENY
        );
        assert_eq!(
            permission_prompt_result(&DialogResult::Dismiss),
            PermissionRequestResult::DISMISS
        );
        assert_eq!(
            permission_prompt_result(&DialogResult::Danger),
            PermissionRequestResult::DISMISS
        );
        assert_eq!(
            permission_prompt_result(&DialogResult::Action),
            PermissionRequestResult::DISMISS
        );
    }

    #[test]
    fn permission_icons_and_descriptions_match_dialog_contract() {
        assert_eq!(permission_icon(PERM_NOTIFICATIONS), "bell");
        assert_eq!(permission_icon(PERM_GEOLOCATION), "location");
        assert_eq!(permission_icon(PERM_CAMERA_STREAM), "camera");
        assert_eq!(permission_icon(PERM_CAMERA_STREAM | PERM_CAMERA_PTZ), "camera");
        assert_eq!(permission_icon(PERM_MIC_STREAM), "mic");
        assert_eq!(permission_icon(PERM_CLIPBOARD), "clipboard");
        assert_eq!(permission_icon(PERM_CAMERA_STREAM | PERM_MIC_STREAM), "shield");
        assert_eq!(permission_icon(1 << 20), "shield");
        assert_eq!(permission_icon(0), "shield");

        assert_eq!(media_permission_icon(MEDIA_DESKTOP_VIDEO), "screen");
        assert_eq!(media_permission_icon(MEDIA_DESKTOP_AUDIO), "screen");
        assert_eq!(media_permission_icon(MEDIA_VIDEO_CAPTURE), "camera");
        assert_eq!(media_permission_icon(MEDIA_VIDEO_CAPTURE | MEDIA_AUDIO_CAPTURE), "camera");
        assert_eq!(media_permission_icon(MEDIA_AUDIO_CAPTURE), "mic");
        assert_eq!(media_permission_icon(0), "shield");

        assert_eq!(
            describe_request_permissions(PERM_NOTIFICATIONS),
            "Benachrichtigungen anzeigen"
        );
        assert_eq!(
            describe_media_permissions(MEDIA_AUDIO_CAPTURE | MEDIA_VIDEO_CAPTURE),
            "dein Mikrofon und deine Kamera"
        );
    }

    #[test]
    fn dialog_rate_limit_caps_at_five_per_tab() {
        super::DIALOG_TIMES.with(|m| m.borrow_mut().clear());
        for _ in 0..5 {
            assert!(allow_visible_dialog(101));
        }
        assert!(!allow_visible_dialog(101));
        assert!(allow_visible_dialog(102));
        super::DIALOG_TIMES.with(|m| m.borrow_mut().clear());
    }

    #[test]
    fn explorer_select_arg_sanitizes_and_strips_verbatim_prefix() {
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\C:\Users\Test\Downloads\a.pdf")),
            r"C:\Users\Test\Downloads\a.pdf"
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\a.pdf")),
            r"\\server\share\a.pdf"
        );
        assert_eq!(
            format_explorer_select_arg(r"C:\Users\Test User\Downloads\a, b.pdf"),
            Some(r#"/select,"C:\Users\Test User\Downloads\a, b.pdf""#.to_owned())
        );
        assert_eq!(format_explorer_select_arg(""), None);
        assert_eq!(format_explorer_select_arg(r"C:\Users\"), None);
        assert_eq!(format_explorer_select_arg(r#"C:\Users\"evil.pdf"#), None);
        assert_eq!(format_explorer_select_arg("C:\\Users\\bad\r\n.pdf"), None);
    }

    #[test]
    fn atomic_slot_coalesces_rapid_requests() {
        let slot = std::sync::atomic::AtomicU64::new(0);
        assert!(super::claim_atomic_slot(&slot, 60_000));
        assert!(!super::claim_atomic_slot(&slot, 60_000));
        assert!(!super::claim_atomic_slot(&slot, 60_000));
    }
}
