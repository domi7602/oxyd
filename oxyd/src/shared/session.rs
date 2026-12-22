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
            || env::var_os("OXYD_AGENT_SOCKET").is_some()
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
        .unwrap_or_else(|| super::data_dir().unwrap_or_default().join("runtime"))
}

fn tor_command(dir: &Path) -> Command {
    let bin = if cfg!(windows) { "tor.exe" } else { "tor" };
    let bundled = dir.join(bin);
    let has_bundled = bundled.is_file();
    let mut cmd = if has_bundled {
        super::command(bundled)
    } else {
        super::command(bin)
    };
    #[cfg(not(target_os = "windows"))]
    if has_bundled {
        cmd.env("LD_LIBRARY_PATH", dir);
    } else {
        cmd.env_remove("LD_LIBRARY_PATH");
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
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
    let control_port_file = dir.join("control_port");
    let cookie_file = dir.join("control_auth_cookie");
    let status = dir.join("status");
    let cli = env::var_os("OXYD_TOR_STATUS").map(PathBuf::from);
    let runtime = tor_runtime();
    let write_both = |text: &str| {
        write_status(&status, text);
        if let Some(path) = &cli {
            write_status(path, text);
        }
    };
    super::tor::ensure_runtime(&runtime, &write_both)?;
    let transport =
        super::tor::resolve_transport(&runtime, env::var("OXYD_TOR_TRANSPORT").ok().as_deref())?;
    #[cfg(unix)]
    let transport_label = transport.label;
    let status_prefix = transport.status_prefix;
    let mut settings = format!(
        "SocksPort auto\nControlPort auto\nControlPortWriteToFile {}\nCookieAuthentication 1\nCookieAuthFile {}\nLog notice stdout\nSafeLogging 1\nClientOnly 1\n",
        control_port_file.display(),
        cookie_file.display(),
    );
    settings.push_str(&transport.torrc_snippet);
    fs::write(&config, settings)?;
    if let Some(path) = &cli {
        let _ = fs::write(path.with_extension("session"), dir.display().to_string());
    }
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
    #[cfg(unix)]
    super::tor::spawn_control_server(
        dir.clone(),
        control_port_file,
        cookie_file,
        transport_label.to_owned(),
    );
    let output = child.stdout.take().unwrap();
    session.1 = Some(child);
    let (tx, rx) = std::sync::mpsc::channel();
    session.2 = Some(std::thread::spawn(move || {
        let update = |text: &str| {
            let label = if let Some(prefix) = status_prefix {
                text.replacen("Tor ·", prefix, 1)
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
        let log_path = status.with_file_name("tor.log");
        let mut recent_logs = std::collections::VecDeque::<String>::with_capacity(80);
        let mut last_flush = std::time::Instant::now();
        let mut dirty = false;
        let flush_logs = |logs: &std::collections::VecDeque<String>| {
            let joined = logs.iter().cloned().collect::<Vec<_>>().join("\n");
            write_status(&log_path, &joined);
        };
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if recent_logs.len() == 80 {
                recent_logs.pop_front();
            }
            recent_logs.push_back(line.clone());
            dirty = true;
            let important = line.contains("Opened Socks listener connection (ready)")
                || line.contains("Bootstrapped ");
            if important || last_flush.elapsed() >= Duration::from_millis(250) {
                flush_logs(&recent_logs);
                last_flush = std::time::Instant::now();
                dirty = false;
            }
            if let Some((_, addr)) =
                line.split_once("Opened Socks listener connection (ready) on 127.0.0.1:")
                && let Ok(port) = addr.trim().parse::<u16>()
            {
                let _ = tx.send(port);
            }
            if let Some((_, progress)) = line.split_once("Bootstrapped ")
                && let Some(percent) = progress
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
        if dirty {
            flush_logs(&recent_logs);
        }
        let _ = fs::write(status.with_extension("closed"), []);
        update("Tor · getrennt – gesperrt");
    }));
    rx.recv_timeout(Duration::from_secs(8))
        .map_err(|_| io::Error::other("Kein Tor-SOCKS-Port verfügbar"))
}

#[cfg(unix)]
pub fn tor_newnym() -> io::Result<()> {
    let dir = root().ok_or_else(|| io::Error::other("Keine Tor-Sitzung aktiv"))?;
    let resp = super::tor::send_control(&dir, "newnym")?;
    if resp == "ok" {
        Ok(())
    } else {
        Err(io::Error::other(resp))
    }
}

#[cfg(unix)]
pub fn tor_info() -> io::Result<String> {
    let dir = root().ok_or_else(|| io::Error::other("Keine Tor-Sitzung aktiv"))?;
    super::tor::send_control(&dir, "info")
}

pub fn tor_log() -> String {
    root()
        .and_then(|dir| fs::read_to_string(dir.join("tor.log")).ok())
        .unwrap_or_default()
}

fn resolve_executable_path(exe: PathBuf) -> PathBuf {
    #[cfg(target_os = "linux")]
    if let Some(raw) = exe.to_str()
        && let Some(stripped) = raw.strip_suffix(" (deleted)")
    {
        let candidate = PathBuf::from(stripped);
        if candidate.is_file() {
            return candidate;
        }
        let launcher = PathBuf::from("/usr/bin/oxyd");
        if launcher.is_file() {
            return launcher;
        }
    }
    exe
}

fn current_executable() -> io::Result<PathBuf> {
    env::current_exe().map(resolve_executable_path)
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
    let mut cmd = super::command(current_executable()?);
    if env::var_os("OXYD_THEME").is_none() {
        cmd.env("OXYD_THEME", super::theme::mode().class());
    }
    cmd.env_remove("OXYD_PROFILE")
        .env_remove("OXYD_TOR_PORT")
        .env_remove("OXYD_TOR_STATUS")
        .env("OXYD_SESSION_DIR", &session.0);
    #[cfg(not(target_os = "windows"))]
    cmd.env("XDG_CACHE_HOME", session.0.join("cache"))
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
    #[cfg_attr(not(unix), allow(unused_mut))]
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
        // GlicActorUi (Chromiums KI-Actor-Overlay) installiert in CEF-
        // Chrome-Style-Fenstern einen Contents-Controller, der beim Anhaengen
        // der WebContents in einen Null-TabInterface-Deref laeuft. Chrome-
        // Style-Fenster legt CEF als TYPE_POPUP an; Oxyd nutzt die Actor-UI
        // nicht. Ohne dieses Flag stuerzen Verlauf/Downloads (Strg+H/Strg+J)
        // im libcef ab.
        value(
            "disable-features",
            "OptimizationHints,OptimizationGuideModelDownloading,MediaRouter,InterestFeedContentSuggestions,Translate,GlicActorUi",
        );
    }
    if private() {
        for name in ["disable-background-networking", "no-first-run"] {
            flag(name);
        }
    }
    if tor() {
        let Some(port) = env::var("OXYD_TOR_PORT")
            .ok()
            .and_then(|value| value.parse::<u16>().ok())
        else {
            eprintln!("Oxyd: OXYD_TOR_PORT fehlt oder ist ungueltig");
            std::process::exit(1);
        };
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
        if use_tor
            && target.as_deref().is_some_and(onion)
            && !crate::shared::dialog::confirm(
                "Oxyd",
                "Diese Adresse benötigt Tor. In einem privaten Tor-Fenster öffnen?",
                "Tor öffnen",
                "Abbrechen",
            )
        {
            return;
        }
        let exe = match current_executable() {
            Ok(exe) => exe,
            Err(error) => {
                crate::shared::dialog::alert_error(
                    "Oxyd",
                    &format!("Private Sitzung konnte nicht gestartet werden: {error}"),
                );
                return;
            }
        };
        let mut cmd = super::command(exe);
        cmd.arg(if use_tor { "--tor" } else { "--private" })
            .env_remove("OXYD_AGENT_PORT")
            .env_remove("OXYD_AGENT_SOCKET")
            .env_remove("OXYD_SESSION_DIR")
            .env_remove("OXYD_TOR_PORT")
            .env_remove("OXYD_TOR_STATUS");
        if let Some(url) = target {
            cmd.arg(format!("--url={url}"));
        }
        match cmd.status() {
            Ok(status) if status.success() => {}
            Ok(status) => {
                let message = if use_tor {
                    format!(
                        "Tor-Sitzung konnte nicht gestartet werden (Status {status}). Tor-Installation prüfen."
                    )
                } else {
                    format!("Private Sitzung konnte nicht gestartet werden (Status {status}).")
                };
                crate::shared::dialog::alert_error("Oxyd", &message);
            }
            Err(error) => {
                crate::shared::dialog::alert_error(
                    "Oxyd",
                    &format!("Private Sitzung konnte nicht gestartet werden: {error}"),
                );
            }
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

fn has_scheme(url: &str, expected: &str) -> bool {
    url.split_once(':')
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case(expected))
}

/// Scheme-Prüfung inklusive der verschlüsselten Varianten: Die Trenn-Sperre
/// nach dem Tod des Tor-Prozesses muss auch https- und wss-Anfragen
/// erfassen. Der dynamische SOCKS-Port wird sonst frei und kann von einem
/// anderen lokalen Prozess übernommen werden -- der scheinbare Tor-Verkehr
/// liefe dann durch den Angreifer.
fn has_scheme_family(url: &str, base: &str) -> bool {
    let Some((scheme, _)) = url.split_once(':') else {
        return false;
    };
    match scheme.to_ascii_lowercase().as_str() {
        "https" if base == "http" => true,
        "wss" if base == "ws" => true,
        other => other.eq_ignore_ascii_case(base),
    }
}

pub(crate) fn blocked(url: &str) -> bool {
    if private() && (has_scheme(url, "chrome") || has_scheme(url, "chrome-extension")) {
        return true;
    }
    if tor() {
        return has_scheme(url, "file")
            || ((has_scheme_family(url, "http") || has_scheme_family(url, "ws"))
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
            if let Some(browser) = browser.as_deref()
                && frame.as_ref().is_some_and(|frame| frame.is_main() != 0)
            {
                super::chrome::editor::begin_navigation(browser);
            }
            if tor() && url.starts_with("http://") {allow_onion_http(&url);}
            if !blocked(&url) {
                if super::chrome::editor::should_intercept(&url) {
                    if frame.as_deref().is_some_and(|frame| frame.is_main() == 0) {
                        return 0;
                    }
                    if let Some(browser) = browser {
                        if !super::chrome::editor::confirm_navigation(browser, &url) {
                            return 1;
                        }
                        super::chrome::editor::intercept(browser, &url);
                    }
                    return 1;
                }
                if let Some(browser) = browser.as_deref()
                    && frame.as_deref().is_some_and(|frame| frame.is_main() != 0)
                    && !super::chrome::editor::confirm_navigation(browser, &url)
                {
                    return 1;
                }
                // Subresources can reach the IO thread before OnLoadStart.
                if let Some(browser) = browser.as_deref()
                    && frame.as_ref().is_some_and(|frame| frame.is_main() != 0)
                {
                    super::adblock::reset_page(browser.identifier());
                    let mut browser = browser.clone();
                    super::adblock::prepare_document(Some(&mut browser), &url);
                }
                super::chrome::editor::on_before_browse(browser, frame);
                return 0;
            }
            if !tor() && onion(&url) && gesture != 0 && frame.is_some_and(|f| f.is_main() != 0)
                && !super::headless_active() {
                open(true,Some(&url));
            }
            if let Some(browser) = browser.as_deref() {
                super::chrome::editor::navigation_cancelled(browser.identifier());
            }
            1
        }
        fn on_render_process_terminated(
            &self,
            browser: Option<&mut Browser>,
            _status: TerminationStatus,
            _error_code: i32,
            _error_string: Option<&CefString>,
        ) {
            super::chrome::editor::on_render_process_terminated(browser);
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
    use super::{extensions_disabled, has_scheme, has_scheme_family};

    #[test]
    fn url_schemes_are_case_insensitive() {
        assert!(has_scheme("FILE:///tmp/Notiz.md", "file"));
        assert!(has_scheme("Chrome://history", "chrome"));
        assert!(has_scheme("HTTP://example.com", "http"));
        assert!(!has_scheme("https://example.com", "file"));
    }

    #[test]
    fn tor_lockdown_covers_secure_scheme_families() {
        // Nach dem Tod des Tor-Prozesses müssen auch verschlüsselte Schemata
        // gesperrt sein (Rebinding des freien SOCKS-Ports).
        assert!(has_scheme_family("http://example.onion/", "http"));
        assert!(has_scheme_family("https://example.onion/", "http"));
        assert!(has_scheme_family("HTTPS://example.com/", "http"));
        assert!(has_scheme_family("ws://example.onion/", "ws"));
        assert!(has_scheme_family("wss://example.onion/", "ws"));
        assert!(has_scheme_family("WSS://example.com/", "ws"));
        assert!(!has_scheme_family("file:///etc/passwd", "http"));
        assert!(!has_scheme_family("ftp://example.com/", "http"));
        // Exakte Schemata bleiben exakt.
        assert!(has_scheme_family("file:///tmp/x", "file"));
        assert!(!has_scheme_family("filet://x", "file"));
    }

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
