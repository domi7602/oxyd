//! A private session gets its own CEF process, cache root and optional Tor child.
//! The parent owns cleanup even if the CEF process crashes.
use cef::*;
use std::env;
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

// Einmal vor CEF bestimmen, damit Webspeicher, Schlüsselbund und UI für
// denselben Start immer dasselbe Profil verwenden.
static PROFILE: OnceLock<Option<String>> = OnceLock::new();

pub fn init_profile(cmd: &CommandLine) {
    PROFILE.get_or_init(|| {
        if private() {
            return None;
        }
        if let Some(name) = env::var_os("OXYD_PROFILE") {
            let name = name.into_string().expect("Invalid OXYD_PROFILE");
            assert!(
                !name.is_empty()
                    && name.len() <= 64
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')),
                "Invalid OXYD_PROFILE"
            );
            return Some(name);
        }
        let automated = super::headless_requested(cmd)
            || env::var_os("OXYD_AGENT_PORT").is_some()
            || [
                "agent-port",
                "remote-debugging-port",
                "remote-debugging-pipe",
            ]
            .iter()
            .any(|s| cmd.has_switch(Some(&CefString::from(*s))) != 0);
        (!automated).then(|| "default".to_owned())
    });
}

pub fn profile() -> Option<&'static str> {
    PROFILE.get()?.as_deref()
}

pub fn root() -> Option<PathBuf> {
    env::var_os("OXYD_SESSION_DIR").map(PathBuf::from)
}
pub fn private() -> bool {
    root().is_some()
}
pub fn tor() -> bool {
    private() && env::var_os("OXYD_TOR_PORT").is_some()
}

pub(super) struct Session(PathBuf, Option<Child>, Option<std::thread::JoinHandle<()>>);
impl Session {
    pub(super) fn cef_path(&self) -> PathBuf {
        self.0.join("cef")
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        if let Some(child) = &mut self.1 {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(reader) = self.2.take() {
            let _ = reader.join();
        }
        // On a browser crash CEF helpers may still be flushing their cache.
        for delay in [100, 150, 300, 600] {
            std::thread::sleep(Duration::from_millis(delay));
            match fs::remove_dir_all(&self.0) {
                Ok(()) => continue,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return,
                Err(_) => {}
            }
        }
        if self.0.exists() {
            eprintln!(
                "Oxyd: Temporäres Profil konnte nicht entfernt werden: {}",
                self.0.display()
            );
        }
    }
}

fn tor_runtime() -> PathBuf {
    env::var_os("OXYD_TOR_RUNTIME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(".local/share/oxyd/runtime")
        })
}

fn tor_command(dir: &Path) -> Command {
    if dir.join("tor").is_file() {
        let mut cmd = Command::new(dir.join("tor"));
        cmd.env("LD_LIBRARY_PATH", dir);
        cmd
    } else {
        let mut cmd = Command::new("tor");
        cmd.env_remove("LD_LIBRARY_PATH");
        cmd
    }
}

fn write_status(path: &Path, text: &str) {
    let temp = path.with_extension("new");
    if fs::write(&temp, text).is_ok() {
        let _ = fs::rename(temp, path);
    }
}

fn start_tor(session: &mut Session) -> io::Result<u16> {
    let dir = &session.0;
    let config = dir.join("torrc");
    let runtime = tor_runtime();
    let transport = runtime.join("snowflake-client");
    let snowflake =
        transport.is_file() && env::var("OXYD_TOR_TRANSPORT").as_deref() != Ok("direct");
    let mut settings =
        String::from("SocksPort auto\nLog notice stdout\nSafeLogging 1\nClientOnly 1\n");
    if snowflake {
        let path = transport
            .to_str()
            .filter(|s| !s.contains(char::is_whitespace))
            .ok_or_else(|| io::Error::other("Ungültiger Snowflake-Pfad"))?;
        settings.push_str(&format!(
            "UseBridges 1\nClientTransportPlugin snowflake exec {path}\n"
        ));
        settings.push_str(include_str!("../../resources/snowflake.conf"));
    }
    fs::write(&config, settings)?;
    let mut child = tor_command(&runtime)
        .arg("-f")
        .arg(config)
        .arg("--DataDirectory")
        .arg(dir.join("tor"))
        .arg("--__OwningControllerProcess")
        .arg(std::process::id().to_string())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| io::Error::other(format!("Tor-Start: {e}")))?;
    let output = child.stdout.take().unwrap();
    let status = dir.join("status");
    let cli = env::var_os("OXYD_TOR_STATUS").map(PathBuf::from);
    session.1 = Some(child);
    let (tx, rx) = std::sync::mpsc::channel();
    session.2 = Some(std::thread::spawn(move || {
        let update = |text: &str| {
            let label = if snowflake {
                text.replacen("Tor ·", "Tor · Snowflake ·", 1)
            } else {
                text.to_owned()
            };
            let text = label.as_str();
            write_status(&status, text);
            if let Some(path) = &cli {
                write_status(path, text);
            }
        };
        update("Tor · Verbindungsaufbau");
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if let Some((_, addr)) =
                line.split_once("Opened Socks listener connection (ready) on 127.0.0.1:")
            {
                if let Ok(port) = addr.trim().parse::<u16>() {
                    let _ = tx.send(port);
                }
            }
            if let Some((_, progress)) = line.split_once("Bootstrapped ") {
                if let Some(percent) = progress
                    .split('%')
                    .next()
                    .and_then(|s| s.parse::<u8>().ok())
                {
                    if percent == 100 {
                        update("Tor · bereit (100%)");
                    } else {
                        update(&format!("Tor · Aufbau {percent}%"));
                    }
                }
            }
        }
        let _ = fs::write(status.with_extension("closed"), []);
        update("Tor · getrennt – gesperrt");
    }));
    rx.recv_timeout(Duration::from_secs(8))
        .map_err(|_| io::Error::other("Kein Tor-SOCKS-Port verfügbar"))
}

pub fn supervise() -> io::Result<Option<i32>> {
    let args: Vec<_> = env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if args.iter().any(|a| a.starts_with("--type=")) {
        return Ok(None);
    }
    let use_tor = args.iter().any(|a| a == "--tor");
    if !use_tor && !args.iter().any(|a| a == "--private") {
        return Ok(None);
    }
    let mut session = temporary()?;
    let mut cmd = Command::new(env::current_exe()?);
    cmd.env_remove("OXYD_PROFILE")
        .env_remove("OXYD_TOR_PORT")
        .env_remove("OXYD_TOR_STATUS")
        .env("OXYD_SESSION_DIR", &session.0)
        .env("XDG_CACHE_HOME", session.0.join("cache"))
        .env("XDG_CONFIG_HOME", session.0.join("config"));
    for arg in args {
        if arg == "--private" || arg == "--tor" {
            continue;
        }
        if let Some(url) = super::positional_url(&arg) {
            cmd.arg(url);
            continue;
        }
        if ![
            "--url=",
            "--initial-show-state=",
            "--agent-port=",
            "--ozone-platform=",
        ]
        .iter()
        .any(|prefix| arg.starts_with(prefix))
            && arg != "--headless"
        {
            return Err(io::Error::other(
                "Unzulässige Startoption für private Sitzung",
            ));
        }
        cmd.arg(arg);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let parent = std::process::id();
        // Keep a forced supervisor shutdown from orphaning the CEF process.
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() as u32 != parent {
                    return Err(io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
    }
    if use_tor {
        cmd.env("TZ", "UTC");
        cmd.env("OXYD_TOR_PORT", start_tor(&mut session)?.to_string());
    }
    Ok(Some(cmd.status()?.code().unwrap_or(1)))
}

pub(super) fn temporary() -> io::Result<Session> {
    let base = env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(env::temp_dir);
    let dir = base.join(format!(
        "oxyd-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&dir)?;
    Ok(Session(dir, None, None))
}

pub fn restrict_webrtc() -> bool {
    // Chromium locks the preference when the command-line policy is active.
    let context = request_context_get_global_context().expect("CEF context");
    let key = CefString::from("webrtc.ip_handling_policy");
    context
        .preference(Some(&key))
        .is_some_and(|v| CefString::from(&v.string()).to_string() == "disable_non_proxied_udp")
}

fn extensions_disabled(headless: bool, private: bool) -> bool {
    // Headless hat kein Desktop und lädt sonst systemweite Desktop-Erweiterungen
    // wie den Plasma-Browser-Helfer, der ohne Wayland/X11 sofort abstürzt.
    headless || private
}

pub fn configure(cl: &CommandLine) {
    let flag = |name: &str| cl.append_switch(Some(&CefString::from(name)));
    let value = |name: &str, v: &str| {
        cl.append_switch_with_value(Some(&CefString::from(name)), Some(&CefString::from(v)))
    };
    #[cfg(target_os = "linux")]
    if profile().is_some() && !super::headless_requested(cl) {
        value("password-store", "gnome-libsecret");
    }
    if extensions_disabled(super::headless_requested(cl), private()) {
        flag("disable-extensions");
    }
    // Trim unused Chrome-only background services in every session to keep
    // RAM and CPU low on weaker hardware, while leaving Widevine DRM
    // (component updater), hardware acceleration, and extensions intact.
    for name in [
        "disable-sync",
        "disable-domain-reliability",
        "disable-breakpad",
        "disable-client-side-phishing-detection",
    ] {
        flag(name);
    }
    if !super::headless_requested(cl) {
        value(
            "disable-features",
            "OptimizationHints,OptimizationGuideModelDownloading,MediaRouter,InterestFeedContentSuggestions,Translate",
        );
    }
    if private() {
        for name in ["disable-background-networking", "no-first-run"] {
            flag(name);
        }
    }
    if tor() {
        let port = env::var("OXYD_TOR_PORT")
            .unwrap()
            .parse::<u16>()
            .expect("Tor port");
        value("proxy-server", &format!("socks5://127.0.0.1:{port}"));
        value("proxy-bypass-list", "<-loopback>");
        value("host-resolver-rules", "MAP * ~NOTFOUND, EXCLUDE 127.0.0.1");
        value("webrtc-ip-handling-policy", "disable_non_proxied_udp");
        for name in [
            "disable-webgl",
            "disable-webgl2",
            "disable-reading-from-canvas",
            "disable-quic",
            "disable-dns-prefetch",
            "disable-component-update",
            "disable-domain-reliability",
        ] {
            flag(name);
        }
    } else {
        value(
            "host-resolver-rules",
            "MAP *.onion ~NOTFOUND, MAP *.onion. ~NOTFOUND",
        );
    }
}

pub fn status() -> String {
    if tor() {
        root()
            .and_then(|path| fs::read_to_string(path.join("status")).ok())
            .unwrap_or_else(|| "Tor · Aufbau".to_string())
    } else {
        "Privat".into()
    }
}

pub fn open(use_tor: bool, url: Option<&str>) {
    let target = url.map(str::to_owned);
    std::thread::spawn(move || {
        if target.is_some() {
            let ok = Command::new("zenity")
                .env_remove("LD_LIBRARY_PATH")
                .args([
                    "--question",
                    "--title=Oxyd",
                    "--text=Diese Adresse benötigt Tor. In einem privaten Tor-Fenster öffnen?",
                    "--ok-label=Tor öffnen",
                    "--cancel-label=Abbrechen",
                ])
                .status();
            if !ok.is_ok_and(|s| s.success()) {
                return;
            }
        }
        let Ok(exe) = env::current_exe() else { return };
        let mut cmd = Command::new(exe);
        cmd.arg(if use_tor { "--tor" } else { "--private" })
            .env_remove("OXYD_AGENT_PORT")
            .env_remove("OXYD_SESSION_DIR")
            .env_remove("OXYD_TOR_PORT");
        if let Some(url) = target {
            cmd.arg(format!("--url={url}"));
        }
        if !cmd.status().is_ok_and(|s| s.success()) {
            let _ = Command::new("zenity")
                .env_remove("LD_LIBRARY_PATH")
                .args(["--error", "--title=Oxyd", "--text=Private Sitzung konnte nicht gestartet werden. Tor-Installation prüfen."])
                .status();
        }
    });
}

pub fn onion(url: &str) -> bool {
    let url = url.strip_prefix("view-source:").unwrap_or(url);
    url::Url::parse(url).ok().is_some_and(|parsed| {
        parsed
            .host_str()
            .is_some_and(|host| host.trim_end_matches('.').ends_with(".onion"))
    })
}

// Tor authenticates onion services. Preserve an explicit HTTP scheme for this
// exact host, without changing Chromium's HTTPS upgrades for the public web.
fn allow_onion_http(url: &str) {
    let Ok(parsed) = url::Url::parse(url) else {
        return;
    };
    let Some(host) = parsed.host_str().filter(|h| h.ends_with(".onion")) else {
        return;
    };
    let Some(context) = request_context_get_global_context() else {
        return;
    };
    let Some(mut dict) = dictionary_value_create() else {
        return;
    };
    let Some(mut setting) = value_create() else {
        return;
    };
    // Chromium base::TimeToValue: decimal microseconds since 1601.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let expiry = ((now.as_secs() + 11_644_473_600 + 300) * 1_000_000).to_string();
    dict.set_string(
        Some(&CefString::from("decision_expiration_time")),
        Some(&CefString::from(expiry.as_str())),
    );
    setting.set_dictionary(Some(&mut dict));
    let origin = CefString::from(format!("https://{host}/").as_str());
    context.set_website_setting(
        Some(&origin),
        None,
        ContentSettingTypes::HTTP_ALLOWED,
        Some(&mut setting),
    );
}

fn blocked(url: &str) -> bool {
    if private() && (url.starts_with("chrome:") || url.starts_with("chrome-extension:")) {
        return true;
    }
    if tor() {
        return url.starts_with("file:")
            || ((url.starts_with("http") || url.starts_with("ws"))
                && root().is_none_or(|dir| !dir.is_dir() || dir.join("status.closed").exists()));
    }
    onion(url)
}

wrap_request_handler! {
    pub struct NetworkPolicy;
    impl RequestHandler {
        fn on_before_browse(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>,
            request: Option<&mut Request>, gesture: i32, _redirect: i32) -> i32 {
            let Some(request) = request else { return 0 };
            let url = CefString::from(&request.url()).to_string();
            if let Some(action) = url.strip_prefix("oxyd-ui:") {
                if gesture != 0 && _redirect == 0 && let (Some(browser), Some(frame)) = (browser, frame) {
                    super::chrome::pages::request(browser, frame, action);
                }
                return 1;
            }
            if tor() && url.starts_with("http://") {allow_onion_http(&url);}
            if !blocked(&url) {
                // Subresources can reach the IO thread before OnLoadStart.
                if let Some(browser) = browser && frame.is_some_and(|f| f.is_main() != 0) {
                    super::adblock::reset_page(browser.identifier());
                    super::adblock::prepare_document(Some(browser), &url);
                }
                return 0;
            }
            if !tor() && onion(&url) && gesture != 0 && frame.is_some_and(|f| f.is_main() != 0)
                && !super::headless_active() {
                open(true,Some(&url));
            }
            1
        }
        fn on_open_urlfrom_tab(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            target_url: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            user_gesture: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            if user_gesture == 0 || super::headless_active() {
                return 0;
            }
            let Some(target_url) = target_url else { return 0 };
            let url = target_url.to_string();
            if !matches!(url.split_once(':'), Some(("http" | "https" | "file", _))) {
                return 0;
            }
            if !tor() && onion(&url) {
                open(true, Some(&url));
                return 1;
            }
            if blocked(&url) {
                return 1;
            }
            let Some(browser) = browser else { return 0 };
            match target_disposition {
                WindowOpenDisposition::NEW_BACKGROUND_TAB => {
                    super::chrome::for_browser(browser.identifier(), || {
                        super::chrome::open_background_tab(&url)
                    }) as i32
                }
                WindowOpenDisposition::NEW_FOREGROUND_TAB => {
                    super::chrome::for_browser(browser.identifier(), || {
                        super::chrome::new_tab(&url);
                        true
                    }) as i32
                }
                WindowOpenDisposition::NEW_WINDOW => {
                    if !private()
                        && let Some(host) = browser.host()
                    {
                        let _ = super::simple_app::window_with_tabs(&host, url, Vec::new());
                        return 1;
                    }
                    0
                }
                _ => 0,
            }
        }
        fn resource_request_handler(&self,browser:Option<&mut Browser>,frame:Option<&mut Frame>,
            request:Option<&mut Request>,_navigation:i32,_download:i32,initiator:Option<&CefString>,
            _disable:Option<&mut i32>) -> Option<ResourceRequestHandler> {
            let request=request?;
            let url=CefString::from(&request.url()).to_string();
            if blocked(&url) {return Some(Reject::new());}
            if !super::adblock::enabled() {return None;}
            let kind=super::adblock::resource_type(request.resource_type());
            let method=CefString::from(&request.method()).to_string();
            let frame_url=frame.map(|f|CefString::from(&f.url()).to_string()).unwrap_or_default();
            let source=if frame_url.starts_with("http") {frame_url}
                else {initiator.map(|i|i.to_string()).unwrap_or_default()};
            let sanitize_yt = super::adblock::should_sanitize_youtube_response(&url, &source, "");
            match super::adblock::check_request(&url, &source, kind, &method) {
                super::adblock::Decision::Block => {
                    if let Some(browser) = browser {
                        super::adblock::record_block(browser.identifier(), &url);
                    }
                    Some(Reject::new())
                }
                super::adblock::Decision::Redirect(data_url) => {
                    if let Some(browser) = browser {
                        super::adblock::record_block(browser.identifier(), &url);
                    }
                    if let Some((mime, body)) = super::adblock::parse_data_url(&data_url) {
                        Some(RedirectRequest::new(mime, body))
                    } else {
                        Some(Reject::new())
                    }
                }
                super::adblock::Decision::Rewrite(new_url) => {
                    Some(RewriteAndFilter::new(Some(new_url), source, sanitize_yt))
                }
                super::adblock::Decision::Allow => {
                    if sanitize_yt {
                        Some(RewriteAndFilter::new(None, source, true))
                    } else {
                        None
                    }
                }
            }
        }
    }
}

wrap_resource_request_handler! {
    struct Reject;
    impl ResourceRequestHandler {
        fn on_before_resource_load(&self,_browser:Option<&mut Browser>,_frame:Option<&mut Frame>,
            _request:Option<&mut Request>,_callback:Option<&mut Callback>)->ReturnValue {
            ReturnValue::CANCEL
        }
    }
}

wrap_resource_request_handler! {
    struct RedirectRequest {
        mime: String,
        body: Vec<u8>,
    }
    impl ResourceRequestHandler {
        fn resource_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            Some(RedirectResource::new(
                self.mime.clone(),
                self.body.clone(),
                std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            ))
        }
    }
}

wrap_resource_handler! {
    struct RedirectResource {
        mime: String,
        body: Vec<u8>,
        offset: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    impl ResourceHandler {
        fn open(
            &self,
            _request: Option<&mut Request>,
            handle_request: Option<&mut ::std::os::raw::c_int>,
            _callback: Option<&mut Callback>,
        ) -> ::std::os::raw::c_int {
            if let Some(handle) = handle_request {
                *handle = 1;
            }
            1
        }

        fn response_headers(
            &self,
            response: Option<&mut Response>,
            response_length: Option<&mut i64>,
            _redirect_url: Option<&mut CefString>,
        ) {
            if let Some(response) = response {
                response.set_status(200);
                response.set_status_text(Some(&CefString::from("OK")));
                response.set_mime_type(Some(&CefString::from(self.mime.as_str())));
                response.set_header_by_name(
                    Some(&CefString::from("Access-Control-Allow-Origin")),
                    Some(&CefString::from("*")),
                    1,
                );
                response.set_header_by_name(
                    Some(&CefString::from("Cache-Control")),
                    Some(&CefString::from("no-store")),
                    1,
                );
            }
            if let Some(len) = response_length {
                *len = self.body.len() as i64;
            }
        }

        fn read(
            &self,
            data_out: *mut u8,
            bytes_to_read: ::std::os::raw::c_int,
            bytes_read: Option<&mut ::std::os::raw::c_int>,
            _callback: Option<&mut ResourceReadCallback>,
        ) -> ::std::os::raw::c_int {
            let pos = self.offset.load(std::sync::atomic::Ordering::Relaxed);
            if pos >= self.body.len() || bytes_to_read <= 0 || data_out.is_null() {
                if let Some(out) = bytes_read {
                    *out = 0;
                }
                return 0;
            }
            let avail = self.body.len() - pos;
            let n = avail.min(bytes_to_read as usize);
            unsafe {
                std::ptr::copy_nonoverlapping(self.body.as_ptr().add(pos), data_out, n);
            }
            self.offset
                .store(pos + n, std::sync::atomic::Ordering::Relaxed);
            if let Some(out) = bytes_read {
                *out = n as ::std::os::raw::c_int;
            }
            1
        }
    }
}

wrap_resource_request_handler! {
    struct RewriteAndFilter {
        rewrite_url: Option<String>,
        source: String,
        sanitize_yt: bool,
    }
    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            if let (Some(new_url), Some(request)) = (&self.rewrite_url, request) {
                request.set_url(Some(&CefString::from(new_url.as_str())));
            }
            ReturnValue::CONTINUE
        }

        fn resource_response_filter(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            response: Option<&mut Response>,
        ) -> Option<ResponseFilter> {
            if !self.sanitize_yt {
                return None;
            }
            let url = request
                .map(|r| CefString::from(&r.url()).to_string())
                .unwrap_or_default();
            let mime = response
                .map(|r| CefString::from(&r.mime_type()).to_string())
                .unwrap_or_default();
            if !super::adblock::should_sanitize_youtube_response(&url, &self.source, &mime) {
                return None;
            }
            Some(YoutubeResponseFilter::new(std::sync::Arc::new(
                std::sync::Mutex::new(super::adblock::YoutubeStreamSanitizer::new()),
            )))
        }
    }
}

wrap_response_filter! {
    struct YoutubeResponseFilter {
        sanitizer: std::sync::Arc<std::sync::Mutex<super::adblock::YoutubeStreamSanitizer>>,
    }
    impl ResponseFilter {
        fn init_filter(&self) -> ::std::os::raw::c_int {
            1
        }

        fn filter(
            &self,
            data_in: Option<&mut Vec<u8>>,
            data_in_read: Option<&mut usize>,
            data_out: Option<&mut Vec<u8>>,
            data_out_written: Option<&mut usize>,
        ) -> ResponseFilterStatus {
            let Some(out) = data_out else {
                return ResponseFilterStatus::DONE;
            };
            let mut sanitizer = self
                .sanitizer
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let (read, written, done) =
                sanitizer.process(data_in.as_deref().map(|v| v.as_slice()), out.as_mut_slice());
            if let Some(in_read) = data_in_read {
                *in_read = read;
            }
            if let Some(out_written) = data_out_written {
                *out_written = written;
            }
            if done {
                ResponseFilterStatus::DONE
            } else {
                ResponseFilterStatus::NEED_MORE_DATA
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::extensions_disabled;

    #[test]
    fn headless_and_private_sessions_disable_extensions() {
        assert!(extensions_disabled(true, false));
        assert!(extensions_disabled(false, true));
        assert!(extensions_disabled(true, true));
    }

    #[test]
    fn desktop_sessions_keep_extensions_enabled() {
        assert!(!extensions_disabled(false, false));
    }
}
