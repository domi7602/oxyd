//! „Von anderem Browser importieren" (`oxyd://import`) – der Edge-artige
//! Import-Dialog.
//!
//! Lesen und Entschlüsseln des Quellprofils (Lesezeichen, Verlauf, Cookies
//! inklusive App-Bound über den Elevation-Service des Quell-Browsers) läuft
//! in einem Hintergrundthread; das Mischen in Oxyds Speicher und das Setzen
//! der Cookies über CEFs CookieManager (der mit Oxyds eigenem
//! Profilschlüssel verschlüsselt) laufen auf dem UI-Thread. Chromiums eigene
//! History-DB für `chrome://history` wird hier bewusst nicht angerührt – der
//! laufende Browserprozess hält sie offen; sie mischt `oxyd-cli import brave`
//! bei geschlossenem Oxyd.
// wrap_task! generiert new() mit einem Parameter pro Feld; der Import sammelt
// Daten und Fehlergrund je Art bewusst einzeln, was die 8-Argumente-Grenze
// von clippy::too_many_arguments an dieser einen Stelle rechtfertigt.
#![allow(clippy::too_many_arguments)]
use super::{bookmarks, omnibox, pages, UI};
use crate::shared::import::{self, CookieKey, ImportedCookie};
use cef::*;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Laufender Import (Quell-Browser-Id) und letztes Ergebnis für die Seite.
static RUNNING: Mutex<Option<String>> = Mutex::new(None);
static LAST: Mutex<Option<Value>> = Mutex::new(None);
/// Cookie-Fortschritt: gesetzte und noch ausstehende set_cookie-Aufrufe.
static COOKIE_SET: AtomicUsize = AtomicUsize::new(0);
static COOKIE_PENDING: AtomicUsize = AtomicUsize::new(0);

/// Zustand für die Seite: erkannte Browser, laufender Import, Ergebnis.
pub(super) fn ui_state() -> Value {
    let browsers: Vec<Value> = import::detect()
        .iter()
        .map(|source| {
            let available = import::importables(source);
            json!({
                "id": source.id,
                "label": source.label,
                "bookmarks": available.bookmarks,
                "history": available.history,
                "cookies": available.cookies,
                "cookies_note": available.cookies_note,
                "extensions": available.extensions,
            })
        })
        .collect();
    json!({
        "browsers": browsers,
        "running": RUNNING.lock().ok().and_then(|guard| guard.clone()),
        "result": LAST.lock().ok().and_then(|guard| guard.clone()),
    })
}

/// Startet den Import aus dem Dialog. Läuft bereits einer, wird abgelehnt.
pub(super) fn start(
    browser: &str,
    wants_bookmarks: bool,
    wants_history: bool,
    wants_cookies: bool,
    wants_extensions: bool,
) -> Result<(), String> {
    if let Some(current) = RUNNING.lock().ok().and_then(|guard| guard.clone()) {
        return Err(format!("Es läuft bereits ein Import aus '{current}'."));
    }
    if !wants_bookmarks && !wants_history && !wants_cookies && !wants_extensions {
        return Err("Keine Datenart ausgewählt.".into());
    }
    let Some(source) = import::find(browser) else {
        return Err(format!("Browser '{browser}' nicht gefunden."));
    };
    let profile = super::pages::persistent()
        .then(|| {
            crate::shared::session::profile()
                .map(str::to_owned)
                .unwrap_or_else(|| "default".into())
        })
        .ok_or_else(|| "Kein dauerhaftes Profil".to_string())?;
    *RUNNING.lock().map_err(|e| e.to_string())? = Some(source.id.to_owned());
    std::thread::Builder::new()
        .name("oxyd-import".into())
        .spawn(move || {
            read(source, profile, wants_bookmarks, wants_history, wants_cookies, wants_extensions)
        })
        .map_err(|e| {
            if let Ok(mut guard) = RUNNING.lock() {
                *guard = None;
            }
            format!("Import-Thread: {e}")
        })?;
    Ok(())
}

/// Hintergrundthread: alles Langsame (Dateien, SQLite, DPAPI/COM) lesen.
fn read(
    source: import::Source,
    profile: String,
    wants_bookmarks: bool,
    wants_history: bool,
    wants_cookies: bool,
    wants_extensions: bool,
) {
    let source_id = source.id;
    let mut bookmarks_items: Option<Vec<(String, String, String)>> = None;
    let mut bookmark_error: Option<String> = None;
    let mut history_visits: Option<Vec<import::ImportedVisit>> = None;
    let mut history_error: Option<String> = None;
    let mut cookies: Option<Vec<ImportedCookie>> = None;
    let mut cookie_error: Option<String> = None;
    let mut extensions_adopted: Option<usize> = None;
    let mut extension_error: Option<String> = None;
    if wants_bookmarks {
        match std::fs::read(source.bookmarks_path()) {
            Ok(bytes) => bookmarks_items = Some(import::parse_chromium_bookmarks(&bytes)),
            Err(error) => bookmark_error = Some(format!("Lesen fehlgeschlagen: {error}")),
        }
    }
    if wants_history {
        match import::read_chromium_history(&source.history_path()) {
            Ok(visits) => history_visits = Some(visits),
            Err(error) => history_error = Some(error),
        }
    }
    if wants_extensions {
        // Kopieren ist Datei-IO: hier im Hintergrundthread, nicht auf dem UI-Thread.
        let available = import::read_chromium_extensions(&source);
        let mut adopted = 0;
        let mut failure: Option<String> = None;
        for extension in &available {
            match import::adopt_extension(&profile, extension) {
                Ok(()) => adopted += 1,
                Err(error) => {
                    failure = Some(format!("{error} ({})", extension.name));
                    break;
                }
            }
        }
        if let Some(error) = failure {
            extension_error = Some(error);
        } else {
            extensions_adopted = Some(adopted);
        }
    }
    if wants_cookies {
        match CookieKey::from_local_state(&source) {
            Ok(key) => match import::read_chromium_cookies(&source, &key) {
                Ok(list) => cookies = Some(list),
                Err(error) => cookie_error = Some(error),
            },
            Err(error) => cookie_error = Some(error),
        }
    }
    // App-Bound-Verschluesselung bindet den Schluessel an den Installations-
    // pfad des Quell-Browsers (Chromium caller_validation.cc): kein fremder
    // Prozess kann ihn autonom entschluesseln. Der Export-Datei-Import im
    // Dialog ist der legitimate Weg dafuer.
    if let Some(error) = &mut cookie_error
        && (error.contains("abgelehnt") || error.contains("App-Bound"))
    {
        error.push_str(
            " Cookies deshalb bitte im Quell-Browser exportieren \
             (z. B. Extension „Get cookies.txt LOCALLY“) und unten \
             als Datei importieren.",
        );
    }
    // wrap_task liefert die fertige, lauffaehige Task: alle Werte in new().
    let mut task = ImportApply::new(
        source_id,
        bookmarks_items,
        history_visits,
        cookies,
        bookmark_error,
        history_error,
        cookie_error,
        extensions_adopted,
        extension_error,
    );
    if post_task(ThreadId::UI, Some(&mut task)) == 0 {
        eprintln!("Oxyd: Import konnte nicht auf den UI-Thread gelangen.");
        if let Ok(mut guard) = RUNNING.lock() {
            *guard = None;
        }
    }
}

/// Cookie-Exportdatei (Netscape-`cookies.txt` oder Cookie-Editor-JSON)
/// auswaehlen und importieren – der Weg fuer app-bound-verschluesselte
/// Browser (Brave, Chrome, Edge), deren Schluessel an den Installationspfad
/// gebunden ist.
pub(super) fn prompt_cookie_file() {
    super::dialogs::open_file(
        "Cookie-Export importieren",
        "",
        &[".txt", ".json"],
        move |picked| {
            let Some(file) = picked else {
                return;
            };
            std::thread::spawn(move || {
                let Some(bytes) = crate::shared::read_bounded(&file, 16 * 1024 * 1024)
                else {
                    eprintln!("Oxyd: Cookie-Datei nicht lesbar: {}", file.display());
                    return;
                };
                let cookies = import::parse_cookie_export(&bytes);
                if cookies.is_empty() {
                    eprintln!("Oxyd: keine Cookies in {}", file.display());
                    return;
                }
                let name = file
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Cookie-Export".into());
                let mut task = ImportCookieFileTask::new(name, cookies);
                if post_task(ThreadId::UI, Some(&mut task)) == 0 {
                    eprintln!("Oxyd: Cookie-Import konnte nicht zum UI-Thread gelangen.");
                }
            });
        },
    );
}

wrap_task! {
    struct ImportCookieFileTask {
        name: String,
        cookies: Vec<ImportedCookie>,
    }
    impl Task {
        fn execute(&self) {
            let count = self.cookies.len();
            *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(json!({
                "source": self.name,
                "file": true,
                "cookies": { "set": 0, "of": count },
            }));
            set_cookies(&self.cookies);
            pages::refresh_all();
        }
    }
}

// Die generierte new() nimmt einen Wert pro Feld; die Import-Arten sind
// bewusst einzeln (Daten + Fehlergrund je Art), deshalb der targeted Allow.
wrap_task! {
    struct ImportApply {
        source: &'static str,
        bookmarks: Option<Vec<(String, String, String)>>,
        history: Option<Vec<import::ImportedVisit>>,
        cookies: Option<Vec<ImportedCookie>>,
        bookmark_error: Option<String>,
        history_error: Option<String>,
        cookie_error: Option<String>,
        extensions_adopted: Option<usize>,
        extension_error: Option<String>,
    }
    impl Task {
        fn execute(&self) {
            apply(self);
        }
    }
}

/// UI-Thread: mischt Lesezeichen und Verlauf, setzt die Cookies und
/// schließt den Import ab (bzw. nach dem letzten Cookie-Callback).
fn apply(task: &ImportApply) {
    let mut result = json!({ "source": task.source });
    if let Some(items) = &task.bookmarks {
        let (added, skipped) = bookmarks::merge_imported(items.clone());
        result["bookmarks"] = json!({ "added": added, "skipped": skipped });
        if let Some(bar) = UI.with_borrow(|ui| Some(ui?.bookmarks.clone())) {
            bar.rebuild();
        }
    } else if let Some(error) = &task.bookmark_error {
        result["bookmarks"] = json!({ "error": error });
    }
    if let Some(visits) = &task.history {
        let (added, skipped) = omnibox::merge_imported(visits.clone());
        result["history"] = json!({ "added": added, "skipped": skipped });
    } else if let Some(error) = &task.history_error {
        result["history"] = json!({ "error": error });
    }
    if let Some(adopted) = task.extensions_adopted {
        result["extensions"] = json!({
            "adopted": adopted,
            // Best effort: CEF laedt entpackte Erweiterungen ohne Store,
            // ohne Toolbar-Buttons und ohne Auto-Update.
            "note": "best effort – nach Neustart aktiv, Verwaltung über die Erweiterungen-Seite",
        });
    } else if let Some(error) = &task.extension_error {
        result["extensions"] = json!({ "error": error });
    }
    match (&task.cookies, &task.cookie_error) {
        (Some(cookies), _) => {
            let count = cookies.len();
            result["cookies"] = json!({ "set": 0, "of": count });
            *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
            set_cookies(cookies);
        }
        (None, Some(error)) => {
            result["cookies"] = json!({ "error": error });
            finish(result);
        }
        (None, None) => {
            result["cookies"] = Value::Null;
            finish(result);
        }
    }
}

/// Setzt alle Cookies über CEFs CookieManager (asynchron, verschlüsselt
/// Chromium sie mit Oxyds Profilschlüssel). Der letzte Callback schließt
/// den Import ab.
fn set_cookies(cookies: &[ImportedCookie]) {
    if cookies.is_empty() {
        merge_last(json!({ "cookies": { "set": 0 } }));
        return;
    }
    let Some(manager) = cookie_manager_get_global_manager(None) else {
        let error = json!({ "cookies": { "error": "CookieManager nicht verfügbar" } });
        merge_last(error);
        return;
    };
    COOKIE_SET.store(0, Ordering::SeqCst);
    COOKIE_PENDING.store(cookies.len(), Ordering::SeqCst);
    for cookie in cookies {
        let (url, cookie) = cef_cookie(cookie);
        let mut callback = ImportCookieDone::new();
        manager.set_cookie(
            Some(&CefString::from(url.as_str())),
            Some(&cookie),
            Some(&mut callback),
        );
    }
}

wrap_set_cookie_callback! {
    struct ImportCookieDone;
    impl SetCookieCallback {
        fn on_complete(&self, success: ::std::os::raw::c_int) {
            if success != 0 {
                COOKIE_SET.fetch_add(1, Ordering::SeqCst);
            }
            // fetch_sub liefert den vorherigen Stand: 1 war der letzte Aufruf.
            if COOKIE_PENDING.fetch_sub(1, Ordering::SeqCst) == 1 {
                let cookies = json!({ "cookies": { "set": COOKIE_SET.load(Ordering::SeqCst) } });
                merge_last(cookies);
                pages::refresh_all();
            }
        }
    }
}

/// Aktualisiert Felder im gespeicherten (Teil-)Ergebnis und schließt den
/// Import ab, wenn keiner mehr läuft.
fn merge_last(patch: Value) {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(result) = last.as_mut() {
        for (key, value) in patch.as_object().into_iter().flatten() {
            result[key] = value.clone();
        }
    }
    drop(last);
    finish_running();
}

fn finish(result: Value) {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
    finish_running();
}

fn finish_running() {
    if let Ok(mut guard) = RUNNING.lock() {
        *guard = None;
    }
    pages::refresh_all();
}

/// Baut das CEF-Cookie samt passender URL (Host-Cookie ohne Punkt,
/// Domain-Cookie mit fuehrendem Punkt wie in der Quelldatei). Basetime ist
/// Chromium-Zeit (Mikrosekunden seit 1601) wie expires_utc in der DB.
fn cef_cookie(cookie: &ImportedCookie) -> (String, Cookie) {
    let same_site = match cookie.same_site {
        0 => sys::cef_cookie_same_site_t::CEF_COOKIE_SAME_SITE_NO_RESTRICTION,
        1 => sys::cef_cookie_same_site_t::CEF_COOKIE_SAME_SITE_LAX_MODE,
        2 => sys::cef_cookie_same_site_t::CEF_COOKIE_SAME_SITE_STRICT_MODE,
        _ => sys::cef_cookie_same_site_t::CEF_COOKIE_SAME_SITE_UNSPECIFIED,
    };
    // SameSite=None ist ohne Secure ungueltig; Secure mitschreiben.
    let secure = cookie.same_site == 0 || cookie.secure;
    let host = cookie.domain.trim_start_matches('.');
    let scheme = if secure { "https" } else { "http" };
    let url = format!("{scheme}://{host}{}", cookie.path);
    (
        url,
        Cookie {
            size: std::mem::size_of::<Cookie>(),
            name: CefString::from(cookie.name.as_str()),
            value: CefString::from(cookie.value.as_str()),
            domain: CefString::from(cookie.domain.as_str()),
            path: CefString::from(cookie.path.as_str()),
            secure: secure as ::std::os::raw::c_int,
            httponly: cookie.httponly as ::std::os::raw::c_int,
            creation: Basetime { val: 0 },
            last_access: Basetime { val: 0 },
            has_expires: (cookie.expires_utc != 0) as ::std::os::raw::c_int,
            expires: Basetime {
                val: cookie.expires_utc,
            },
            same_site: CookieSameSite::from(same_site),
            priority: CookiePriority::from(
                sys::cef_cookie_priority_t::CEF_COOKIE_PRIORITY_MEDIUM,
            ),
        },
    )
}
