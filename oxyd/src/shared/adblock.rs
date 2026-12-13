//! Native ad and tracker blocker built on Brave's `adblock-rust` engine.
//!
//! The browser filters requests itself, before they reach the network. That
//! replaces the uBlock Origin Lite extension: no Manifest V3 rule limits, no
//! extension process, and the same filter lists the big uBlock Origin uses.
//!
//! Fail-open: until the engine is built (first start, list download) requests
//! pass through unchanged. Private and Tor sessions never filter.
use cef::*;
use ::adblock::Engine;
use ::adblock::lists::{FilterSet, ParseOptions};
use ::adblock::request::Request;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const SOURCES: [(&str, &str); 4] = [
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    ("easyprivacy.txt", "https://easylist.to/easylist/easyprivacy.txt"),
    (
        "badware.txt",
        "https://ublockorigin.github.io/uAssets/filters/badware.txt",
    ),
    (
        "pgl.txt",
        "https://pgl.yoyo.org/adservers/serverlist.php?hostformat=adblockplus&showintro=0&mimetype=plaintext",
    ),
];

// Keeps the first minutes safe before the full lists have been fetched once.
const BOOTSTRAP: &str = include_str!("../../resources/bootstrap-filters.txt");

struct State {
    engine: Option<Engine>,
    allowed: Vec<String>,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();
static BLOCKED: AtomicU64 = AtomicU64::new(0);
static READY: AtomicBool = AtomicBool::new(false);

fn state() -> &'static Mutex<State> {
    STATE.get_or_init(|| {
        Mutex::new(State {
            engine: None,
            allowed: read_allowlist(),
        })
    })
}

/// Tor stays unfiltered: blocking patterns would only add fingerprint surface.
/// Private windows filter like normal ones, Brave does the same.
pub fn enabled() -> bool {
    !super::session::tor() && std::env::var_os("OXYD_NO_ADBLOCK").is_none()
}

pub fn data_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share/oxyd/filters"))
}

fn read_allowlist() -> Vec<String> {
    data_dir()
        .map(|dir| dir.join("allow.txt"))
        .and_then(|file| std::fs::read_to_string(file).ok())
        .map(|text| {
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .map(|line| line.trim_start_matches('.').to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default()
}

fn write_allowlist(hosts: &[String]) {
    let Some(dir) = data_dir() else { return };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let mut text = String::from("# Seiten ohne Werbeblocker\n");
    for host in hosts {
        text.push_str(host);
        text.push('\n');
    }
    let tmp = dir.join("allow.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(tmp, dir.join("allow.txt"));
    }
}

pub fn host_of(url: &str) -> Option<String> {
    url::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(|host| host.to_ascii_lowercase()))
}

/// True while the site was switched off in the menu.
pub fn site_allowed(host: &str) -> bool {
    let host = host.trim_start_matches("www.");
    let state = state().lock().expect("adblock state");
    state
        .allowed
        .iter()
        .any(|entry| host == entry || host.ends_with(&format!(".{entry}")))
}

/// Toggle the current site. Returns the new state: true = allowed (off).
pub fn toggle_site(host: &str) -> bool {
    let host = host.trim_start_matches("www.").to_owned();
    let mut state = state().lock().expect("adblock state");
    if site_allowed(&host) {
        state.allowed.retain(|entry| entry != &host);
        write_allowlist(&state.allowed);
        false
    } else {
        state.allowed.push(host);
        write_allowlist(&state.allowed);
        true
    }
}

pub fn blocked_count() -> u64 {
    BLOCKED.load(Ordering::Relaxed)
}

pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}

/// Build the engine from cached lists, fetch missing ones first.
pub fn start() {
    if !enabled() {
        return;
    }
    std::thread::spawn(|| {
        let Some(dir) = data_dir() else { return };
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        fetch_missing(&dir);
        match build(&dir) {
            Ok(engine) => {
                let mut state = state().lock().expect("adblock state");
                state.engine = Some(engine);
                READY.store(true, Ordering::Relaxed);
                let lists = SOURCES
                    .iter()
                    .filter(|(name, _)| dir.join(name).metadata().is_ok_and(|m| m.len() > 1024))
                    .count();
                let _ = std::fs::write(dir.join("status"), format!("ready lists={lists}\n"));
            }
            Err(error) => eprintln!("Oxyd: Werbeblocker nicht geladen: {error}"),
        }
    });
}

fn fetch_missing(dir: &Path) {
    for (name, url) in SOURCES {
        let file = dir.join(name);
        if file.metadata().is_ok_and(|meta| meta.len() > 1024) {
            continue;
        }
        if let Err(error) = download(url, &file) {
            eprintln!("Oxyd: Filterliste {name}: {error}");
        }
    }
}

fn download(url: &str, file: &Path) -> std::io::Result<()> {
    let temp = file.with_extension("download");
    let status = std::process::Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--max-time",
            "90",
            "--output",
        ])
        .arg(&temp)
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    if status.success() && temp.metadata().is_ok_and(|meta| meta.len() > 1024) {
        std::fs::rename(&temp, file)
    } else {
        let _ = std::fs::remove_file(&temp);
        Err(std::io::Error::other(format!("Download fehlgeschlagen ({status})")))
    }
}

fn build(dir: &Path) -> Result<Engine, String> {
    let mut set = FilterSet::new(false);
    set.add_filter_list(BOOTSTRAP.to_owned(), ParseOptions::default());
    // Every list in the directory: the four sources plus user rules.
    let mut files = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "txt"))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    files.sort();
    for file in files {
        if let Ok(text) = std::fs::read_to_string(&file) {
            set.add_filter_list(text, ParseOptions::default());
        }
    }
    Ok(Engine::new_with_filter_set(set))
}

/// CEF resource type as the string the filter lists expect.
pub fn resource_type(kind: cef::ResourceType) -> &'static str {
    use cef::ResourceType;
    match kind {
        ResourceType::MAIN_FRAME => "main_frame",
        ResourceType::SUB_FRAME => "sub_frame",
        ResourceType::STYLESHEET => "stylesheet",
        ResourceType::SCRIPT => "script",
        ResourceType::IMAGE => "image",
        ResourceType::FONT_RESOURCE => "font",
        ResourceType::OBJECT => "object",
        ResourceType::MEDIA => "media",
        ResourceType::XHR => "xmlhttprequest",
        ResourceType::PING => "ping",
        ResourceType::CSP_REPORT => "csp_report",
        _ => "other",
    }
}

/// Should this subresource be blocked? Navigations are never blocked here.
pub fn should_block(url: &str, source: &str, kind: &str) -> bool {
    if !enabled() || kind == "main_frame" || !url.starts_with("http") {
        return false;
    }
    let Some(source_host) = host_of(source) else {
        return false;
    };
    if site_allowed(&source_host) {
        return false;
    }
    let guard = state().lock().expect("adblock state");
    let Some(engine) = guard.engine.as_ref() else {
        return false;
    };
    let Ok(request) = Request::new(url, source, kind, "get") else {
        return false;
    };
    let blocked = engine.check_network_request(&request).should_block();
    if blocked {
        BLOCKED.fetch_add(1, Ordering::Relaxed);
    }
    blocked
}

/// CSS that hides leftover ad slots. Generic rules need the page's class and id
/// names, which the caller collects in the renderer.
pub fn cosmetic_css(url: &str, classes: &[String], ids: &[String]) -> String {
    if !enabled() {
        return String::new();
    }
    let Some(host) = host_of(url) else {
        return String::new();
    };
    if site_allowed(&host) {
        return String::new();
    }
    let guard = state().lock().expect("adblock state");
    let Some(engine) = guard.engine.as_ref() else {
        return String::new();
    };
    let resources = engine.url_cosmetic_resources(url);
    let mut selectors = resources.hide_selectors;
    if !resources.generichide {
        selectors.extend(engine.hidden_class_id_selectors(classes, ids, &resources.exceptions));
    }
    if selectors.is_empty() {
        return String::new();
    }
    let joined = selectors.into_iter().collect::<Vec<_>>().join(",");
    format!("{joined}{{display:none!important}}")
}

// ---------------------------------------------------------------------------
// CEF integration
// ---------------------------------------------------------------------------

const COLLECT_JS: &str = r#"(()=>{const c=new Set(),i=new Set();
for(const e of document.querySelectorAll('[class],[id]')){
 if(e.id) i.add(e.id);
 for(const n of e.classList) c.add(n);
 if(c.size>4000&&i.size>4000) break;
}
return JSON.stringify([[...c],[...i]]);})()"#;

thread_local! {
    // The Registration must stay alive or CEF drops the observer.
    static OBSERVERS: std::cell::RefCell<std::collections::BTreeMap<i32, cef::Registration>> =
        const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}

// DevTools results may arrive on a different thread than the request.
static PENDING: Mutex<Option<std::collections::BTreeMap<i32, String>>> = Mutex::new(None);

fn pending(id: i32, page: String) {
    let mut guard = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(Default::default);
    if map.len() > 64 {
        map.clear();
    }
    map.insert(id, page);
}

fn take_pending(id: i32) -> Option<String> {
    let mut guard = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_mut().and_then(|map| map.remove(&id))
}

wrap_dev_tools_message_observer! {
    struct Cosmetic;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, browser: Option<&mut cef::Browser>,
            message_id: i32, success: i32, result: Option<&[u8]>) {
            let Some(page) = take_pending(message_id) else { return };
            if success == 0 { return }
            let Some(bytes) = result else { return };
            let Ok(message) = serde_json::from_slice::<serde_json::Value>(bytes) else { return };
            // CEF strips the CDP envelope: the result object arrives directly.
            let Some(text) = message.pointer("/result/value").and_then(|v| v.as_str()) else { return };
            let Ok((classes, ids)) = serde_json::from_str::<(Vec<String>, Vec<String>)>(text) else { return };
            let css = cosmetic_css(&page, &classes, &ids);
            if css.is_empty() { return }
            let Some(browser) = browser else { return };
            let Some(frame) = browser.main_frame() else { return };
            if CefString::from(&frame.url()).to_string() != page { return }
            let Ok(css) = serde_json::to_string(&css) else { return };
            let script = format!(
                "(()=>{{document.getElementById('oxyd-cosmetic')?.remove();\
                 const s=document.createElement('style');s.id='oxyd-cosmetic';\
                 s.textContent={css};(document.head||document.documentElement).appendChild(s);}})()"
            );
            frame.execute_java_script(Some(&CefString::from(script.as_str())), Some(&CefString::from("")), 0);
        }
    }
}

fn observer_for(browser: &mut cef::Browser) -> bool {
    let id = browser.identifier();
    if OBSERVERS.with(|map| map.borrow().contains_key(&id)) {
        return true;
    }
    let Some(host) = browser.host() else { return false };
    let Some(registration) = host.add_dev_tools_message_observer(Some(&mut Cosmetic::new())) else {
        return false;
    };
    OBSERVERS.with(|map| map.borrow_mut().insert(id, registration));
    true
}

/// Drop the DevTools registration when a browser goes away.
pub fn forget_browser(id: i32) {
    OBSERVERS.with(|map| {
        map.borrow_mut().remove(&id);
    });
    let mut guard = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(map) = guard.as_mut() {
        map.remove(&id);
    }
}

/// Ask the renderer for its class and id names, then hide matching ad slots.
pub fn inject_cosmetic(browser: Option<&mut cef::Browser>, frame: Option<&mut cef::Frame>) {
    if !enabled() || !ready() {
        return;
    }
    let Some(frame) = frame else { return };
    if frame.is_main() == 0 {
        return;
    }
    let page = CefString::from(&frame.url()).to_string();
    if !page.starts_with("http") || site_allowed(&host_of(&page).unwrap_or_default()) {
        return;
    }
    let Some(browser) = browser else { return };
    if !observer_for(browser) {
        return;
    }
    let Some(host) = browser.host() else { return };
    let Some(mut params) = cef::dictionary_value_create() else { return };
    params.set_string(Some(&CefString::from("expression")), Some(&CefString::from(COLLECT_JS)));
    params.set_bool(Some(&CefString::from("returnByValue")), 1);
    let _ = host.execute_dev_tools_method(0, Some(&CefString::from("Runtime.enable")), None);
    let message = host.execute_dev_tools_method(0, Some(&CefString::from("Runtime.evaluate")), Some(&mut params));
    if message > 0 {
        pending(message, page);
    }
}
