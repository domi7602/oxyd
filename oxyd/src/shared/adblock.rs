//! Native ad and tracker blocker built on Brave's `adblock-rust` engine.
//!
//! The browser filters requests itself, before they reach the network. That
//! replaces the uBlock Origin Lite extension: no Manifest V3 rule limits, no
//! extension process, and the same filter lists the big uBlock Origin uses.
//!
//! Fail-open: until the engine is built (first start, list download) requests
//! pass through unchanged. Tor sessions never filter; private sessions filter
//! without persisting their per-site exceptions.
use ::adblock::Engine;
use ::adblock::lists::{FilterSet, ParseOptions};
use ::adblock::request::Request;
use cef::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const SOURCES: [(&str, &str); 4] = [
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    (
        "easyprivacy.txt",
        "https://easylist.to/easylist/easyprivacy.txt",
    ),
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

// Network decisions happen on the IO thread; Views only read snapshots.
// Retain hostnames, never paths, query strings or a cross-navigation log.
#[derive(Default, Clone)]
pub struct PageBlocks {
    pub total: u64,
    pub domains: BTreeMap<String, u64>,
}

static PAGES: Mutex<BTreeMap<i32, PageBlocks>> = Mutex::new(BTreeMap::new());

pub fn reset_page(id: i32) {
    PAGES
        .lock()
        .expect("page blocks")
        .insert(id, PageBlocks::default());
}

pub fn page_blocks(id: i32) -> PageBlocks {
    PAGES
        .lock()
        .expect("page blocks")
        .get(&id)
        .cloned()
        .unwrap_or_default()
}

pub fn page_count(id: i32) -> u64 {
    PAGES
        .lock()
        .expect("page blocks")
        .get(&id)
        .map_or(0, |p| p.total)
}

pub fn record_block(id: i32, url: &str) {
    let mut pages = PAGES.lock().expect("page blocks");
    let Some(page) = pages.get_mut(&id) else {
        return;
    };
    page.total += 1;
    if let Some(host) = host_of(url)
        && (page.domains.len() < 128 || page.domains.contains_key(&host))
    {
        *page.domains.entry(host).or_default() += 1;
    }
}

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

fn host_matches(host: &str, entry: &str) -> bool {
    host == entry
        || host
            .strip_suffix(entry)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

fn allowed_by(hosts: &[String], host: &str) -> bool {
    let host = host.trim_start_matches("www.");
    hosts.iter().any(|entry| host_matches(host, entry))
}

fn toggle_allowed(hosts: &mut Vec<String>, host: &str) -> bool {
    let host = host.trim_start_matches("www.");
    if allowed_by(hosts, host) {
        // A broader exception also applies to this host and must be removed.
        hosts.retain(|entry| !host_matches(host, entry));
        false
    } else {
        hosts.push(host.to_owned());
        true
    }
}

/// True while the site was switched off in the menu.
pub fn site_allowed(host: &str) -> bool {
    let state = state().lock().expect("adblock state");
    allowed_by(&state.allowed, host)
}

fn toggle_site_with(host: &str, private: bool, write: impl FnOnce(&[String])) -> bool {
    let (allowed, hosts) = {
        let mut state = state().lock().expect("adblock state");
        let allowed = toggle_allowed(&mut state.allowed, host);
        (allowed, state.allowed.clone())
    };
    // Private exceptions live only in this process. Never write a private
    // browsing destination into the shared, persistent allowlist.
    if !private {
        write(&hosts);
    }
    allowed
}

/// Toggle the current site. Returns the new state: true = allowed (off).
pub fn toggle_site(host: &str) -> bool {
    toggle_site_with(host, super::session::private(), write_allowlist)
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
                    .filter(|(name, _)| valid_filter_list(&dir.join(name)))
                    .count();
                let _ = std::fs::write(dir.join("status"), format!("ready lists={lists}\n"));
            }
            Err(error) => eprintln!("Oxyd: Werbeblocker nicht geladen: {error}"),
        }
    });
}

#[cfg(target_os = "linux")]
struct DownloadLock {
    _file: std::fs::File,
}

#[cfg(not(target_os = "linux"))]
struct DownloadLock;

fn download_lock(path: &Path) -> std::io::Result<DownloadLock> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(path)?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(DownloadLock { _file: file })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        Ok(DownloadLock)
    }
}

fn valid_filter_list(file: &Path) -> bool {
    file.metadata().is_ok_and(|meta| meta.len() > 1024)
        && std::fs::read_to_string(file)
            .is_ok_and(|text| text.lines().any(|line| !line.trim().is_empty()))
}

fn download_temp(file: &Path) -> PathBuf {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    file.with_file_name(format!(".{name}.{}.download", std::process::id()))
}

fn fetch_missing(dir: &Path) {
    for (name, url) in SOURCES {
        let file = dir.join(name);
        let lock = match download_lock(&dir.join(format!(".{name}.lock"))) {
            Ok(lock) => lock,
            Err(error) => {
                eprintln!("Oxyd: Filterliste {name}: Sperre fehlgeschlagen: {error}");
                continue;
            }
        };
        // Another process may have completed the list while we waited.
        if valid_filter_list(&file) {
            drop(lock);
            continue;
        }
        if let Err(error) = download(url, &file) {
            eprintln!("Oxyd: Filterliste {name}: {error}");
        }
        drop(lock);
    }
}

fn download(url: &str, file: &Path) -> std::io::Result<()> {
    let temp = download_temp(file);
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
        .status();
    let status = match status {
        Ok(status) => status,
        Err(error) => {
            let _ = std::fs::remove_file(&temp);
            return Err(error);
        }
    };
    let result = if status.success() && valid_filter_list(&temp) {
        std::fs::rename(&temp, file)
    } else {
        Err(std::io::Error::other(format!(
            "Download fehlgeschlagen oder ungültig ({status})"
        )))
    };
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

fn is_filter_list(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "txt")
        && path.file_name().is_none_or(|name| name != "allow.txt")
}

fn build(dir: &Path) -> Result<Engine, String> {
    let mut set = FilterSet::new(false);
    set.add_filter_list(BOOTSTRAP.to_owned(), ParseOptions::default());
    // The four sources plus user rules. allow.txt is internal UI state, not
    // an adblock list: a bare hostname there would block third-party requests.
    let mut files = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| is_filter_list(path))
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
    let Some(host) = browser.host() else {
        return false;
    };
    let Some(registration) = host.add_dev_tools_message_observer(Some(&mut Cosmetic::new())) else {
        return false;
    };
    OBSERVERS.with(|map| map.borrow_mut().insert(id, registration));
    true
}

/// Drop the DevTools registration when a browser goes away.
pub fn forget_browser(id: i32) {
    PAGES.lock().expect("page blocks").remove(&id);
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
    let Some(mut params) = cef::dictionary_value_create() else {
        return;
    };
    params.set_string(
        Some(&CefString::from("expression")),
        Some(&CefString::from(COLLECT_JS)),
    );
    params.set_bool(Some(&CefString::from("returnByValue")), 1);
    let _ = host.execute_dev_tools_method(0, Some(&CefString::from("Runtime.enable")), None);
    let message = host.execute_dev_tools_method(
        0,
        Some(&CefString::from("Runtime.evaluate")),
        Some(&mut params),
    );
    if message > 0 {
        pending(message, page);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_counts_are_separate_and_last_for_one_document() {
        reset_page(101);
        reset_page(102);
        record_block(101, "https://ads.example/banner?ref=one");
        record_block(101, "https://ads.example/pixel");
        record_block(102, "https://tracker.example/script.js");
        assert_eq!(
            page_blocks(101).domains,
            BTreeMap::from([("ads.example".into(), 2)])
        );
        reset_page(101);
        assert_eq!(page_count(101), 0);
        assert_eq!(page_count(102), 1);
        forget_browser(102);
        record_block(102, "https://example.com/late");
        assert_eq!(page_count(102), 0);
        forget_browser(101);
    }

    #[test]
    fn site_exception_can_be_toggled_repeatedly() {
        let mut hosts = Vec::new();
        assert!(toggle_allowed(&mut hosts, "www.example.com"));
        assert!(allowed_by(&hosts, "example.com"));
        assert!(allowed_by(&hosts, "sub.example.com"));
        assert!(!toggle_allowed(&mut hosts, "example.com"));
        assert!(hosts.is_empty());
        assert!(toggle_allowed(&mut hosts, "example.com"));
        assert_eq!(hosts, ["example.com"]);
    }

    #[test]
    fn subdomain_toggle_removes_covering_exception() {
        let mut hosts = vec!["example.com".to_owned()];
        assert!(!toggle_allowed(&mut hosts, "sub.example.com"));
        assert!(hosts.is_empty());
        assert!(!allowed_by(&hosts, "sub.example.com"));
    }

    #[test]
    fn private_toggles_never_call_the_persistent_writer() {
        state().lock().unwrap().allowed.clear();
        let mut persisted = Vec::new();
        assert!(toggle_site_with("www.example.com", false, |hosts| {
            persisted = hosts.to_vec();
        }));
        assert_eq!(persisted, ["example.com"]);
        assert!(site_allowed("sub.example.com"));

        assert!(!toggle_site_with("sub.example.com", true, |_| {
            panic!("private Ausnahme wurde persistent gespeichert")
        }));
        assert!(!site_allowed("sub.example.com"));
        assert!(toggle_site_with("private.example", true, |_| {
            panic!("private Ausnahme wurde persistent gespeichert")
        }));
        assert!(site_allowed("private.example"));
        state().lock().unwrap().allowed.clear();
    }

    #[test]
    fn filter_validation_rejects_invalid_utf8() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "oxyd-filter-validation-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let valid = dir.join("valid.txt");
        let invalid = dir.join("invalid.txt");
        std::fs::write(&valid, "! valid\n".repeat(200)).unwrap();
        std::fs::write(&invalid, vec![0xff; 2048]).unwrap();
        assert!(valid_filter_list(&valid));
        assert!(!valid_filter_list(&invalid));
        assert_ne!(
            download_temp(&valid).file_name().unwrap(),
            "easylist.download"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn download_lock_excludes_another_opener() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("oxyd-filter-lock-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(".easylist.txt.lock");
        let first = download_lock(&path).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let second_path = path.clone();
        std::thread::spawn(move || {
            let _second = download_lock(&second_path).unwrap();
            tx.send(()).unwrap();
        });
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(75))
                .is_err()
        );
        drop(first);
        rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn allow_file_does_not_block_third_party_requests() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "oxyd-allowlist-test-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("allow.txt"), "allowed-example.com\n").unwrap();
        std::fs::write(dir.join("custom.txt"), "/advertising.png\n").unwrap();

        let engine = build(&dir).unwrap();
        let third_party = Request::new(
            "https://allowed-example.com/pixel.png",
            "https://publisher.example/",
            "image",
            "get",
        )
        .unwrap();
        let advertisement = Request::new(
            "https://cdn.example/advertising.png",
            "https://publisher.example/",
            "image",
            "get",
        )
        .unwrap();
        let exception_blocked = engine.check_network_request(&third_party).should_block();
        let advertisement_blocked = engine.check_network_request(&advertisement).should_block();
        std::fs::remove_dir_all(dir).unwrap();

        assert!(
            !exception_blocked,
            "allow.txt wurde als Blockierliste geladen"
        );
        assert!(advertisement_blocked, "custom.txt wurde nicht geladen");
    }
}
