//! Native Windows-Dialoge für JavaScript (`alert`/`confirm`/`prompt`/`beforeunload`),
//! Berechtigungsanfragen und den PDF-Export beim Drucken (`Strg+P`).
//!
//! Hintergrund: Oxyds Inhalts-Tabs laufen mit `RuntimeStyle::ALLOY` und einer
//! eigenen Tab-Leiste/Omnibox. In Alloy bringt CEF keine Chrome-Bubbles oder
//! modalen JS-Dialoge mit: Ohne eigene Handler blieben `alert()` (Seite friert
//! dauerhaft ein) und `Notification.requestPermission()` ohne Antwort hängen.
//!
//! Alle Dialoge hier laufen in-process über Win32 (keine PowerShell-Prozesse)
//! synchron auf dem Browser-UI-Thread und rufen den CEF-Callback genau einmal.
//! Im Headless-Modus öffnen sie kein Fenster, sondern antworten sofort (nie
//! blockierend, damit Agenten-`goto`/`down` nicht an Dialogen hängt).

use cef::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::hash::{BuildHasher, RandomState};
use std::iter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::{GetStockObject, DEFAULT_GUI_FONT, LTGRAY_BRUSH};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const PROMPT_EDIT_ID: i32 = 1001;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(iter::once(0)).collect()
}

fn browser_owner_hwnd(browser: Option<&Browser>) -> HWND {
    browser
        .and_then(|b| b.host())
        .map(|h| {
            let raw = h.window_handle().0;
            raw.cast()
        })
        .unwrap_or(std::ptr::null_mut())
}

fn show_messagebox(owner: HWND, title: &str, text: &str, style: u32) -> i32 {
    let title_w = wide(title);
    let text_w = wide(text);
    unsafe { MessageBoxW(owner, text_w.as_ptr(), title_w.as_ptr(), style) }
}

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

// Schutz vor Alert-Spam-Schleifen: Maximal 5 sichtbare Dialoge pro 10 s und Browser.
// WICHTIG: CEF ruft `on_reset_dialog_state` nach JEDEM geschlossenen Custom-Dialog
// (innerhalb von cont() -> DialogClosed -> CancelDialogs) sowie bei echter
// Navigation auf. Deshalb darf `on_reset_dialog_state` DIALOG_TIMES NICHT leeren –
// das Zeitfenster regelt sich selbst ueber `Instant::elapsed()`.
// MODAL_DEPTH verhindert gestapelte modale Win32-Dialoge (MessageBoxW fuehrt eine
// eigene Message-Loop aus, in der CEF-UI-Tasks weiterlaufen koennen). DIALOG_GEN
// verwirft geplante Dialoge, die durch ein Reset bereits hinfällig geworden sind.
thread_local! {
    static DIALOG_TIMES: RefCell<HashMap<i32, Vec<Instant>>> = RefCell::new(HashMap::new());
    static DIALOG_GEN: RefCell<HashMap<i32, u64>> = RefCell::new(HashMap::new());
    static MODAL_DEPTH: Cell<u32> = const { Cell::new(0) };
    static ACTIVE_DIALOG_BROWSER: Cell<i32> = const { Cell::new(0) };
    static CLOSE_DUE_TO_RESET: Cell<bool> = const { Cell::new(false) };
    static LAST_PDF_EXPORT: RefCell<HashMap<(i32, bool), Instant>> = RefCell::new(HashMap::new());
}

struct ModalGuard;

impl ModalGuard {
    fn enter() -> Self {
        MODAL_DEPTH.with(|d| d.set(d.get().saturating_add(1)));
        Self
    }
}

impl Drop for ModalGuard {
    fn drop(&mut self) {
        MODAL_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    }
}

fn modal_is_open() -> bool {
    MODAL_DEPTH.with(|d| d.get() > 0)
}

// Da ModalGuard prozessweit nur EIN sichtbares Modalfenster zulaesst, genuegt eine
// threadlokale Browser-ID. Ein on_reset_dialog_state fuer Browser B darf niemals
// den offenen beforeunload-/Permission-Dialog von Browser A schliessen.
struct ActiveDialogGuard(i32);

impl ActiveDialogGuard {
    fn enter(browser_id: i32) -> Self {
        ACTIVE_DIALOG_BROWSER.with(|a| a.set(browser_id));
        Self(browser_id)
    }
}

impl Drop for ActiveDialogGuard {
    fn drop(&mut self) {
        ACTIVE_DIALOG_BROWSER.with(|a| {
            if a.get() == self.0 {
                a.set(0);
            }
        });
    }
}

fn active_dialog_belongs_to(browser_id: i32) -> bool {
    ACTIVE_DIALOG_BROWSER.with(|a| a.get()) == browser_id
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

// Schliesst nur unsere eigenen offenen Win32-Dialogfenster auf dem UI-Thread
// (per Titel bzw. eigener Prompt-Fensterklasse identifiziert – ein gegebenenfalls
// offener nativer Datei-Auswahldialog `#32770` hat diese Titel nicht).
// Laueft auf dem UI-Thread aus `on_reset_dialog_state` heraus: Wird das Schliessen
// eines sichtbaren Dialogs per PostMessageW angefordert, gibt die Schleife die Anzahl
// zurueck und setzt CLOSE_DUE_TO_RESET, damit der wartende Task kein veraltetes
// Ergebnis (z. B. spaetes Abbrechen eines bereits laufenden Verlassens) meldet.
unsafe extern "system" fn enum_own_dialog_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
    unsafe {
        let out = &mut *(lparam as *mut Vec<HWND>);
        if IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != std::process::id() {
            return 1;
        }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
        if n <= 0 {
            return 1;
        }
        let cls_str = String::from_utf16_lossy(&cls[..n as usize]);
        if cls_str == "OxydPromptDialogWindow" {
            out.push(hwnd);
            return 1;
        }
        if cls_str == "#32770" {
            let mut title = [0u16; 256];
            let tn = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32);
            if tn > 0 {
                let t = String::from_utf16_lossy(&title[..tn as usize]);
                let ours = t == "Seite verlassen?"
                    || t == "PDF gespeichert"
                    || t == "PDF-Export fehlgeschlagen"
                    || t.starts_with("Meldung von ")
                    || t.starts_with("Frage von ")
                    || t.starts_with("Eingabe von ")
                    || t.starts_with("Berechtigung für ");
                if ours {
                    out.push(hwnd);
                }
            }
        }
        1
    }
}

fn close_open_dialog_windows() -> usize {
    let mut hwnds: Vec<HWND> = Vec::new();
    unsafe {
        EnumWindows(Some(enum_own_dialog_cb), &mut hwnds as *mut Vec<HWND> as LPARAM);
        for &hwnd in &hwnds {
            // MessageBoxW mit MB_OK oder MB_YESNO ignoriert WM_CLOSE (Schliessen-X ist
            // deaktiviert)! Wirksam ist stattdessen WM_COMMAND an das Dialogfenster:
            // IDOK schliesst MB_OK/MB_OKCANCEL per EndDialog, IDNO schliesst MB_YESNO.
            // Fuer eigene Ergebnis-Entscheidung zaehlt bei Reset ohnehin CLOSE_DUE_TO_RESET
            // bzw. DIALOG_GEN (stale), nicht das Win32-EndDialog-Resultat.
            let mut cls = [0u16; 64];
            let n = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
            let cls_str = if n > 0 {
                String::from_utf16_lossy(&cls[..n as usize])
            } else {
                String::new()
            };
            if cls_str == "OxydPromptDialogWindow" {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            } else {
                let mut title = [0u16; 256];
                let tn = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32);
                let t = if tn > 0 {
                    String::from_utf16_lossy(&title[..tn as usize])
                } else {
                    String::new()
                };
                let cmd: WPARAM = if t.starts_with("Berechtigung für ") {
                    IDNO as WPARAM
                } else {
                    IDOK as WPARAM
                };
                PostMessageW(hwnd, WM_COMMAND, cmd, 0);
            }
        }
    }
    hwnds.len()
}

// Alle sichtbaren Dialoge laufen in einem eigenen UI-Task (nach dem Return des
// CEF-Handlers), damit CEF seinen internen Dialog-/Prompt- und Provider-State
// erst vollstaendig registrieren kann, bevor ein modaler Win32-Dialog den
// UI-Thread beschaeftigt. Das verhindert Reentrance-Probleme und Hänger.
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
        browser: Option<Browser>,
        params: JsDialogParams,
        generation: u64,
        callback: JsdialogCallback,
    }
    impl Task {
        fn execute(&self) {
            let browser_id = self.browser.as_ref().map(|b| b.identifier()).unwrap_or(0);
            let fallback_ok = default_js_success(self.params.is_before_unload, self.params.dialog_type);
            // Nach einem Reset (z. B. Navigation oder CDP handleJavaScriptDialog) ist der
            // Dialog bereits abgebrochen bzw. veraltet: Callback genau einmal explizit
            // mit sicherem Standard beenden (cont ist doppeltaufrufsicher), statt ein
            // veraltetes Fenster anzuzeigen.
            if dialog_gen(browser_id) != self.generation
                || super::headless_active()
                || modal_is_open()
            {
                self.callback.cont(fallback_ok, None);
                return;
            }
            CLOSE_DUE_TO_RESET.with(|c| c.set(false));
            let _modal = ModalGuard::enter();
            let _active = ActiveDialogGuard::enter(browser_id);
            let owner = browser_owner_hwnd(self.browser.as_ref());

            if self.params.is_before_unload {
                let body = if self.params.text.is_empty() {
                    "Möchtest du diese Seite wirklich verlassen?\nNicht gespeicherte Änderungen gehen möglicherweise verloren.".to_owned()
                } else {
                    format!("{}\n\nMöchtest du diese Seite wirklich verlassen?", self.params.text)
                };
                let res = show_messagebox(
                    owner,
                    "Seite verlassen?",
                    &body,
                    MB_OKCANCEL | MB_ICONWARNING | MB_TOPMOST,
                );
                let stale = CLOSE_DUE_TO_RESET.with(|c| c.take())
                    || dialog_gen(browser_id) != self.generation;
                let ok = if stale { fallback_ok } else if res == IDOK { 1 } else { 0 };
                self.callback.cont(ok, None);
                return;
            }

            match self.params.dialog_type {
                JsdialogType::ALERT => {
                    let title = format!("Meldung von {}", self.params.origin);
                    show_messagebox(owner, &title, &self.params.text, MB_OK | MB_ICONINFORMATION | MB_TOPMOST);
                    let _ = CLOSE_DUE_TO_RESET.with(|c| c.take());
                    self.callback.cont(1, None);
                }
                JsdialogType::CONFIRM => {
                    let title = format!("Frage von {}", self.params.origin);
                    let res = show_messagebox(
                        owner,
                        &title,
                        &self.params.text,
                        MB_OKCANCEL | MB_ICONQUESTION | MB_TOPMOST,
                    );
                    let stale = CLOSE_DUE_TO_RESET.with(|c| c.take())
                        || dialog_gen(browser_id) != self.generation;
                    let ok = if stale { fallback_ok } else if res == IDOK { 1 } else { 0 };
                    self.callback.cont(ok, None);
                }
                JsdialogType::PROMPT => {
                    let title = format!("Eingabe von {}", self.params.origin);
                    let value = prompt_input(owner, &title, &self.params.text, &self.params.default_text);
                    let stale = CLOSE_DUE_TO_RESET.with(|c| c.take())
                        || dialog_gen(browser_id) != self.generation;
                    if stale {
                        self.callback.cont(fallback_ok, None);
                    } else {
                        match value {
                            Some(v) => {
                                let v = CefString::from(v.as_str());
                                self.callback.cont(1, Some(&v));
                            }
                            None => self.callback.cont(0, None),
                        }
                    }
                }
                _ => self.callback.cont(fallback_ok, None),
            }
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
            let browser_id = browser.as_ref().map(|b| b.identifier()).unwrap_or(0);
            if !allow_visible_dialog(browser_id) {
                if let Some(s) = suppress_message {
                    *s = 1;
                }
                return 0;
            }
            let browser_id = browser.as_ref().map(|b| b.identifier()).unwrap_or(0);
            let params = JsDialogParams {
                origin: display_origin(origin_url),
                dialog_type,
                text: message_text(msg, ""),
                default_text: default_prompt_text.map(CefString::to_string).unwrap_or_default(),
                is_before_unload: false,
            };
            let mut task = JsDialogRunTask::new(
                browser.cloned(),
                params,
                dialog_gen(browser_id),
                cb.clone(),
            );
            post_task(ThreadId::UI, Some(&mut task));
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
            let browser_id = browser.as_ref().map(|b| b.identifier()).unwrap_or(0);
            let params = JsDialogParams {
                origin: display_origin(None),
                dialog_type: JsdialogType::CONFIRM,
                text: message_text(msg, ""),
                default_text: String::new(),
                is_before_unload: true,
            };
            let mut task = JsDialogRunTask::new(
                browser.cloned(),
                params,
                dialog_gen(browser_id),
                cb.clone(),
            );
            post_task(ThreadId::UI, Some(&mut task));
            1
        }

        fn on_reset_dialog_state(&self, browser: Option<&mut Browser>) {
            // Wird von CEF sowohl bei Navigation als auch bei jedem normalen
            // cont() (DialogClosed -> CancelDialogs) aufgerufen. Daher hier nur
            // die Generation erhoehen (verhindert veraltete wartende Tasks) und
            // tatsaechlich noch sichtbare Dialogfenster schliessen – niemals
            // DIALOG_TIMES loeschen (sonst waere der Spam-Schutz wirkungslos).
            let id = browser.as_ref().map(|b| b.identifier()).unwrap_or(0);
            bump_dialog_gen(id);
            if !super::headless_active() && active_dialog_belongs_to(id) {
                let closed = close_open_dialog_windows();
                if closed > 0 {
                    CLOSE_DUE_TO_RESET.with(|c| c.set(true));
                }
            }
        }
    }
}

// Bitwerte aus cef_permission_request_types_t (include/internal/cef_types.h).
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
    if mask & PERM_CAMERA_STREAM != 0 {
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

fn permission_prompt_result(message_box_result: i32, closed_by_reset: bool) -> PermissionRequestResult {
    if closed_by_reset {
        // Keine Nutzerentscheidung: nichts im Profil persistieren.
        PermissionRequestResult::IGNORE
    } else {
        match message_box_result {
            IDYES => PermissionRequestResult::ACCEPT,
            IDNO => PermissionRequestResult::DENY,
            // Esc/Abbruch ist Dismiss, nicht dauerhaftes Nein.
            _ => PermissionRequestResult::DISMISS,
        }
    }
}

wrap_task! {
    struct PromptRunTask {
        browser: Option<Browser>,
        origin: String,
        what: String,
        callback: PermissionPromptCallback,
    }
    impl Task {
        fn execute(&self) {
            if super::headless_active() {
                self.callback.cont(PermissionRequestResult::DENY);
                return;
            }
            if modal_is_open() {
                // Dialog eines anderen Tabs: weder zeigen noch persistiertes DENY.
                self.callback.cont(PermissionRequestResult::IGNORE);
                return;
            }
            CLOSE_DUE_TO_RESET.with(|c| c.set(false));
            let _modal = ModalGuard::enter();
            let browser_id = self.browser.as_ref().map(|b| b.identifier()).unwrap_or(0);
            let _active = ActiveDialogGuard::enter(browser_id);
            let text = format!("„{}“ möchte:\n{}.\n\nZulassen?", self.origin, self.what);
            let owner = browser_owner_hwnd(self.browser.as_ref());
            let res = show_messagebox(
                owner,
                &format!("Berechtigung für {}", self.origin),
                &text,
                MB_YESNO | MB_ICONQUESTION | MB_TOPMOST,
            );
            let reset = CLOSE_DUE_TO_RESET.with(|c| c.take());
            self.callback.cont(permission_prompt_result(res, reset));
        }
    }
}

wrap_task! {
    struct MediaAccessRunTask {
        browser: Option<Browser>,
        origin: String,
        what: String,
        requested: u32,
        callback: MediaAccessCallback,
    }
    impl Task {
        fn execute(&self) {
            if super::headless_active() || super::session::tor() || modal_is_open() {
                self.callback.cancel();
                return;
            }
            CLOSE_DUE_TO_RESET.with(|c| c.set(false));
            let _modal = ModalGuard::enter();
            let browser_id = self.browser.as_ref().map(|b| b.identifier()).unwrap_or(0);
            let _active = ActiveDialogGuard::enter(browser_id);
            let text = format!("„{}“ möchte Folgendes verwenden:\n{}\n\nZulassen?", self.origin, self.what);
            let owner = browser_owner_hwnd(self.browser.as_ref());
            let res = show_messagebox(
                owner,
                &format!("Berechtigung für {}", self.origin),
                &text,
                MB_YESNO | MB_ICONQUESTION | MB_TOPMOST,
            );
            let _ = CLOSE_DUE_TO_RESET.with(|c| c.take());
            if res == IDYES {
                self.callback.cont(self.requested);
            } else {
                self.callback.cancel();
            }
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
            let mut task = MediaAccessRunTask::new(
                browser.cloned(),
                display_origin(requesting_origin),
                describe_media_permissions(requested_permissions),
                requested_permissions,
                cb.clone(),
            );
            post_task(ThreadId::UI, Some(&mut task));
            1
        }

        fn on_show_permission_prompt(
            &self,
            browser: Option<&mut Browser>,
            _prompt_id: u64,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(cb) = callback else { return 0; };
            if super::headless_active() {
                cb.cont(PermissionRequestResult::DENY);
                return 1;
            }
            let mut task = PromptRunTask::new(
                browser.cloned(),
                display_origin(requesting_origin),
                describe_request_permissions(requested_permissions),
                cb.clone(),
            );
            post_task(ThreadId::UI, Some(&mut task));
            1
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
    let owner = browser_owner_hwnd(Some(browser)) as usize;
    let mut cb = PdfDoneNotice::new(
        !super::headless_active() && user_initiated,
        owner,
        browser.identifier(),
    );
    let path_cef = CefString::from(path_str.as_str());
    host.print_to_pdf(Some(&path_cef), Some(&settings), Some(&mut cb));
}

wrap_pdf_print_callback! {
    pub struct PdfDoneNotice {
        show_dialog: bool,
        owner: usize,
        browser_id: i32,
    }
    impl PdfPrintCallback {
        fn on_pdf_print_finished(&self, path: Option<&CefString>, ok: ::std::os::raw::c_int) {
            if !self.show_dialog || modal_is_open() {
                return;
            }
            let owner = self.owner as HWND;
            if !owner.is_null() && unsafe { IsWindow(owner) } == 0 {
                // Browserfenster wurde zwischen Export und Rueckmeldung geschlossen.
                return;
            }
            let _modal = ModalGuard::enter();
            let _active = ActiveDialogGuard::enter(self.browser_id);
            let p = path.map(CefString::to_string).unwrap_or_default();
            if ok != 0 {
                show_messagebox(
                    owner,
                    "PDF gespeichert",
                    &format!("Die Seite wurde als PDF gespeichert:\n{p}\n\nSie kann jetzt geöffnet oder ausgedruckt werden."),
                    MB_OK | MB_ICONINFORMATION | MB_TOPMOST,
                );
            } else {
                show_messagebox(
                    owner,
                    "PDF-Export fehlgeschlagen",
                    &format!("Die Seite konnte nicht als PDF gespeichert werden:\n{p}"),
                    MB_OK | MB_ICONWARNING | MB_TOPMOST,
                );
            }
        }
    }
}

// ---------------- Eigener Win32-Eingabedialog für prompt() ----------------

struct PromptState {
    accepted: bool,
    done: bool,
    label_text: String,
    default_value: String,
    edit_hwnd: HWND,
}

static CLASS_REGISTERED: Once = Once::new();

fn register_prompt_class() {
    CLASS_REGISTERED.call_once(|| unsafe {
        let hinstance = GetModuleHandleW(std::ptr::null_mut());
        let class_name = wide("OxydPromptDialogWindow");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(prompt_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: GetStockObject(LTGRAY_BRUSH),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        let _ = RegisterClassW(&wc);
    });
}

unsafe fn state_from(hwnd: HWND) -> Option<&'static mut PromptState> {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut PromptState;
    unsafe { ptr.as_mut() }
}

fn make_child(
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    rect: [i32; 4],
    id: i32,
) -> HWND {
    let cls_w = wide(class);
    let txt_w = wide(text);
    let hinst = unsafe { GetModuleHandleW(std::ptr::null_mut()) };
    unsafe {
        CreateWindowExW(
            0,
            cls_w.as_ptr(),
            txt_w.as_ptr(),
            style,
            rect[0],
            rect[1],
            rect[2],
            rect[3],
            parent,
            id as *mut c_void,
            hinst,
            std::ptr::null(),
        )
    }
}

unsafe extern "system" fn prompt_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCREATE => {
                let cs = lparam as *const CREATESTRUCTW;
                if !cs.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
                }
                // DefWindowProcW initialisiert Fenstertitel und ruft danach WM_CREATE.
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            WM_CREATE => {
                let Some(state) = state_from(hwnd) else { return -1; };
                let label = make_child(
                    hwnd,
                    "STATIC",
                    &state.label_text,
                    WS_CHILD | WS_VISIBLE, // SS_LEFT (0) ist Default
                    [14, 14, 452, 50],
                    1000,
                );
                let edit = make_child(
                    hwnd,
                    "EDIT",
                    &state.default_value,
                    WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | (ES_AUTOHSCROLL as u32),
                    [14, 70, 452, 26],
                    PROMPT_EDIT_ID,
                );
                let ok_btn = make_child(
                    hwnd,
                    "BUTTON",
                    "OK",
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
                    [274, 114, 92, 30],
                    IDOK,
                );
                let cancel_btn = make_child(
                    hwnd,
                    "BUTTON",
                    "Abbrechen",
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
                    [374, 114, 92, 30],
                    IDCANCEL,
                );
                let font = GetStockObject(DEFAULT_GUI_FONT);
                for ctrl in [label, edit, ok_btn, cancel_btn] {
                    if !ctrl.is_null() && !font.is_null() {
                        SendMessageW(ctrl, WM_SETFONT, font as WPARAM, 1);
                    }
                }
                if !edit.is_null() {
                    if let Some(state) = state_from(hwnd) {
                        state.edit_hwnd = edit;
                    }
                    SetFocus(edit);
                    SendMessageW(edit, 0x00B1, 0, -1_isize); // EM_SETSEL: alles markieren
                }
                return 0;
            }
            WM_COMMAND => {
                let id = (wparam & 0xFFFF) as i32;
                if id == IDOK {
                    if let Some(state) = state_from(hwnd) {
                        let edit_hwnd = state.edit_hwnd;
                        let mut buf = vec![0u16; 4096];
                        let n = if edit_hwnd.is_null() {
                            0
                        } else {
                            GetWindowTextW(edit_hwnd, buf.as_mut_ptr(), buf.len() as i32)
                        };
                        state.default_value = String::from_utf16_lossy(&buf[..n as usize]);
                        state.accepted = true;
                    }
                    DestroyWindow(hwnd);
                    return 0;
                }
                if id == IDCANCEL {
                    if let Some(state) = state_from(hwnd) {
                        state.accepted = false;
                    }
                    DestroyWindow(hwnd);
                    return 0;
                }
            }
            WM_CLOSE => {
                if let Some(state) = state_from(hwnd) {
                    state.accepted = false;
                }
                DestroyWindow(hwnd);
                return 0;
            }
            WM_DESTROY => {
                if let Some(state) = state_from(hwnd) {
                    state.done = true;
                }
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

fn prompt_input(owner: HWND, title: &str, message: &str, default_text: &str) -> Option<String> {
    register_prompt_class();
    let mut state = PromptState {
        accepted: false,
        done: false,
        label_text: message.to_owned(),
        default_value: default_text.chars().take(2048).collect(),
        edit_hwnd: std::ptr::null_mut(),
    };
    let title_w = wide(title);
    let cls_w = wide("OxydPromptDialogWindow");
    let hinst = unsafe { GetModuleHandleW(std::ptr::null_mut()) };

    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME | WS_EX_TOPMOST,
            cls_w.as_ptr(),
            title_w.as_ptr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            100,
            100,
            496,
            194,
            owner,
            std::ptr::null_mut(),
            hinst,
            (&raw mut state) as *const c_void,
        );
        if hwnd.is_null() {
            return None;
        }

        // Zentrieren zum Owner-Fenster, falls vorhanden.
        if !owner.is_null() {
            let mut r = RECT::default();
            if GetWindowRect(owner, &mut r) != 0 {
                let w = 496;
                let h = 194;
                let x = r.left + ((r.right - r.left - w) / 2).max(0);
                let y = r.top + ((r.bottom - r.top - h) / 2).max(0);
                SetWindowPos(hwnd, HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE | SWP_SHOWWINDOW);
            }
        }
        // Owner fuer die Dauer des modalen Dialogs deaktivieren, damit nicht
        // parallel im Browserfenster geklickt werden kann.
        let owner_was_enabled = !owner.is_null() && IsWindowEnabled(owner) != 0;
        if owner_was_enabled {
            EnableWindow(owner, 0);
        }
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);

        let mut m: MSG = std::mem::zeroed();
        loop {
            if state.done {
                break;
            }
            let r = GetMessageW(&mut m, std::ptr::null_mut(), 0, 0);
            if r <= 0 {
                if !state.done {
                    DestroyWindow(hwnd);
                }
                // Ein per GetMessageW konsumiertes WM_QUIT (0) gehoert zurueck in die
                // Warteschlange, sonst beendet sich CEFs UI-Loop beim Schliessen nicht.
                if r == 0 {
                    PostQuitMessage(m.wParam as i32);
                }
                break;
            }
            let belongs_to_dialog =
                !m.hwnd.is_null() && (m.hwnd == hwnd || IsChild(hwnd, m.hwnd) != 0);
            if !belongs_to_dialog || IsDialogMessageW(hwnd, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        if owner_was_enabled && IsWindow(owner) != 0 {
            EnableWindow(owner, 1);
        }
    }

    if state.accepted { Some(state.default_value) } else { None }
}

#[cfg(test)]
mod tests {
    use super::{download_target_in, permission_prompt_result, safe_pdf_stem, unique_pdf_path, PermissionRequestResult};
    use std::fs;
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDNO, IDYES};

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
    fn active_dialog_guard_isolates_browser_ids() {
        super::ACTIVE_DIALOG_BROWSER.with(|a| a.set(0));
        {
            let _guard = super::ActiveDialogGuard::enter(41);
            assert!(super::active_dialog_belongs_to(41));
            assert!(!super::active_dialog_belongs_to(42));
        }
        assert!(!super::active_dialog_belongs_to(41));
    }

    #[test]
    fn permission_results_distinguish_user_actions_from_reset() {
        assert_eq!(
            permission_prompt_result(IDYES, false),
            PermissionRequestResult::ACCEPT
        );
        assert_eq!(
            permission_prompt_result(IDNO, false),
            PermissionRequestResult::DENY
        );
        assert_eq!(
            permission_prompt_result(IDCANCEL, false),
            PermissionRequestResult::DISMISS
        );
        // Reset ist keine Nutzerentscheidung: keine persistente Sperre im Profil.
        assert_eq!(
            permission_prompt_result(IDNO, true),
            PermissionRequestResult::IGNORE
        );
    }

    #[test]
    fn atomic_slot_coalesces_rapid_requests() {
        let slot = std::sync::atomic::AtomicU64::new(0);
        assert!(super::claim_atomic_slot(&slot, 60_000));
        assert!(!super::claim_atomic_slot(&slot, 60_000));
        assert!(!super::claim_atomic_slot(&slot, 60_000));
    }
}
