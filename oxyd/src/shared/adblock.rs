//! Native ad and tracker blocker built on Brave's `adblock-rust` engine.
//!
//! The browser filters requests itself, before they reach the network. That
//! replaces the uBlock Origin Lite extension: no Manifest V3 rule limits, no
//! extension process, and the same filter lists, scriptlets, and `$redirect`
//! placeholders that uBlock Origin and Brave use.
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

use super::adblock_resources;

// (filename, url, trusted_for_scriptlets)
const SOURCES: [(&str, &str, bool); 9] = [
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt", false),
    (
        "easyprivacy.txt",
        "https://easylist.to/easylist/easyprivacy.txt",
        false,
    ),
    (
        "badware.txt",
        "https://ublockorigin.github.io/uAssets/filters/badware.txt",
        true,
    ),
    (
        "pgl.txt",
        "https://pgl.yoyo.org/adservers/serverlist.php?hostformat=adblockplus&showintro=0&mimetype=plaintext",
        false,
    ),
    (
        "ubo-filters.txt",
        "https://ublockorigin.github.io/uAssets/filters/filters.txt",
        true,
    ),
    (
        "ubo-quick-fixes.txt",
        "https://ublockorigin.github.io/uAssets/filters/quick-fixes.txt",
        true,
    ),
    (
        "ubo-privacy.txt",
        "https://ublockorigin.github.io/uAssets/filters/privacy.txt",
        true,
    ),
    (
        "ubo-unbreak.txt",
        "https://ublockorigin.github.io/uAssets/filters/unbreak.txt",
        true,
    ),
    (
        "ubo-filters-general.txt",
        "https://ublockorigin.github.io/uAssets/filters/filters-general.txt",
        true,
    ),
];

// Keeps the first minutes safe before the full lists have been fetched once.
const BOOTSTRAP: &str = include_str!("../../resources/bootstrap-filters.txt");

// Same-length JSON key replacements for YouTube API & watch HTML payloads.
// Preserving exact byte length keeps Content-Length and JSON validity intact.
const YT_KEY_REPLACEMENTS: [(&[u8], &[u8]); 3] = [
    (b"\"adPlacements\":", b"\"noPlacements\":"), // 15 bytes -> 15 bytes
    (b"\"playerAds\":", b"\"noPlayAds\":"),       // 12 bytes -> 12 bytes
    (b"\"adSlots\":", b"\"noSlots\":"),           // 10 bytes -> 10 bytes
];
const YT_MAX_KEY_LEN: usize = 15;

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

/// Action returned by the native adblocker for a network request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Block,
    Redirect(String),
    Rewrite(String),
}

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
            allowed: read_allowlist().unwrap_or_default(),
        })
    })
}

/// Tor stays unfiltered: blocking patterns would only add fingerprint surface.
/// Private windows filter like normal ones, Brave does the same.
pub fn enabled() -> bool {
    !super::session::tor() && std::env::var_os("OXYD_NO_ADBLOCK").is_none()
}

pub fn data_dir() -> Option<PathBuf> {
    super::data_dir().map(|dir| dir.join("filters"))
}

fn allowlist_dir() -> std::io::Result<PathBuf> {
    data_dir().ok_or_else(|| std::io::Error::other("Kein Filterverzeichnis"))
}

fn read_allowlist() -> std::io::Result<Vec<String>> {
    let text = match std::fs::read_to_string(allowlist_dir()?.join("allow.txt")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| line.trim_start_matches('.').to_ascii_lowercase())
        .collect())
}

fn persist_exception(host: &str, allowed: bool) -> std::io::Result<Vec<String>> {
    let dir = allowlist_dir()?;
    std::fs::create_dir_all(&dir)?;
    // Lock a stable sidecar, not allow.txt: atomic_write replaces that file.
    let lock = open_lock(&dir.join("allow.lock"))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(e) => return Err(e.into()),
        }
    }
    let mut hosts = read_allowlist()?;
    // A stale menu must not remove a wider exception added by another profile.
    if !allowed {
        let local = state().lock().expect("adblock state");
        let site = host.trim_start_matches("www.");
        if hosts.iter().any(|entry| {
            entry != site && host_matches(site, entry) && !local.allowed.contains(entry)
        }) {
            return Err(std::io::Error::other(
                "Übergeordnete Ausnahme wurde in einem anderen Profil geändert",
            ));
        }
    }
    // Another profile may already have applied the same menu action.
    if allowed_by(&hosts, host) != allowed {
        toggle_allowed(&mut hosts, host);
        let mut text = String::from("# Seiten ohne Werbeblocker\n");
        for entry in &hosts {
            text.push_str(entry);
            text.push('\n');
        }
        super::atomic_write(&dir.join("allow.txt"), text.as_bytes())?;
    }
    Ok(hosts)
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

fn toggle_site_with(
    host: &str,
    private: bool,
    persist: impl FnOnce(bool) -> std::io::Result<Vec<String>>,
) -> std::io::Result<bool> {
    if private {
        let mut state = state().lock().expect("adblock state");
        return Ok(toggle_allowed(&mut state.allowed, host));
    }
    // Menu actions run on the UI thread. Keep the network engine unlocked during I/O.
    let allowed = !site_allowed(host);
    let hosts = persist(allowed)?;
    state().lock().expect("adblock state").allowed = hosts;
    Ok(allowed)
}

/// Toggle the current site. Returns the new state: true = allowed (off).
pub fn toggle_site(host: &str) -> std::io::Result<bool> {
    toggle_site_with(host, super::session::private(), |allowed| {
        persist_exception(host, allowed)
    })
}

pub fn blocked_count() -> u64 {
    BLOCKED.load(Ordering::Relaxed)
}

pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}

const STALE_AFTER: std::time::Duration = std::time::Duration::from_secs(24 * 3600);
const ENGINE_CACHE: &str = "engine.dat";
const ENGINE_FINGERPRINT: &str = "engine.dat.sha256";

fn lists_fingerprint(dir: &Path) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(b"oxyd-engine-v1\0");
    hasher.update(BOOTSTRAP.as_bytes());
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
        hasher.update(file.file_name().unwrap_or_default().to_string_lossy().as_bytes());
        hasher.update(if is_trusted_list(&file) { b":T:" } else { b":U:" });
        if let Ok(meta) = file.metadata() {
            hasher.update(meta.len().to_le_bytes());
            if let Ok(modified) = meta.modified()
                && let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH)
            {
                hasher.update(dur.as_secs().to_le_bytes());
                hasher.update(dur.subsec_nanos().to_le_bytes());
            }
        }
        hasher.update(b"\n");
    }
    format!("{:x}", hasher.finalize())
}

fn save_engine_cache(dir: &Path, engine: &Engine, fingerprint: &str) {
    let cache_path = dir.join(ENGINE_CACHE);
    let fp_path = dir.join(ENGINE_FINGERPRINT);
    let tmp_cache = dir.join(format!(".{ENGINE_CACHE}.{}.tmp", std::process::id()));
    let tmp_fp = dir.join(format!(".{ENGINE_FINGERPRINT}.{}.tmp", std::process::id()));
    let bytes = engine.serialize();
    if std::fs::write(&tmp_cache, bytes).is_ok()
        && std::fs::rename(&tmp_cache, &cache_path).is_ok()
    {
        if std::fs::write(&tmp_fp, fingerprint).is_ok() {
            let _ = std::fs::rename(&tmp_fp, &fp_path);
        } else {
            let _ = std::fs::remove_file(&tmp_fp);
        }
    } else {
        let _ = std::fs::remove_file(&tmp_cache);
    }
}

fn load_or_build(dir: &Path) -> Result<Engine, String> {
    let fp = lists_fingerprint(dir);
    let cache_path = dir.join(ENGINE_CACHE);
    let fp_path = dir.join(ENGINE_FINGERPRINT);
    if let Ok(stored) = std::fs::read_to_string(&fp_path)
        && stored.trim() == fp
        && let Ok(bytes) = std::fs::read(&cache_path)
    {
        let mut engine = Engine::default();
        if engine.deserialize(&bytes).is_ok() {
            engine.use_resources(adblock_resources::builtin_resources());
            return Ok(engine);
        }
    }
    let engine = build(dir)?;
    save_engine_cache(dir, &engine, &fp);
    Ok(engine)
}

fn is_stale(file: &Path, max_age: std::time::Duration) -> bool {
    let Ok(meta) = file.metadata() else {
        return true;
    };
    let Ok(modified) = meta.modified() else {
        return true;
    };
    modified.elapsed().is_ok_and(|age| age >= max_age)
}

fn refresh_stale(dir: &Path) -> bool {
    let mut updated = false;
    for (name, url, _) in SOURCES {
        let file = dir.join(name);
        if !is_stale(&file, STALE_AFTER) {
            continue;
        }
        let Ok(lock) = download_lock(&dir.join(format!(".{name}.lock"))) else {
            continue;
        };
        if !is_stale(&file, STALE_AFTER) {
            drop(lock);
            continue;
        }
        if download(url, &file).is_ok() {
            updated = true;
        }
        drop(lock);
    }
    updated
}

fn install_engine(dir: &Path, engine: Engine) {
    let mut guard = state().lock().expect("adblock state");
    guard.engine = Some(engine);
    drop(guard);
    READY.store(true, Ordering::Relaxed);
    let lists = SOURCES
        .iter()
        .filter(|(name, _, _)| valid_filter_list(&dir.join(name)))
        .count();
    let _ = std::fs::write(dir.join("status"), format!("ready lists={lists}\n"));
    super::simple_handler::prearm_all_browsers();
}

/// Build the engine from cached serialized data or filter lists, fetching
/// missing lists first. Afterwards refresh any stale (>24h) lists in the
/// background and swap in the updated engine transparently.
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
        match load_or_build(&dir) {
            Ok(engine) => install_engine(&dir, engine),
            Err(error) => {
                eprintln!("Oxyd: Werbeblocker nicht geladen: {error}");
                return;
            }
        }
        if refresh_stale(&dir)
            && let Ok(engine) = build(&dir)
        {
            let fp = lists_fingerprint(&dir);
            save_engine_cache(&dir, &engine, &fp);
            install_engine(&dir, engine);
        }
    });
}

struct DownloadLock {
    _file: std::fs::File,
}

fn open_lock(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

fn download_lock(path: &Path) -> std::io::Result<DownloadLock> {
    let file = open_lock(path)?;
    file.lock()?;
    Ok(DownloadLock { _file: file })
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
    for (name, url, _) in SOURCES {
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
    let mut cmd = super::command(if cfg!(windows) { "curl.exe" } else { "curl" });
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let status = cmd
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "5",
            "--max-time",
            "60",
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

fn is_trusted_list(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    SOURCES
        .iter()
        .any(|(source_name, _, trusted)| *trusted && *source_name == name)
}

fn build(dir: &Path) -> Result<Engine, String> {
    let mut set = FilterSet::new(false);
    set.add_filter_list(BOOTSTRAP.to_owned(), ParseOptions::default());
    // Official sources plus user rules. allow.txt is internal UI state, not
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
            let options = if is_trusted_list(&file) {
                ParseOptions {
                    permissions: adblock_resources::TRUSTED_PERMISSION,
                    ..ParseOptions::default()
                }
            } else {
                ParseOptions::default()
            };
            set.add_filter_list(text, options);
        }
    }
    let mut engine = Engine::new_with_filter_set(set);
    engine.use_resources(adblock_resources::builtin_resources());
    Ok(engine)
}

/// CEF resource type as the string the filter lists expect.
pub fn resource_type(kind: cef::ResourceType) -> &'static str {
    use cef::ResourceType;
    match kind {
        ResourceType::MAIN_FRAME | ResourceType::NAVIGATION_PRELOAD_MAIN_FRAME => "main_frame",
        ResourceType::SUB_FRAME | ResourceType::NAVIGATION_PRELOAD_SUB_FRAME => "sub_frame",
        ResourceType::STYLESHEET => "stylesheet",
        ResourceType::SCRIPT => "script",
        ResourceType::IMAGE | ResourceType::FAVICON => "image",
        ResourceType::FONT_RESOURCE => "font",
        ResourceType::OBJECT | ResourceType::PLUGIN_RESOURCE => "object",
        ResourceType::MEDIA => "media",
        ResourceType::XHR => "xmlhttprequest",
        ResourceType::PING => "ping",
        ResourceType::CSP_REPORT => "csp_report",
        ResourceType::WORKER | ResourceType::SHARED_WORKER | ResourceType::SERVICE_WORKER => {
            "script"
        }
        _ => "other",
    }
}

/// Evaluate a subresource request. Navigations are never blocked here.
/// Checks `$redirect=` placeholders before plain cancellation so anti-adblock
/// probes like YouTube's `ad_status.js` receive a clean HTTP 200 stub instead
/// of a detectable network error.
pub fn check_request(url: &str, source: &str, kind: &str, method: &str) -> Decision {
    if !enabled() || kind == "main_frame" || !url.starts_with("http") {
        return Decision::Allow;
    }
    let Some(source_host) = host_of(source) else {
        return Decision::Allow;
    };
    let guard = state().lock().expect("adblock state");
    if allowed_by(&guard.allowed, &source_host) {
        return Decision::Allow;
    }
    let Some(engine) = guard.engine.as_ref() else {
        return Decision::Allow;
    };
    let owned_method;
    let req_method = match method {
        "" | "GET" | "get" => "get",
        "POST" | "post" => "post",
        "HEAD" | "head" => "head",
        "OPTIONS" | "options" => "options",
        "PUT" | "put" => "put",
        "DELETE" | "delete" => "delete",
        "PATCH" | "patch" => "patch",
        other => {
            owned_method = other.to_ascii_lowercase();
            owned_method.as_str()
        }
    };
    let Ok(request) = Request::new(url, source, kind, req_method) else {
        return Decision::Allow;
    };
    let result = engine.check_network_request(&request);
    if let Some(ref redirect) = result.redirect
        && redirect.starts_with("data:")
    {
        BLOCKED.fetch_add(1, Ordering::Relaxed);
        return Decision::Redirect(redirect.clone());
    }
    if result.should_block() {
        BLOCKED.fetch_add(1, Ordering::Relaxed);
        return Decision::Block;
    }
    if let Some(rewritten) = result.rewritten_url
        && rewritten != url
    {
        return Decision::Rewrite(rewritten);
    }
    Decision::Allow
}

/// Should this subresource be blocked? Navigations are never blocked here.
pub fn should_block(url: &str, source: &str, kind: &str) -> bool {
    matches!(
        check_request(url, source, kind, "get"),
        Decision::Block | Decision::Redirect(_)
    )
}

/// Parse a `data:<mime>;base64,<payload>` URL produced by `adblock-rust`.
pub fn parse_data_url(data_url: &str) -> Option<(String, Vec<u8>)> {
    let rest = data_url.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    let (mime, is_base64) = match meta.strip_suffix(";base64") {
        Some(m) => (m, true),
        None => (meta, false),
    };
    let mime = if mime.is_empty() {
        "application/octet-stream".to_owned()
    } else {
        mime.split(';').next().unwrap_or(mime).to_owned()
    };
    let body = if is_base64 {
        adblock_resources::decode_base64(payload)?
    } else {
        payload.as_bytes().to_vec()
    };
    Some((mime, body))
}

// ---------------------------------------------------------------------------
// YouTube response stream sanitizer (handles uBO $replace= rules in browser)
// ---------------------------------------------------------------------------

pub fn is_youtube_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == "youtube.com"
        || host.ends_with(".youtube.com")
        || host == "youtube-nocookie.com"
        || host.ends_with(".youtube-nocookie.com")
}

fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    if nb.len() > hb.len() {
        return false;
    }
    hb.windows(nb.len()).any(|w| w.eq_ignore_ascii_case(nb))
}

/// True when the response should pass through the streaming YouTube JSON key
/// sanitizer (`"adPlacements":`, `"playerAds":`, `"adSlots":`).
pub fn should_sanitize_youtube_response(url: &str, source: &str, mime_type: &str) -> bool {
    // Fast path: skip URL parsing and mutex locking for all non-YouTube traffic.
    if !contains_ascii_ci(url, "youtube") || !enabled() {
        return false;
    }
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    if !is_youtube_host(host) {
        return false;
    }
    let path = parsed.path();
    let target_path = path == "/watch"
        || path == "/playlist"
        || path.starts_with("/youtubei/v1/player")
        || path.starts_with("/youtubei/v1/get_watch")
        || path.starts_with("/youtubei/v1/next")
        || path.starts_with("/youtubei/v1/browse")
        || path.starts_with("/youtubei/v1/reel/reel_watch_sequence");
    if !target_path {
        return false;
    }
    if !(mime_type.is_empty()
        || contains_ascii_ci(mime_type, "json")
        || contains_ascii_ci(mime_type, "html")
        || contains_ascii_ci(mime_type, "javascript")
        || contains_ascii_ci(mime_type, "text/plain"))
    {
        return false;
    }
    let check_host = host_of(source).unwrap_or_else(|| host.to_ascii_lowercase());
    !site_allowed(&check_host)
}

/// Streaming, chunk-boundary-safe, exact-length JSON key sanitizer for YouTube.
#[derive(Default)]
pub struct YoutubeStreamSanitizer {
    carry: Vec<u8>,
    pending_out: Vec<u8>,
    pending_pos: usize,
    pub replacements: u64,
}

impl YoutubeStreamSanitizer {
    pub fn new() -> Self {
        Self::default()
    }

    fn replace_in_place(&mut self, buf: &mut [u8]) {
        for (needle, repl) in YT_KEY_REPLACEMENTS {
            debug_assert_eq!(needle.len(), repl.len());
            if buf.len() < needle.len() {
                continue;
            }
            let mut i = 0;
            while i + needle.len() <= buf.len() {
                if &buf[i..i + needle.len()] == needle {
                    buf[i..i + needle.len()].copy_from_slice(repl);
                    self.replacements += 1;
                    i += needle.len();
                } else {
                    i += 1;
                }
            }
        }
    }

    /// Process a chunk (or `None` at EOF) into `out`.
    /// Returns `(bytes_read_from_input, bytes_written_to_output, done)`.
    pub fn process(&mut self, input: Option<&[u8]>, out: &mut [u8]) -> (usize, usize, bool) {
        let mut written = 0;

        // First drain any buffered output left over from a previous call.
        if self.pending_pos < self.pending_out.len() {
            let avail = self.pending_out.len() - self.pending_pos;
            let n = avail.min(out.len());
            out[..n].copy_from_slice(&self.pending_out[self.pending_pos..self.pending_pos + n]);
            self.pending_pos += n;
            written += n;
            if self.pending_pos >= self.pending_out.len() {
                self.pending_out.clear();
                self.pending_pos = 0;
            } else {
                return (0, written, false);
            }
        }

        match input {
            Some(chunk) if !chunk.is_empty() => {
                let mut combined = Vec::with_capacity(self.carry.len() + chunk.len());
                combined.extend_from_slice(&self.carry);
                combined.extend_from_slice(chunk);
                let read = chunk.len();

                self.replace_in_place(&mut combined);

                let hold = (YT_MAX_KEY_LEN - 1).min(combined.len());
                let emit_len = combined.len() - hold;
                let emit = &combined[..emit_len];
                self.carry = combined[emit_len..].to_vec();

                let space = out.len() - written;
                let n = emit.len().min(space);
                out[written..written + n].copy_from_slice(&emit[..n]);
                written += n;
                if n < emit.len() {
                    self.pending_out = emit[n..].to_vec();
                    self.pending_pos = 0;
                }
                (read, written, false)
            }
            Some(_) => (0, written, false),
            None => {
                // EOF: sanitize and flush remaining carry bytes.
                let mut tail = std::mem::take(&mut self.carry);
                self.replace_in_place(&mut tail);
                let space = out.len() - written;
                let n = tail.len().min(space);
                out[written..written + n].copy_from_slice(&tail[..n]);
                written += n;
                if n < tail.len() {
                    self.pending_out = tail[n..].to_vec();
                    self.pending_pos = 0;
                    (0, written, false)
                } else {
                    (0, written, true)
                }
            }
        }
    }
}

fn css_rules(selectors: impl IntoIterator<Item = String>) -> String {
    // Emit one rule per selector so a single unsupported vendor pseudo-class
    // in a community list cannot invalidate the entire stylesheet.
    selectors
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .map(|s| format!("{s}{{display:none!important}}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Site-specific CSS + scriptlets from `adblock-rust` for a URL.
pub fn url_startup_payload(url: &str) -> Option<(String, String)> {
    if !enabled() {
        return None;
    }
    let host = host_of(url)?;
    if site_allowed(&host) {
        return None;
    }
    let guard = state().lock().expect("adblock state");
    let engine = guard.engine.as_ref()?;
    let resources = engine.url_cosmetic_resources(url);
    let css = css_rules(resources.hide_selectors);
    let script = resources.injected_script;
    if css.is_empty() && script.is_empty() {
        None
    } else {
        Some((css, script))
    }
}

/// Build the `document_start` script registered via CDP
/// `Page.addScriptToEvaluateOnNewDocument`. Guarded by hostname so it never
/// affects an unrelated origin during a fast cross-site navigation.
pub fn build_document_start_js(url: &str) -> Option<String> {
    let host = host_of(url)?;
    let (css, scriptlets) = url_startup_payload(url)?;
    let base_host = host.trim_start_matches("www.").to_ascii_lowercase();
    let base_host_json = serde_json::to_string(&base_host).ok()?;
    let css_json = serde_json::to_string(&css).ok()?;
    let yt_extra = is_youtube_host(&host);
    let mut js = format!(
        "(()=>{{const h=(location.hostname||'').toLowerCase();\
         const base={base_host_json};\
         if(h!==base&&!h.endsWith('.'+base))return;\n"
    );
    if !scriptlets.is_empty() {
        js.push_str("try{\n");
        js.push_str(&scriptlets);
        js.push_str("\n}catch(_){}\n");
    }
    if !css.is_empty() {
        js.push_str(&format!(
            "const css={css_json};\
             const applyCss=()=>{{\
               let s=document.getElementById('oxyd-cosmetic-static');\
               if(!s){{s=document.createElement('style');s.id='oxyd-cosmetic-static';\
                 s.textContent=css;(document.head||document.documentElement)?.appendChild(s);}}\
             }};\
             if(document.documentElement)applyCss();\
             document.addEventListener('DOMContentLoaded',applyCss,{{once:true}});"
        ));
        if yt_extra {
            js.push_str("document.addEventListener('yt-navigate-finish',applyCss);");
        }
    }
    js.push_str("})();");
    Some(js)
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
    css_rules(selectors)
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
    static OBSERVERS: std::cell::RefCell<BTreeMap<i32, cef::Registration>> =
        const { std::cell::RefCell::new(BTreeMap::new()) };
    // Last registered Page.addScriptToEvaluateOnNewDocument (host, script_id).
    static DOC_SCRIPTS: std::cell::RefCell<BTreeMap<i32, (String, String)>> =
        const { std::cell::RefCell::new(BTreeMap::new()) };
    // Pre-armed YouTube scriptlet ID so even the very first navigation in a
    // brand-new tab executes scriptlets at document_start.
    static YT_SCRIPTS: std::cell::RefCell<BTreeMap<i32, String>> =
        const { std::cell::RefCell::new(BTreeMap::new()) };
    static PAGE_ENABLED: std::cell::RefCell<std::collections::BTreeSet<i32>> =
        const { std::cell::RefCell::new(std::collections::BTreeSet::new()) };
}

enum PendingKind {
    Cosmetic { browser_id: i32, page: String },
    DocScriptAdded { browser_id: i32, host: String },
    YtScriptAdded { browser_id: i32 },
}

// DevTools results may arrive on a different thread than the request.
static PENDING: Mutex<Option<BTreeMap<i32, PendingKind>>> = Mutex::new(None);

fn pending(id: i32, kind: PendingKind) {
    let mut guard = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(Default::default);
    if map.len() > 128 {
        map.clear();
    }
    map.insert(id, kind);
}

fn take_pending(id: i32) -> Option<PendingKind> {
    let mut guard = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_mut().and_then(|map| map.remove(&id))
}

wrap_dev_tools_message_observer! {
    struct Cosmetic;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, browser: Option<&mut cef::Browser>,
            message_id: i32, success: i32, result: Option<&[u8]>) {
            let Some(kind) = take_pending(message_id) else { return };
            if success == 0 { return }
            let Some(bytes) = result else { return };
            let Ok(message) = serde_json::from_slice::<serde_json::Value>(bytes) else { return };
            match kind {
                PendingKind::DocScriptAdded { browser_id, host } => {
                    let Some(identifier) = message.get("identifier").and_then(|v| v.as_str()) else { return };
                    let old = DOC_SCRIPTS.with(|map| {
                        map.borrow_mut().insert(browser_id, (host, identifier.to_owned()))
                    });
                    if let (Some((_, old_id)), Some(browser)) = (old, browser)
                        && let Some(host_obj) = browser.host()
                        && let Some(mut params) = cef::dictionary_value_create()
                    {
                        params.set_string(
                            Some(&CefString::from("identifier")),
                            Some(&CefString::from(old_id.as_str())),
                        );
                        let _ = host_obj.execute_dev_tools_method(
                            0,
                            Some(&CefString::from("Page.removeScriptToEvaluateOnNewDocument")),
                            Some(&mut params),
                        );
                    }
                }
                PendingKind::YtScriptAdded { browser_id } => {
                    let Some(identifier) = message.get("identifier").and_then(|v| v.as_str()) else { return };
                    let old = YT_SCRIPTS.with(|map| {
                        map.borrow_mut().insert(browser_id, identifier.to_owned())
                    });
                    if let (Some(old_id), Some(browser)) = (old, browser)
                        && let Some(host_obj) = browser.host()
                        && let Some(mut params) = cef::dictionary_value_create()
                    {
                        params.set_string(
                            Some(&CefString::from("identifier")),
                            Some(&CefString::from(old_id.as_str())),
                        );
                        let _ = host_obj.execute_dev_tools_method(
                            0,
                            Some(&CefString::from("Page.removeScriptToEvaluateOnNewDocument")),
                            Some(&mut params),
                        );
                    }
                }
                PendingKind::Cosmetic { browser_id: _, page } => {
                    // CEF strips the CDP envelope: the result object arrives directly.
                    let Some(text) = message.pointer("/result/value").and_then(|v| v.as_str()) else { return };
                    let Ok((classes, ids)) = serde_json::from_str::<(Vec<String>, Vec<String>)>(text) else { return };
                    let css = cosmetic_css(&page, &classes, &ids);
                    if css.is_empty() { return }
                    let Some(browser) = browser else { return };
                    let Some(frame) = browser.main_frame() else { return };
                    // Compare hosts (not full URLs) so SPA history.replaceState or
                    // query parameter updates don't silently drop cosmetic styles.
                    let current = CefString::from(&frame.url()).to_string();
                    if host_of(&current) != host_of(&page) { return }
                    let Ok(css) = serde_json::to_string(&css) else { return };
                    let script = format!(
                        "(()=>{{document.getElementById('oxyd-cosmetic')?.remove();\
                         const s=document.createElement('style');s.id='oxyd-cosmetic';\
                         s.textContent={css};(document.head||document.documentElement)?.appendChild(s);}})()"
                    );
                    frame.execute_java_script(Some(&CefString::from(script.as_str())), Some(&CefString::from("")), 0);
                }
            }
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

fn remove_doc_script(browser: &mut cef::Browser) {
    let id = browser.identifier();
    let old = DOC_SCRIPTS.with(|map| map.borrow_mut().remove(&id));
    if let Some((_, script_id)) = old
        && let Some(host) = browser.host()
        && let Some(mut params) = cef::dictionary_value_create()
    {
        params.set_string(
            Some(&CefString::from("identifier")),
            Some(&CefString::from(script_id.as_str())),
        );
        let _ = host.execute_dev_tools_method(
            0,
            Some(&CefString::from("Page.removeScriptToEvaluateOnNewDocument")),
            Some(&mut params),
        );
    }
}

fn remove_yt_script(browser: &mut cef::Browser) {
    let id = browser.identifier();
    let old = YT_SCRIPTS.with(|map| map.borrow_mut().remove(&id));
    if let Some(script_id) = old
        && let Some(host) = browser.host()
        && let Some(mut params) = cef::dictionary_value_create()
    {
        params.set_string(
            Some(&CefString::from("identifier")),
            Some(&CefString::from(script_id.as_str())),
        );
        let _ = host.execute_dev_tools_method(
            0,
            Some(&CefString::from("Page.removeScriptToEvaluateOnNewDocument")),
            Some(&mut params),
        );
    }
}

/// Pre-arm the hostname-guarded YouTube `document_start` script on a browser
/// so even the very first navigation to YouTube runs all scriptlets and
/// cosmetic rules before inline `<script>` tags execute.
pub fn prearm_youtube(browser: Option<&mut cef::Browser>) {
    let Some(browser) = browser else { return };
    if !enabled() || !ready() || site_allowed("youtube.com") {
        remove_yt_script(browser);
        return;
    }
    let id = browser.identifier();
    if YT_SCRIPTS.with(|map| map.borrow().contains_key(&id)) {
        return;
    }
    let Some(source_js) = build_document_start_js("https://www.youtube.com/watch?v=") else {
        return;
    };
    if !observer_for(browser) {
        return;
    }
    let Some(host) = browser.host() else { return };
    if PAGE_ENABLED.with(|set| set.borrow_mut().insert(id)) {
        let _ = host.execute_dev_tools_method(0, Some(&CefString::from("Page.enable")), None);
    }
    let Some(mut params) = cef::dictionary_value_create() else {
        return;
    };
    params.set_string(
        Some(&CefString::from("source")),
        Some(&CefString::from(source_js.as_str())),
    );
    let message = host.execute_dev_tools_method(
        0,
        Some(&CefString::from("Page.addScriptToEvaluateOnNewDocument")),
        Some(&mut params),
    );
    if message > 0 {
        pending(message, PendingKind::YtScriptAdded { browser_id: id });
    }
}

/// Synchronize registered `document_start` scripts after the user toggles
/// the shield for `host`.
pub fn refresh_site_scripts(browser: Option<&mut cef::Browser>, url: &str) {
    let Some(browser) = browser else { return };
    if host_of(url).is_some_and(|h| is_youtube_host(&h)) {
        if site_allowed("youtube.com") {
            remove_yt_script(browser);
        } else {
            prearm_youtube(Some(browser));
        }
    }
    register_doc_script_ui(browser, url);
}

fn register_doc_script_ui(browser: &mut cef::Browser, url: &str) {
    if !enabled() || !ready() {
        remove_doc_script(browser);
        return;
    }
    if !url.starts_with("http") {
        remove_doc_script(browser);
        return;
    }
    let Some(host_name) = host_of(url) else {
        return;
    };
    if site_allowed(&host_name) {
        if is_youtube_host(&host_name) {
            remove_yt_script(browser);
        }
        remove_doc_script(browser);
        return;
    }
    if is_youtube_host(&host_name) {
        prearm_youtube(Some(browser));
        if host_name == "www.youtube.com" || host_name == "youtube.com" {
            return;
        }
    }
    let id = browser.identifier();
    let base_host = host_name.trim_start_matches("www.").to_owned();
    if DOC_SCRIPTS.with(|map| {
        map.borrow()
            .get(&id)
            .is_some_and(|(existing, _)| *existing == base_host)
    }) {
        return;
    }
    let Some(source_js) = build_document_start_js(url) else {
        remove_doc_script(browser);
        return;
    };
    if !observer_for(browser) {
        return;
    }
    let Some(host) = browser.host() else { return };
    if PAGE_ENABLED.with(|set| set.borrow_mut().insert(id)) {
        let _ = host.execute_dev_tools_method(0, Some(&CefString::from("Page.enable")), None);
    }
    let Some(mut params) = cef::dictionary_value_create() else {
        return;
    };
    params.set_string(
        Some(&CefString::from("source")),
        Some(&CefString::from(source_js.as_str())),
    );
    let message = host.execute_dev_tools_method(
        0,
        Some(&CefString::from("Page.addScriptToEvaluateOnNewDocument")),
        Some(&mut params),
    );
    if message > 0 {
        pending(
            message,
            PendingKind::DocScriptAdded {
                browser_id: id,
                host: base_host,
            },
        );
    }
}

wrap_task! {
    struct PrepareDocScript {
        browser: cef::Browser,
        url: String,
    }
    impl Task {
        fn execute(&self) {
            let mut browser = self.browser.clone();
            register_doc_script_ui(&mut browser, &self.url);
        }
    }
}

/// Schedule registration of `document_start` scriptlets and site-specific
/// cosmetic CSS for a main-frame navigation. Safe to call from any thread
/// (e.g. `on_before_browse` on the IO thread or `on_load_start` on UI).
pub fn prepare_document(browser: Option<&mut cef::Browser>, url: &str) {
    let Some(browser) = browser else { return };
    if currently_on(ThreadId::UI) != 0 {
        register_doc_script_ui(browser, url);
    } else {
        let mut task = PrepareDocScript::new(browser.clone(), url.to_owned());
        post_task(ThreadId::UI, Some(&mut task));
    }
}

/// Drop the DevTools registration when a browser goes away.
pub fn forget_browser(id: i32) {
    PAGES.lock().expect("page blocks").remove(&id);
    OBSERVERS.with(|map| {
        map.borrow_mut().remove(&id);
    });
    DOC_SCRIPTS.with(|map| {
        map.borrow_mut().remove(&id);
    });
    YT_SCRIPTS.with(|map| {
        map.borrow_mut().remove(&id);
    });
    PAGE_ENABLED.with(|set| {
        set.borrow_mut().remove(&id);
    });
    let mut guard = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(map) = guard.as_mut() {
        map.retain(|_, kind| match kind {
            PendingKind::Cosmetic { browser_id, .. }
            | PendingKind::DocScriptAdded { browser_id, .. }
            | PendingKind::YtScriptAdded { browser_id } => *browser_id != id,
        });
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
    // Ensure document_start scriptlets are armed for subsequent reloads / SPA.
    register_doc_script_ui(browser, &page);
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
        pending(
            message,
            PendingKind::Cosmetic {
                browser_id: browser.identifier(),
                page,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static ALLOWLIST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
    fn allowlist_preserves_other_process_changes() {
        // Each child has its own OnceLock, but both use the same test directory.
        let spawn = |root: &Path, profile: &str| {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("allowlist_preserves_other_process_changes")
                .env("LOCALAPPDATA", root)
                .env("OXYD_PROFILE", profile)
                .env_remove("OXYD_SESSION_DIR")
                .env("OXYD_TEST_ALLOWLIST_ROOT", root)
                .status()
                .unwrap();
            assert!(status.success(), "profile {profile}: {status}");
        };
        if let Some(root) = std::env::var_os("OXYD_TEST_ALLOWLIST_ROOT") {
            let root = Path::new(&root);
            assert_eq!(data_dir().unwrap(), root.join("Oxyd/filters"));
            if std::env::var("OXYD_PROFILE").unwrap() == "first" {
                assert!(toggle_site("first.example").unwrap());
            } else {
                assert!(!site_allowed("first.example"));
                spawn(root, "first");
                assert!(toggle_site("second.example").unwrap());
                assert!(site_allowed("first.example"));
                let saved = read_allowlist().unwrap();
                assert!(allowed_by(&saved, "first.example"), "{saved:?}");
                assert!(allowed_by(&saved, "second.example"), "{saved:?}");

                // Simulate another profile removing one entry and adding a third.
                persist_exception("first.example", false).unwrap();
                persist_exception("third.example", true).unwrap();
                assert!(toggle_site("www.third.example").unwrap());
                assert!(!site_allowed("first.example"));
                assert_eq!(
                    read_allowlist().unwrap(),
                    ["second.example", "third.example"]
                );

                let dir = data_dir().unwrap();
                let lock = download_lock(&dir.join("allow.lock")).unwrap();
                assert!(toggle_site("second.example").is_err());
                drop(lock);
                assert!(site_allowed("second.example"));
                assert_eq!(
                    read_allowlist().unwrap(),
                    ["second.example", "third.example"]
                );

                assert!(toggle_site("sub.parent.example").unwrap());
                let other = persist_exception("parent.example", true).unwrap();
                assert!(toggle_site("sub.parent.example").is_err());
                assert_eq!(read_allowlist().unwrap(), other);

                let path = dir.join("allow.txt");
                std::fs::write(&path, [0xff]).unwrap();
                assert!(toggle_site("second.example").is_err());
                assert!(site_allowed("second.example"));
                assert_eq!(std::fs::read(path).unwrap(), [0xff]);
            }
            return;
        }
        let root = std::env::temp_dir().join(format!("oxyd-allow-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        spawn(&root, "second");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn private_toggles_never_call_the_persistent_writer() {
        let _guard = ALLOWLIST_LOCK.lock().unwrap();
        state().lock().unwrap().allowed.clear();
        assert!(
            toggle_site_with("www.example.com", false, |allowed| {
                assert!(allowed);
                Ok(vec!["example.com".to_owned()])
            })
            .unwrap()
        );
        assert!(site_allowed("sub.example.com"));

        let never_write = |_| panic!("private Ausnahme wurde persistent gespeichert");
        assert!(!toggle_site_with("sub.example.com", true, never_write).unwrap());
        assert!(!site_allowed("sub.example.com"));
        assert!(toggle_site_with("private.example", true, never_write).unwrap());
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
            let second = download_lock(&second_path).unwrap();
            drop(second);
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

    #[test]
    fn youtube_stream_sanitizer_handles_split_chunks_and_preserves_length() {
        let input = br#"{"videoDetails":{"title":"ok"},"adPlacements":[{"a":1}],"playerAds":[{"b":2}],"adSlots":[{"c":3}]}"#;
        let mut sanitizer = YoutubeStreamSanitizer::new();
        let mut output = Vec::new();
        let mut buf = [0u8; 7];
        for chunk in input.chunks(5) {
            let (read, written, done) = sanitizer.process(Some(chunk), &mut buf);
            assert_eq!(read, chunk.len());
            assert!(!done);
            output.extend_from_slice(&buf[..written]);
            // Drain any pending bytes that didn't fit in the tiny 7-byte buffer.
            loop {
                let (r, w, d) = sanitizer.process(Some(b""), &mut buf);
                assert_eq!(r, 0);
                assert!(!d);
                if w == 0 {
                    break;
                }
                output.extend_from_slice(&buf[..w]);
            }
        }
        loop {
            let (_, written, done) = sanitizer.process(None, &mut buf);
            output.extend_from_slice(&buf[..written]);
            if done {
                break;
            }
        }
        assert_eq!(output.len(), input.len());
        let text = std::str::from_utf8(&output).unwrap();
        assert!(!text.contains("\"adPlacements\":"));
        assert!(!text.contains("\"playerAds\":"));
        assert!(!text.contains("\"adSlots\":"));
        assert!(text.contains("\"noPlacements\":"));
        assert!(text.contains("\"noPlayAds\":"));
        assert!(text.contains("\"noSlots\":"));
        assert!(text.contains("\"title\":\"ok\""));
        assert_eq!(sanitizer.replacements, 3);
        let parsed: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed["videoDetails"]["title"], "ok");
    }

    #[test]
    fn parse_data_url_decodes_base64_and_mime() {
        let (mime, body) = parse_data_url("data:application/javascript;base64,KCgpPT57fSkoKTs=").unwrap();
        assert_eq!(mime, "application/javascript");
        assert_eq!(body, b"(()=>{})();");
    }

    #[test]
    fn trusted_permission_applies_only_to_official_trusted_lists() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "oxyd-trust-test-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("ubo-quick-fixes.txt"),
            "www.youtube.com##+js(trusted-rpfr, '\"adPlacements\"', '\"no_ads\"', player?)\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("custom.txt"),
            "untrusted.example##+js(trusted-rpfr, 'a', 'b', c)\n",
        )
        .unwrap();
        let engine = build(&dir).unwrap();
        let yt = engine.url_cosmetic_resources("https://www.youtube.com/watch?v=abc");
        let untrusted = engine.url_cosmetic_resources("https://untrusted.example/");
        std::fs::remove_dir_all(dir).unwrap();
        assert!(
            yt.injected_script.contains("oxydTrustedRpfr"),
            "trusted scriptlet missing for YouTube: {}",
            yt.injected_script
        );
        assert!(
            !untrusted.injected_script.contains("oxydTrustedRpfr"),
            "untrusted list must not invoke trusted scriptlets"
        );
    }

    #[test]
    fn redirect_rule_resolves_to_noopjs_data_url() {
        let mut set = FilterSet::new(false);
        set.add_filter_list(
            "||static.doubleclick.net/instream/ad_status.js$script,redirect=noopjs\n".to_owned(),
            ParseOptions::default(),
        );
        let mut engine = Engine::new_with_filter_set(set);
        engine.use_resources(adblock_resources::builtin_resources());
        let req = Request::new(
            "https://static.doubleclick.net/instream/ad_status.js",
            "https://www.youtube.com/watch?v=abc",
            "script",
            "get",
        )
        .unwrap();
        let result = engine.check_network_request(&req);
        assert!(
            result
                .redirect
                .as_deref()
                .is_some_and(|r| r.starts_with("data:application/javascript;base64,")),
            "expected noopjs redirect, got {result:?}"
        );
    }

    #[test]
    fn engine_cache_round_trip_and_fingerprint_invalidation() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("oxyd-engine-cache-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("custom.txt"), "/cached-ad.js\n").unwrap();
        let fp1 = lists_fingerprint(&dir);
        let engine = load_or_build(&dir).unwrap();
        assert!(dir.join(ENGINE_CACHE).is_file());
        assert!(dir.join(ENGINE_FINGERPRINT).is_file());
        drop(engine);

        // Second load deserializes from engine.dat and still blocks.
        let cached = load_or_build(&dir).unwrap();
        let req = Request::new(
            "https://cdn.example/cached-ad.js",
            "https://example.com/",
            "script",
            "get",
        )
        .unwrap();
        assert!(cached.check_network_request(&req).should_block());

        // Modifying a list changes the fingerprint.
        std::fs::write(dir.join("custom.txt"), "/cached-ad.js\n/another-ad.js\n").unwrap();
        let fp2 = lists_fingerprint(&dir);
        assert_ne!(fp1, fp2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn css_rules_are_isolated_per_selector() {
        let css = css_rules([".ad-slot".to_owned(), "#player-ads".to_owned()]);
        assert_eq!(
            css,
            ".ad-slot{display:none!important}\n#player-ads{display:none!important}"
        );
    }

    #[test]
    fn youtube_response_sanitization_targets_only_api_and_watch_pages() {
        let _guard = ALLOWLIST_LOCK.lock().unwrap();
        state().lock().unwrap().allowed.clear();
        assert!(should_sanitize_youtube_response(
            "https://www.youtube.com/youtubei/v1/player?prettyPrint=false",
            "https://www.youtube.com/watch?v=123",
            "application/json"
        ));
        assert!(should_sanitize_youtube_response(
            "https://www.youtube.com/watch?v=123",
            "https://www.youtube.com/",
            "text/html"
        ));
        assert!(!should_sanitize_youtube_response(
            "https://rr1---sn-abc.googlevideo.com/videoplayback?id=123",
            "https://www.youtube.com/watch?v=123",
            "video/mp4"
        ));
        assert!(!should_sanitize_youtube_response(
            "https://www.youtube.com/youtubei/v1/player",
            "https://www.youtube.com/",
            "image/png"
        ));
        assert!(!should_sanitize_youtube_response(
            "https://example.com/youtubei/v1/player",
            "https://example.com/",
            "application/json"
        ));
    }
}
