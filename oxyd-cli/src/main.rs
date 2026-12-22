//! oxyd-cli -- CDP-Kommandozeile fuer den oxyd-Browser.
//!
//! Der Browser stellt den DevTools-Endpunkt auf Unix als privaten 0600-Socket
//! bereit (auf anderen Systemen weiterhin als Loopback-Port). Dieses Tool kapselt
//! die DevTools-Protokoll-Websocket-Verbindung in einfache Shell-Befehle: Tabs
//! oeffnen, navigieren, lesen, klicken, tippen, Screenshots. Damit kann ein Agent
//! den Browser ohne zusaetzliche Browser-Use-Werkzeuge bedienen.

use std::collections::HashSet;
use std::io::{Read, Write};
#[cfg(not(unix))]
use std::net::{TcpStream, ToSocketAddrs};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Value, json};
use tungstenite::Message;
#[cfg(not(unix))]
use tungstenite::stream::MaybeTlsStream;

mod evidence;
mod results;
mod web;

static INSTANCE_PORT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
static JSON_ERRORS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
const DEFAULT_PORT: u16 = 9222;
#[cfg(not(target_os = "windows"))]
const DEFAULT_DISPLAY: &str = ":99";
const DEFAULT_SCREEN: &str = "1280x800x24";
const LOAD_TIMEOUT: Duration = Duration::from_secs(30);
const READ_POLL: Duration = Duration::from_millis(500);

#[cfg(unix)]
type CdpSocket = UnixStream;
#[cfg(not(unix))]
type CdpSocket = MaybeTlsStream<TcpStream>;

#[cfg(unix)]
fn cdp_socket_path(port: u16) -> PathBuf {
    if let Some(path) = std::env::var_os("OXYD_AGENT_SOCKET").filter(|value| !value.is_empty()) {
        return PathBuf::from(path);
    }
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join(".cache"))
                .unwrap_or_else(std::env::temp_dir)
        });
    base.join("oxyd").join(format!("cdp-{port}.sock"))
}

#[cfg(unix)]
fn cdp_endpoint(port: u16) -> String {
    format!("unix:{}", cdp_socket_path(port).display())
}

#[cfg(not(unix))]
fn cdp_endpoint(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

fn main() {
    if let Err(err) = run() {
        if JSON_ERRORS.get().copied().unwrap_or(false) {
            eprintln!(
                "{}",
                json!({"error": {"code": error_code(&err), "message": err}})
            );
        } else {
            eprintln!("oxyd-cli: {err}");
        }
        std::process::exit(1);
    }
}

fn error_code(message: &str) -> &'static str {
    let lower = message.to_ascii_lowercase();
    for code in [
        "selector_not_found",
        "not_found",
        "no_content",
        "no_results",
        "ambiguous",
        "invalid_argument",
        "timeout",
        "navigation_error",
        "cdp_error",
    ] {
        if lower.contains(code) {
            return code;
        }
    }
    if lower.contains("zeitlimit") || lower.contains("timeout") {
        return "timeout";
    }
    if lower.contains("mehrdeutig") {
        return "ambiguous";
    }
    if lower.contains("nicht gefunden") || lower.contains("kein tab") {
        return "not_found";
    }
    if lower.contains("ungültig") || lower.contains("ungueltig") || lower.contains("nutzung") {
        return "invalid_argument";
    }
    if lower.contains("cdp") {
        return "cdp_error";
    }
    "error"
}

fn run() -> Result<(), String> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let json_errors = take_flag(&mut args, "--json-errors");
    let _ = JSON_ERRORS.set(json_errors);

    // Globale Flags duerfen vor oder nach dem Befehl stehen.
    let mut port = std::env::var("OXYD_AGENT_PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(DEFAULT_PORT);
    if let Some(v) = take_opt(&mut args, "--port")? {
        port = v.parse().map_err(|_| format!("ungueltiger Port: {v}"))?;
    }
    if port == 0 {
        return Err("Port 0 ist ungültig".into());
    }
    let _ = INSTANCE_PORT.set(port);
    let page = take_opt(&mut args, "--page")?;

    let Some(cmd) = (!args.is_empty()).then(|| args.remove(0)) else {
        print_help();
        return Ok(());
    };

    match cmd.as_str() {
        "up" => cmd_up(args, port),
        "tor" if args == ["status"] => {
            if !cdp_ready(port)
                || !read_pid(&daemon_dir().join("browser.pid")).is_some_and(process_alive)
            {
                return Err(format!("Kein laufender Daemon auf Port {port}"));
            }
            println!(
                "{}",
                std::fs::read_to_string(daemon_dir().join("tor-status"))
                    .map_err(|_| "Keine Tor-Sitzung auf diesem Port")?
            );
            Ok(())
        }
        "tor" if args == ["newnym"] || args == ["info"] => {
            if !cdp_ready(port)
                || !read_pid(&daemon_dir().join("browser.pid")).is_some_and(process_alive)
            {
                return Err(format!("Kein laufender Daemon auf Port {port}"));
            }
            #[cfg(unix)]
            {
                use std::io::{Read, Write};
                use std::os::unix::net::UnixStream;
                let session_dir =
                    std::fs::read_to_string(daemon_dir().join("tor-status.session"))
                        .map_err(|_| "Keine Tor-Control-Sitzung auf diesem Port")?;
                let sock = PathBuf::from(session_dir.trim()).join("tor-control.sock");
                let mut stream = UnixStream::connect(&sock)
                    .map_err(|e| format!("Tor-Control-Socket nicht erreichbar: {e}"))?;
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                stream
                    .write_all(format!("{}\n", args[0]).as_bytes())
                    .map_err(|e| format!("Tor-Control-Fehler: {e}"))?;
                let mut resp = String::new();
                stream
                    .read_to_string(&mut resp)
                    .map_err(|e| format!("Tor-Control-Antwort fehlt: {e}"))?;
                let resp = resp.trim_end();
                if args[0] == "newnym" && resp != "ok" {
                    return Err(resp.to_owned());
                }
                println!("{resp}");
                Ok(())
            }
            #[cfg(not(unix))]
            {
                Err("Tor-Control wird aktuell nur unter Unix unterstützt".into())
            }
        }
        "down" => {
            no_positional(&args, "down")?;
            cmd_down(port)
        }
        "status" => {
            no_positional(&args, "status")?;
            cmd_status(port)
        }
        "list" => {
            no_positional(&args, "list")?;
            cmd_list(port)
        }
        "new" => cmd_new(args, port),
        "goto" => cmd_goto(args, port, page),
        "read" => cmd_read(args, port, page),
        "html" => cmd_html(args, port, page),
        "shot" => cmd_shot(args, port, page),
        "type" => cmd_type(args, port, page),
        "snapshot" | "wait" | "fill" | "click" | "extract" => web::run(&cmd, args, port, page),
        "evidence" => evidence::run(args, port, page),
        "results" => results::run(args, port, page),
        "eval" => cmd_eval(args, port, page),
        "close" => {
            no_positional(&args, "close")?;
            cmd_close(port, page)
        }
        "help" | "--help" | "-h" => {
            print_help();
            Ok(())
        }
        other => Err(format!("unbekannter Befehl: {other} (oxyd-cli help)")),
    }
}

// ---------------------------------------------------------------------------
// Argument-Helfer
// ---------------------------------------------------------------------------

/// Nimmt "--name wert" oder "--name=wert" aus den Argumenten.
fn take_opt(args: &mut Vec<String>, name: &str) -> Result<Option<String>, String> {
    let prefix = format!("{name}=");
    let mut found = None;
    let mut i = 0;
    while i < args.len() {
        let value = if args[i] == name {
            if i + 1 >= args.len() || args[i + 1].starts_with("--") {
                return Err(format!("Option {name} benötigt einen Wert"));
            }
            let value = args.remove(i + 1);
            args.remove(i);
            Some(value)
        } else if let Some(value) = args[i].strip_prefix(&prefix) {
            let value = value.to_owned();
            args.remove(i);
            Some(value)
        } else {
            i += 1;
            continue;
        };
        if found.is_some() {
            return Err(format!("Option {name} wurde mehrfach angegeben"));
        }
        let value = value.unwrap();
        if value.is_empty() {
            return Err(format!("Option {name} benötigt einen nicht-leeren Wert"));
        }
        found = Some(value);
    }
    Ok(found)
}

fn take_flag(args: &mut Vec<String>, name: &str) -> bool {
    if let Some(i) = args.iter().position(|a| a == name) {
        args.remove(i);
        true
    } else {
        false
    }
}

fn positional(args: &[String]) -> String {
    args.join(" ")
}

fn no_positional(args: &[String], command: &str) -> Result<(), String> {
    if args.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{command} akzeptiert keine positionalen Argumente: {args:?}"
        ))
    }
}

// ---------------------------------------------------------------------------
// HTTP (privater Unix-Socket auf Unix, Loopback-Fallback auf anderen Systemen)
// ---------------------------------------------------------------------------

#[cfg(unix)]
fn http(port: u16, method: &str, path: &str) -> Result<(u16, Vec<u8>), String> {
    let socket = cdp_socket_path(port);
    http_unix(&socket, method, path)
}

#[cfg(unix)]
fn http_unix(socket: &Path, method: &str, path: &str) -> Result<(u16, Vec<u8>), String> {
    let mut stream = UnixStream::connect(socket)
        .map_err(|error| format!("CDP-Socket {} nicht erreichbar ({error})", socket.display()))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let request = format!("{method} {path} HTTP/1.1\r\nHost: oxyd\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("HTTP-Schreiben fehlgeschlagen: {e}"))?;
    read_http_response(&mut stream)
}

#[cfg(not(unix))]
fn http(port: u16, method: &str, path: &str) -> Result<(u16, Vec<u8>), String> {
    let mut failures = Vec::new();
    for host in ["127.0.0.1", "[::1]"] {
        match http_at(port, host, method, path) {
            Ok(response) => return Ok(response),
            Err(error) => failures.push(format!("{host}: {error}")),
        }
    }
    Err(format!(
        "CDP auf 127.0.0.1:{port}/[::1]:{port} nicht erreichbar ({}) -- laeuft der Browser? oxyd-cli up",
        failures.join("; ")
    ))
}

#[cfg(not(unix))]
fn http_at(port: u16, host: &str, method: &str, path: &str) -> Result<(u16, Vec<u8>), String> {
    let addr = format!("{host}:{port}")
        .to_socket_addrs()
        .map_err(|error| error.to_string())?
        .next()
        .ok_or("keine Adresse")?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3))
        .map_err(|error| format!("nicht erreichbar ({error})"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let request =
        format!("{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("HTTP-Schreiben fehlgeschlagen: {e}"))?;
    read_http_response(&mut stream)
}

fn read_http_response<S: Read>(stream: &mut S) -> Result<(u16, Vec<u8>), String> {
    let read_deadline = Instant::now() + Duration::from_secs(15);
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos;
        }
        match read_retry(stream, &mut chunk, read_deadline) {
            Ok(0) => return Err("HTTP-Verbindung ohne vollstaendigen Kopf geschlossen".into()),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(error) => return Err(error),
        }
    };

    let head = String::from_utf8_lossy(&buf[..header_end]).to_lowercase();
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("ungueltiger HTTP-Status")?;

    let mut body = buf[header_end + 4..].to_vec();
    let content_length = head.lines().find_map(|line| {
        line.strip_prefix("content-length:")
            .and_then(|v| v.trim().parse::<usize>().ok())
    });

    if let Some(len) = content_length {
        body.truncate(len);
        while body.len() < len {
            let mut rest = vec![0u8; len - body.len()];
            match read_retry(stream, &mut rest, read_deadline) {
                Ok(0) => return Err("HTTP-Verbindung waehrend des Bodys geschlossen".into()),
                Ok(n) => rest.truncate(n),
                Err(error) => return Err(error),
            }
            body.extend_from_slice(&rest);
        }
    } else {
        loop {
            match read_retry(stream, &mut chunk, read_deadline) {
                Ok(0) => break,
                Ok(n) => body.extend_from_slice(&chunk[..n]),
                Err(error) => return Err(error),
            }
        }
        if head.contains("transfer-encoding: chunked") {
            body = dechunk(&body)?;
        }
    }

    Ok((status, body))
}

fn read_retry<S: Read>(stream: &mut S, buf: &mut [u8], deadline: Instant) -> Result<usize, String> {
    loop {
        match stream.read(buf) {
            Ok(read) => return Ok(read),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                if Instant::now() >= deadline {
                    return Err(format!("HTTP-Lesen fehlgeschlagen: {error}"));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(format!("HTTP-Lesen fehlgeschlagen: {error}")),
        }
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn dechunk(mut data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let line_end = find_subslice(data, b"\r\n").ok_or("kaputter Chunked-Body")?;
        let size_str = std::str::from_utf8(&data[..line_end]).map_err(|_| "kaputter Chunk-Kopf")?;
        let size =
            usize::from_str_radix(size_str.trim(), 16).map_err(|_| "kaputte Chunk-Groesse")?;
        data = &data[line_end + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size {
            return Err("abgeschnittener Chunked-Body".into());
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
    Ok(out)
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn normalize_url(input: &str) -> String {
    let t = input.trim();
    if t.is_empty() {
        return "about:blank".into();
    }
    let lower = t.to_ascii_lowercase();
    let has_scheme = lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("file://")
        || lower.starts_with("about:")
        || lower.starts_with("data:")
        || lower.starts_with("chrome:")
        || lower.starts_with("chrome-extension://")
        || lower.starts_with("view-source:")
        || lower.starts_with("devtools:");
    if has_scheme {
        return t.to_string();
    }
    if lower
        .split(['/', ':', '?', '#'])
        .next()
        .is_some_and(|s| s.trim_end_matches('.').ends_with(".onion"))
    {
        return format!("http://{t}");
    }
    if lower.starts_with("localhost")
        || lower.starts_with("127.0.0.1")
        || lower.starts_with("[::1]")
        || lower.starts_with("0.0.0.0")
    {
        return format!("http://{t}");
    }
    format!("https://{t}")
}

// ---------------------------------------------------------------------------
// Targets + State
// ---------------------------------------------------------------------------

fn cache_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|d| PathBuf::from(d).join("Oxyd").join("cache"))
        .unwrap_or_else(|| std::env::temp_dir().join("oxyd-cache"));
    #[cfg(not(target_os = "windows"))]
    let base = std::env::var("HOME")
        .map(|h| PathBuf::from(h).join(".cache/oxyd"))
        .unwrap_or_else(|_| PathBuf::from("/tmp/oxyd-cache"));
    match INSTANCE_PORT.get().copied().unwrap_or(DEFAULT_PORT) {
        DEFAULT_PORT => base,
        port => base.join("instances").join(port.to_string()),
    }
}

fn daemon_dir() -> PathBuf {
    cache_dir().join("daemon")
}

fn state_path() -> PathBuf {
    cache_dir().join("cli-state.json")
}

fn parse_headless_viewport(mode: &str) -> Option<(i32, i32)> {
    let label = mode.lines().next()?.split(',').next()?.trim();
    viewport::parse(label.strip_prefix("headless ")?)
}

fn configured_headless_viewport() -> Option<(i32, i32)> {
    let mode = std::fs::read_to_string(daemon_dir().join("mode.txt")).ok()?;
    parse_headless_viewport(&mode)
}

fn headless_control_socket() -> Option<PathBuf> {
    configured_headless_viewport()?;
    let path = daemon_dir().join("control.sock");
    path.exists().then_some(path)
}

#[cfg(not(any(unix, windows)))]
fn new_tab_via_control(_port: u16, _socket: &Path) -> Result<Value, String> {
    Err("Steuer-Socket wird auf diesem System nicht unterstuetzt".into())
}

#[cfg(any(unix, windows))]
fn new_tab_via_control(port: u16, socket: &Path) -> Result<Value, String> {
    let before: HashSet<String> = page_targets(port)?
        .into_iter()
        .filter_map(|t| t.get("id").and_then(|id| id.as_str()).map(str::to_owned))
        .collect();
    #[cfg(unix)]
    let mut stream = UnixStream::connect(socket)
        .map_err(|e| format!("Steuer-Socket {}: {e}", socket.display()))?;
    #[cfg(windows)]
    let mut stream = {
        let raw = std::fs::read_to_string(socket)
            .map_err(|e| format!("Steuer-Portdatei {}: {e}", socket.display()))?;
        let ctrl_port: u16 = raw
            .trim()
            .parse()
            .map_err(|_| format!("Ungueltiger Steuer-Port in {}", socket.display()))?;
        TcpStream::connect(("127.0.0.1", ctrl_port))
            .map_err(|e| format!("Steuer-Port 127.0.0.1:{ctrl_port}: {e}"))?
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    stream
        .write_all(b"new-tab\n")
        .map_err(|e| format!("Steuer-Socket schreiben: {e}"))?;
    let mut reply = [0u8; 64];
    let n = stream
        .read(&mut reply)
        .map_err(|e| format!("Steuer-Socket lesen: {e}"))?;
    let reply = String::from_utf8_lossy(&reply[..n]);
    if reply.trim() != "ok" {
        return Err(format!("Neuer Tab: {}", reply.trim()));
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let pages = page_targets(port)?;
        if let Some(target) = pages.into_iter().find(|t| {
            t.get("id")
                .and_then(|id| id.as_str())
                .is_some_and(|id| !before.contains(id))
        }) {
            return Ok(target);
        }
        if Instant::now() >= deadline {
            return Err("Neuer Tab erschien nicht in der Tab-Liste".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn load_state_page() -> Option<String> {
    let raw = std::fs::read_to_string(state_path()).ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    v.get("page")?.as_str().map(|s| s.to_string())
}

fn save_state_page(id: &str) {
    let _ = std::fs::create_dir_all(cache_dir());
    let _ = std::fs::write(state_path(), json!({ "page": id }).to_string());
}

fn clear_state() {
    let _ = std::fs::remove_file(state_path());
}

fn is_internal_overlay(page: &Value) -> bool {
    matches!(
        page.get("title").and_then(|v| v.as_str()),
        Some("Oxyd Lesezeichen" | "Oxyd Lesezeichen-Stern" | "Oxyd Tab-Leiste" | "Oxyd Tabs-Menü")
    ) && page
        .get("url")
        .and_then(|v| v.as_str())
        .is_some_and(|url| url.starts_with("data:text/html;base64,"))
}

fn page_targets(port: u16) -> Result<Vec<Value>, String> {
    let (status, body) = http(port, "GET", "/json/list")?;
    if status != 200 {
        return Err(format!("GET /json/list -> HTTP {status}"));
    }
    let parsed: Value = serde_json::from_slice(&body).map_err(|e| format!("JSON-Fehler: {e}"))?;
    let targets = parsed
        .as_array()
        .ok_or("unerwartete /json/list-Antwort")?
        .iter()
        .filter(|t| {
            t.get("type").and_then(|v| v.as_str()) == Some("page") && !is_internal_overlay(t)
        })
        .cloned()
        .collect();
    Ok(targets)
}

fn select_explicit_target(pages: &[Value], query: &str) -> Result<Value, String> {
    if query.is_empty() {
        return Err("--page darf nicht leer sein".into());
    }
    if let Some(exact) = pages
        .iter()
        .find(|page| page.get("id").and_then(|id| id.as_str()) == Some(query))
    {
        return Ok(exact.clone());
    }
    let matches = pages
        .iter()
        .filter(|page| {
            let id = page.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let title = page.get("title").and_then(|v| v.as_str()).unwrap_or("");
            id.starts_with(query) || title.contains(query)
        })
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [] => Err(format!("kein Tab passt zu --page {query}")),
        [page] => Ok((*page).clone()),
        _ => Err(format!(
            "--page {query} ist mehrdeutig ({} Treffer); eine eindeutige ID verwenden",
            matches.len()
        )),
    }
}

fn pick_target(port: u16, explicit: Option<&str>) -> Result<Value, String> {
    let pages = page_targets(port).map_err(|e| format!("{e} (Browser starten: oxyd-cli up)"))?;
    if pages.is_empty() {
        return Err("kein offener Tab -- erst einen oeffnen: oxyd-cli new <url>".into());
    }
    if let Some(query) = explicit {
        return select_explicit_target(&pages, query);
    }
    if let Some(saved) = load_state_page()
        && let Some(t) = pages
            .iter()
            .find(|t| t.get("id").and_then(|v| v.as_str()) == Some(saved.as_str()))
    {
        return Ok(t.clone());
    }
    Ok(pages.last().unwrap().clone())
}

// ---------------------------------------------------------------------------
// CDP-Websocket
// ---------------------------------------------------------------------------

struct Cdp {
    ws: tungstenite::WebSocket<CdpSocket>,
    next_id: u64,
    events: Vec<Value>,
}

#[cfg(unix)]
fn connect_ws(port: u16, url: &str) -> Result<tungstenite::WebSocket<UnixStream>, String> {
    let path = url.strip_prefix("ws://oxyd").unwrap_or(url);
    let stream = UnixStream::connect(cdp_socket_path(port))
        .map_err(|error| format!("CDP-Socket nicht erreichbar ({error})"))?;
    let _ = stream.set_read_timeout(Some(READ_POLL));
    let (websocket, _) = tungstenite::client(format!("ws://oxyd{path}"), stream)
        .map_err(|error| format!("WebSocket-Verbindung fehlgeschlagen: {error}"))?;
    Ok(websocket)
}

#[cfg(not(unix))]
fn connect_ws(
    port: u16,
    url: &str,
) -> Result<tungstenite::WebSocket<MaybeTlsStream<TcpStream>>, String> {
    let _ = port;
    let (websocket, _) = tungstenite::connect(url)
        .map_err(|error| format!("WebSocket-Verbindung fehlgeschlagen: {error}"))?;
    Ok(websocket)
}

#[cfg(unix)]
fn set_read_timeout(stream: &mut CdpSocket, timeout: Option<Duration>) {
    let _ = stream.set_read_timeout(timeout);
}

#[cfg(not(unix))]
fn set_read_timeout(stream: &mut CdpSocket, timeout: Option<Duration>) {
    if let MaybeTlsStream::Plain(tcp) = stream {
        let _ = tcp.set_read_timeout(timeout);
    }
}

impl Cdp {
    fn connect(target: &Value) -> Result<Self, String> {
        let url = target
            .get("webSocketDebuggerUrl")
            .and_then(|v| v.as_str())
            .ok_or("Target hat keine webSocketDebuggerUrl")?;
        let port = INSTANCE_PORT.get().copied().unwrap_or(DEFAULT_PORT);
        let mut ws = connect_ws(port, url)?;
        set_read_timeout(ws.get_mut(), Some(READ_POLL));
        Ok(Self {
            ws,
            next_id: 1,
            events: Vec::new(),
        })
    }

    fn send_raw(&mut self, value: &Value) -> Result<(), String> {
        let text = serde_json::to_string(value).map_err(|e| e.to_string())?;
        self.ws
            .send(Message::Text(text))
            .map_err(|e| format!("WebSocket-Send fehlgeschlagen: {e}"))
    }

    /// Liest eine Nachricht. Ok(None) bedeutet: Timeout, weiter warten.
    fn read_message(&mut self) -> Result<Option<Value>, String> {
        loop {
            match self.ws.read() {
                Ok(Message::Text(text)) => {
                    return serde_json::from_str(text.as_str())
                        .map(Some)
                        .map_err(|e| format!("kaputtes CDP-JSON: {e}"));
                }
                Ok(Message::Binary(bytes)) => {
                    return serde_json::from_slice(&bytes)
                        .map(Some)
                        .map_err(|e| format!("kaputtes CDP-JSON: {e}"));
                }
                Ok(Message::Ping(payload)) => {
                    let _ = self.ws.send(Message::Pong(payload));
                }
                Ok(Message::Pong(_)) => {}
                Ok(Message::Close(_)) => return Err("CDP-Verbindung wurde geschlossen".into()),
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    return Ok(None);
                }
                Err(e) => return Err(format!("WebSocket-Lesen fehlgeschlagen: {e}")),
            }
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.send_raw(&json!({ "id": id, "method": method, "params": params }))?;

        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if Instant::now() > deadline {
                return Err(format!("CDP {method}: Timeout"));
            }
            let Some(msg) = self.read_message()? else {
                continue;
            };
            if msg.get("id").and_then(|v| v.as_u64()) == Some(id) {
                if let Some(err) = msg.get("error") {
                    let text = err
                        .get("message")
                        .and_then(|m| m.as_str())
                        .unwrap_or("unbekannter Fehler");
                    return Err(format!("CDP {method}: {text}"));
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
            if msg.get("method").is_some() {
                self.events.push(msg);
            }
        }
    }

    fn wait_event(
        &mut self,
        method: &str,
        timeout: Duration,
        predicate: impl Fn(&Value) -> bool,
    ) -> Result<Option<Value>, String> {
        let matches = |event: &Value| {
            event.get("method").and_then(|v| v.as_str()) == Some(method) && predicate(event)
        };
        if let Some(pos) = self.events.iter().position(&matches) {
            let evt = self.events.remove(pos);
            return Ok(Some(evt.get("params").cloned().unwrap_or(Value::Null)));
        }

        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let Some(msg) = self.read_message()? else {
                continue;
            };
            if matches(&msg) {
                return Ok(Some(msg.get("params").cloned().unwrap_or(Value::Null)));
            }
            if msg.get("method").is_some() {
                self.events.push(msg);
            }
        }
        Ok(None)
    }

    fn eval(&mut self, expression: &str) -> Result<Value, String> {
        let result = self.request(
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "returnByValue": true,
                "awaitPromise": true,
            }),
        )?;
        if let Some(exc) = result.get("exceptionDetails") {
            let text = exc
                .get("exception")
                .and_then(|e| e.get("description"))
                .and_then(|d| d.as_str())
                .or_else(|| exc.get("text").and_then(|t| t.as_str()))
                .unwrap_or("unbekannter JS-Fehler");
            return Err(format!("JS-Fehler: {text}"));
        }
        Ok(result
            .get("result")
            .and_then(|r| r.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }
}

fn js_str(input: &str) -> String {
    serde_json::to_string(input).unwrap_or_else(|_| "\"\"".into())
}

// ---------------------------------------------------------------------------
// Befehle: Status / Tabs
// ---------------------------------------------------------------------------

/// Wartet, bis der zuletzt geoeffnete Tab die Startseite geladen hat.
/// Wichtig: direkt nach dem Start ist der Tab noch about:blank und
/// readyState dort schon "complete" -- erst nach dem Navigations-Commit
/// macht das Warten Sinn. Best effort, Timeout ist ok.
fn wait_for_start_page(port: u16, start_url: &str, timeout: Duration) {
    if start_url == "about:blank" {
        return;
    }
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(pages) = page_targets(port)
            && let Some(target) = pages.last()
            && let Ok(mut cdp) = Cdp::connect(target)
            && let Ok(raw) = cdp.eval("JSON.stringify({s: document.readyState, u: location.href})")
            && let Some(probe) = raw
                .as_str()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
        {
            let ready = probe.get("s").and_then(|s| s.as_str()) == Some("complete");
            let navigated = probe
                .get("u")
                .and_then(|u| u.as_str())
                .map(|u| u != "about:blank")
                .unwrap_or(false);
            if ready && navigated {
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn display_url(url: &str) -> String {
    if let Some(data) = url.strip_prefix("data:text/html;base64,") {
        let (body, fragment) = data.split_once('#').unwrap_or((data, ""));
        if fragment.starts_with("editor-") {
            return "Oxyd Editor".to_owned();
        }
        let (page, html) = match fragment {
            "settings" | "workspaces" | "research" => {
                (fragment, include_str!("../../oxyd/resources/library.html"))
            }
            _ => ("home", include_str!("../../oxyd/resources/home.html")),
        };
        // CEF percent-escapes the Base64 alphabet. A data: page with a matching
        // fragment alone must never be labelled as a browser page.
        if body.len() <= html.len() * 4
            && base64::engine::general_purpose::STANDARD.encode(html)
                == body
                    .replace("%2B", "+")
                    .replace("%2F", "/")
                    .replace("%3D", "=")
        {
            return format!("oxyd://{page}");
        }
    }
    shorten(url, 100)
}

fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max).collect();
        out.push('…');
        out
    }
}

fn cmd_status(port: u16) -> Result<(), String> {
    match http(port, "GET", "/json/version") {
        Ok((200, body)) => {
            let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            println!("CDP  : {} (laeuft)", cdp_endpoint(port));
            if let Ok(mode) = std::fs::read_to_string(daemon_dir().join("mode.txt")) {
                println!("Modus: {}", mode.trim());
            }
            if let Some(browser) = v.get("Browser").and_then(|b| b.as_str()) {
                println!("Engine: {browser}");
            }
            match page_targets(port) {
                Ok(pages) => {
                    println!("Tabs : {}", pages.len());
                    for t in pages {
                        let id = t.get("id").and_then(|v| v.as_str()).unwrap_or("?");
                        let title = t.get("title").and_then(|v| v.as_str()).unwrap_or("");
                        let url = t.get("url").and_then(|v| v.as_str()).unwrap_or("");
                        println!(
                            "  {}  {} -- {}",
                            &id[..id.len().min(8)],
                            shorten(title, 60),
                            display_url(url)
                        );
                    }
                }
                Err(e) => println!("Tabs : ? ({e})"),
            }
        }
        Ok((status, _)) => return Err(format!("/json/version -> HTTP {status}")),
        Err(_) => {
            println!("CDP  : {} (nicht erreichbar)", cdp_endpoint(port));
            println!("Tipp : oxyd-cli up");
        }
    }
    Ok(())
}

fn cmd_list(port: u16) -> Result<(), String> {
    let pages = page_targets(port).map_err(|e| format!("{e} (Browser starten: oxyd-cli up)"))?;
    if pages.is_empty() {
        println!("keine Tabs offen");
        return Ok(());
    }
    let current = load_state_page();
    for t in &pages {
        let id = t.get("id").and_then(|v| v.as_str()).unwrap_or("?");
        let title = t.get("title").and_then(|v| v.as_str()).unwrap_or("");
        let url = t.get("url").and_then(|v| v.as_str()).unwrap_or("");
        let marker = if current.as_deref() == Some(id) {
            "*"
        } else {
            " "
        };
        println!(
            "{marker} {}  {} -- {}",
            &id[..id.len().min(8)],
            shorten(title, 60),
            display_url(url)
        );
    }
    Ok(())
}

fn cmd_new(args: Vec<String>, port: u16) -> Result<(), String> {
    if args.len() != 1 {
        return Err("Nutzung: oxyd-cli new <url>".into());
    }
    let url = normalize_url(&args[0]);

    // Headless: Tab über den Browserprozess als echten OSR-Browser anlegen.
    // Fallback ist CEFs /json/new (z. B. bei manuell gestartetem Browser).
    let control = headless_control_socket();
    let managed = control.is_some();
    let target: Value = if let Some(socket) = control {
        new_tab_via_control(port, &socket)?
    } else {
        let (status, body) = http(port, "PUT", "/json/new")?;
        if status != 200 {
            return Err(format!("/json/new -> HTTP {status}"));
        }
        serde_json::from_slice(&body).map_err(|e| format!("JSON-Fehler: {e}"))?
    };
    let id = target
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or("Antwort ohne Target-ID")?
        .to_string();

    save_state_page(&id);
    eprintln!("neuer Tab: {id}");

    match Cdp::connect(&target) {
        Ok(mut cdp) => {
            // Per CEF/CDP neu erzeugte Ziele haben im headless OSR-Modus
            // keinen eigenen RenderHandler und starten mit 0x0-Viewport.
            // Die konfigurierte Größe per Emulation setzen, damit Layout,
            // Klicks und Screenshots funktionieren.
            if !managed
                && let Some((width, height)) = configured_headless_viewport()
                && let Err(err) = cdp.request(
                    "Emulation.setDeviceMetricsOverride",
                    json!({
                        "width": width,
                        "height": height,
                        "deviceScaleFactor": 1,
                        "mobile": false,
                        "screenWidth": width,
                        "screenHeight": height,
                    }),
                )
            {
                println!("{url}");
                return Err(format!(
                    "Tab geoeffnet, aber Headless-Viewport fehlgeschlagen: {err}"
                ));
            }
            match navigate_and_wait(&mut cdp, &url) {
                Ok((final_url, title)) => {
                    println!("{final_url}");
                    eprintln!("titel: {title}");
                }
                Err(err) => {
                    println!("{url}");
                    return Err(format!(
                        "Tab geoeffnet, aber Navigation fehlgeschlagen: {err}"
                    ));
                }
            }
        }
        Err(err) => {
            println!("{url}");
            return Err(format!(
                "Tab geoeffnet, aber CDP-Verbindung fehlgeschlagen: {err}"
            ));
        }
    }
    Ok(())
}

fn cmd_close(port: u16, page: Option<String>) -> Result<(), String> {
    let target = pick_target(port, page.as_deref())?;
    let id = target
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or("Target ohne ID")?
        .to_string();
    let (status, _) = http(port, "GET", &format!("/json/close/{}", url_encode(&id)))?;
    if status != 200 {
        return Err(format!("/json/close -> HTTP {status}"));
    }
    if load_state_page().as_deref() == Some(id.as_str()) {
        clear_state();
    }

    // CEF braucht einen Moment, bis das geschlossene Target aus der Liste
    // verschwindet -- kurz nachfassen, damit Folgekommandos nicht ins Leere
    // greifen.
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let still_there = page_targets(port)
            .map(|pages| {
                pages
                    .iter()
                    .any(|t| t.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
            })
            .unwrap_or(false);
        if !still_there {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    println!("Tab geschlossen: {}", &id[..id.len().min(8)]);
    Ok(())
}

// ---------------------------------------------------------------------------
// Befehle: Navigation / Lesen / Screenshot
// ---------------------------------------------------------------------------

fn navigation_load_matches(event: &Value, loader_id: &str) -> bool {
    event.pointer("/params/loaderId").and_then(Value::as_str) == Some(loader_id)
        && event.pointer("/params/name").and_then(Value::as_str) == Some("load")
}

/// Navigiert den verbundenen Tab und wartet auf das load-Ereignis desselben
/// Dokuments. Same-Document-Navigationen haben keine loaderId und sind sofort
/// abgeschlossen. Liefert (finale URL, Titel) -- nach Redirects.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_digit(bytes[index + 1]), hex_digit(bytes[index + 2]))
        {
            decoded.push((high << 4) | low);
            index += 3;
            continue;
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn editable_file_path(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    let path = rest
        .strip_prefix("//")
        .unwrap_or(rest)
        .split(['?', '#'])
        .next()
        .unwrap_or(rest);
    Some(percent_decode(path))
}

fn is_editable_file_url(url: &str) -> bool {
    let Some(path) = editable_file_path(url) else {
        return false;
    };
    let path = path.to_ascii_lowercase();
    ["md", "markdown", "txt"]
        .iter()
        .any(|extension| path.ends_with(&format!(".{extension}")))
}

fn editable_file_name(url: &str) -> Option<String> {
    let path = editable_file_path(url)?;
    Path::new(&path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

fn navigate_and_wait(cdp: &mut Cdp, url: &str) -> Result<(String, String), String> {
    cdp.request("Page.enable", json!({}))?;
    cdp.request("Page.setLifecycleEventsEnabled", json!({"enabled": true}))?;
    let previous_url = cdp
        .eval("location.href")
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned));
    let result = cdp.request("Page.navigate", json!({ "url": url }))?;
    if let Some(err) = result.get("errorText").and_then(|v| v.as_str()) {
        if err == "net::ERR_ABORTED" && is_editable_file_url(url) {
            let expected_name = editable_file_name(url);
            for _ in 0..100 {
                std::thread::sleep(Duration::from_millis(100));
                if let Ok(raw) = cdp.eval(
                    "JSON.stringify({ready: document.documentElement?.dataset.editorReady === 'true', href: location.href, path: document.documentElement?.dataset.editorPath || ''})",
                ) && let Some(probe) = raw
                    .as_str()
                    .and_then(|value| serde_json::from_str::<Value>(value).ok())
                {
                    let ready = probe.get("ready").and_then(Value::as_bool) == Some(true);
                    let href = probe.get("href").and_then(Value::as_str).unwrap_or("");
                    let path = probe.get("path").and_then(Value::as_str).unwrap_or("");
                    let changed = previous_url.as_deref() != Some(href);
                    let name_matches = expected_name
                        .as_ref()
                        .is_none_or(|name| path.ends_with(name));
                    if ready && changed && name_matches && href.starts_with("data:") {
                        return Ok((url.to_owned(), "Editor".to_owned()));
                    }
                }
            }
        }
        return Err(format!("Navigation fehlgeschlagen: {err}"));
    }

    if let Some(loader_id) = result.get("loaderId").and_then(Value::as_str) {
        let loaded = cdp.wait_event("Page.lifecycleEvent", LOAD_TIMEOUT, |event| {
            navigation_load_matches(event, loader_id)
        })?;
        if loaded.is_none() {
            return Err(format!(
                "Navigation: kein load-Ereignis für {loader_id} nach {}s",
                LOAD_TIMEOUT.as_secs()
            ));
        }
    }

    let info = cdp.eval("JSON.stringify({url: location.href, title: document.title})")?;
    let info: Value = info
        .as_str()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let final_url = info
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or(url)
        .to_string();
    let title = info
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    Ok((final_url, title))
}

fn cmd_goto(args: Vec<String>, port: u16, page: Option<String>) -> Result<(), String> {
    let input = positional(&args);
    if input.trim().is_empty() {
        return Err("Nutzung: oxyd-cli goto <url>".into());
    }
    let url = normalize_url(&input);

    let target = pick_target(port, page.as_deref())?;
    let id = target
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or("Target ohne ID")?
        .to_string();

    let mut cdp = Cdp::connect(&target)?;
    let (final_url, title) = navigate_and_wait(&mut cdp, &url)?;
    save_state_page(&id);
    println!("{final_url}");
    eprintln!("titel: {title}");
    Ok(())
}

fn cmd_read(mut args: Vec<String>, port: u16, page: Option<String>) -> Result<(), String> {
    let selector = take_opt(&mut args, "--selector")?;
    let max_chars: usize = take_opt(&mut args, "--max-chars")?
        .map(|v| {
            v.parse()
                .map_err(|_| format!("ungueltige --max-chars: {v}"))
        })
        .transpose()?
        .unwrap_or(20_000);
    no_positional(&args, "read")?;

    let target = pick_target(port, page.as_deref())?;
    let mut cdp = Cdp::connect(&target)?;

    let expression = match &selector {
        Some(sel) => format!(
            "(() => {{ const el = document.querySelector({}); return el ? el.innerText : null; }})()",
            js_str(sel)
        ),
        None => "document.body ? document.body.innerText : ''".to_string(),
    };
    let value = cdp.eval(&expression)?;
    if value.is_null() {
        return Err(format!(
            "Selector nicht gefunden: {}",
            selector.unwrap_or_default()
        ));
    }
    let text = value.as_str().unwrap_or("").to_string();

    // Metadaten auf stderr, Inhalt auf stdout (gut fuer Pipes).
    let info = cdp
        .eval("JSON.stringify({url: location.href, title: document.title})")
        .unwrap_or(Value::Null);
    if let Some(info) = info
        .as_str()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
    {
        let title = info.get("title").and_then(|v| v.as_str()).unwrap_or("");
        let url = info.get("url").and_then(|v| v.as_str()).unwrap_or("");
        eprintln!("{title} -- {}", display_url(url));
    }

    if max_chars > 0 && text.chars().count() > max_chars {
        let truncated: String = text.chars().take(max_chars).collect();
        println!("{truncated}");
        eprintln!("gekuerzt auf {max_chars} Zeichen (--max-chars 0 fuer alles)");
    } else {
        println!("{text}");
    }
    Ok(())
}

fn cmd_html(mut args: Vec<String>, port: u16, page: Option<String>) -> Result<(), String> {
    let selector = take_opt(&mut args, "--selector")?;
    let max_chars: usize = take_opt(&mut args, "--max-chars")?
        .map(|v| {
            v.parse()
                .map_err(|_| format!("ungueltige --max-chars: {v}"))
        })
        .transpose()?
        .unwrap_or(50_000);
    no_positional(&args, "html")?;

    let target = pick_target(port, page.as_deref())?;
    let mut cdp = Cdp::connect(&target)?;

    let expression = match &selector {
        Some(sel) => format!(
            "(() => {{ const el = document.querySelector({}); return el ? el.outerHTML : null; }})()",
            js_str(sel)
        ),
        None => "document.documentElement.outerHTML".to_string(),
    };
    let value = cdp.eval(&expression)?;
    if value.is_null() {
        return Err(format!(
            "Selector nicht gefunden: {}",
            selector.unwrap_or_default()
        ));
    }
    let html = value.as_str().unwrap_or("").to_string();
    if max_chars > 0 && html.chars().count() > max_chars {
        let truncated: String = html.chars().take(max_chars).collect();
        println!("{truncated}");
        eprintln!("gekuerzt auf {max_chars} Zeichen (--max-chars 0 fuer alles)");
    } else {
        println!("{html}");
    }
    Ok(())
}

fn cmd_shot(mut args: Vec<String>, port: u16, page: Option<String>) -> Result<(), String> {
    let full = take_flag(&mut args, "--full");
    if args.len() != 1 {
        return Err("Nutzung: oxyd-cli shot <datei.png> [--full]".into());
    }
    let path = args[0].clone();

    let target = pick_target(port, page.as_deref())?;
    let mut cdp = Cdp::connect(&target)?;

    let result = cdp.request(
        "Page.captureScreenshot",
        json!({ "format": "png", "captureBeyondViewport": full }),
    )?;
    let b64 = result
        .get("data")
        .and_then(|v| v.as_str())
        .ok_or("Screenshot ohne Daten")?;
    let png = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|e| format!("PNG-Decode fehlgeschlagen: {e}"))?;

    let path = PathBuf::from(&path);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {parent:?}: {e}"))?;
    }
    std::fs::write(&path, &png).map_err(|e| format!("schreiben {path:?}: {e}"))?;
    println!("{}", path.display());
    eprintln!("screenshot: {} ({} Bytes)", path.display(), png.len());
    Ok(())
}

// ---------------------------------------------------------------------------
// Befehle: Eingabe / JS
// ---------------------------------------------------------------------------

fn cmd_type(mut args: Vec<String>, port: u16, page: Option<String>) -> Result<(), String> {
    let enter = take_flag(&mut args, "--enter");
    let text = positional(&args);
    if text.is_empty() {
        return Err("Nutzung: oxyd-cli type <text> [--enter]".into());
    }

    let target = pick_target(port, page.as_deref())?;
    let mut cdp = Cdp::connect(&target)?;

    insert(&mut cdp, &text, enter)?;
    println!("getippt");
    Ok(())
}

fn insert(cdp: &mut Cdp, text: &str, enter: bool) -> Result<(), String> {
    cdp.request("Input.insertText", json!({ "text": text }))?;
    if enter {
        // Der CDP-Response kann vor der abgeschlossenen Renderer-Verarbeitung
        // des Textes ankommen. Ein kurzer Abstand verhindert, dass Enter den
        // frisch eingefuegten Text noch nicht als Formularwert kennt.
        std::thread::sleep(Duration::from_millis(50));
        for event_type in ["keyDown", "keyUp"] {
            let mut params = json!({
                "type": event_type,
                "key": "Enter",
                "code": "Enter",
                "windowsVirtualKeyCode": 13,
                "nativeVirtualKeyCode": 13,
            });
            if event_type == "keyDown" {
                params["text"] = json!("\r");
                params["unmodifiedText"] = json!("\r");
            }
            cdp.request("Input.dispatchKeyEvent", params)?;
        }
    }

    Ok(())
}

fn click(cdp: &mut Cdp, x: f64, y: f64) -> Result<(), String> {
    cdp.request(
        "Input.dispatchMouseEvent",
        json!({ "type": "mouseMoved", "x": x, "y": y }),
    )?;
    cdp.request(
        "Input.dispatchMouseEvent",
        json!({ "type": "mousePressed", "x": x, "y": y, "button": "left", "clickCount": 1 }),
    )?;
    cdp.request(
        "Input.dispatchMouseEvent",
        json!({ "type": "mouseReleased", "x": x, "y": y, "button": "left", "clickCount": 1 }),
    )?;
    println!("geklickt: ({x}, {y})");
    Ok(())
}

fn cmd_eval(args: Vec<String>, port: u16, page: Option<String>) -> Result<(), String> {
    let expression = positional(&args);
    if expression.trim().is_empty() {
        return Err("Nutzung: oxyd-cli eval <javascript>".into());
    }

    let target = pick_target(port, page.as_deref())?;
    let mut cdp = Cdp::connect(&target)?;
    let value = cdp.eval(&expression)?;

    match value {
        Value::String(s) => println!("{s}"),
        Value::Null => println!("null"),
        other => println!(
            "{}",
            serde_json::to_string_pretty(&other).unwrap_or_else(|_| other.to_string())
        ),
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Daemon: up / down
// ---------------------------------------------------------------------------

fn bundle_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("target/bundle"));
        candidates.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.to_path_buf());
        candidates.push(dir.join("bundle"));
        if let Some(target) = dir.parent() {
            candidates.push(target.join("bundle"));
        }
    }
    // Debian package: /usr/bin/oxyd-cli and /usr/lib/oxyd/oxyd.exe.
    #[cfg(unix)]
    candidates.push(PathBuf::from("/usr/lib/oxyd"));
    candidates
}

fn find_bundle() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("OXYD_BUNDLE") {
        let path = PathBuf::from(path);
        if path.join("oxyd.exe").is_file() {
            return Some(path);
        }
    }
    bundle_candidates()
        .into_iter()
        .find(|p| p.join("oxyd.exe").is_file())
}

#[cfg(any(not(target_os = "windows"), test))]
fn display_number(display: &str) -> Option<u32> {
    display
        .strip_prefix("unix:")
        .unwrap_or(display)
        .trim_start_matches(':')
        .split('.')
        .next()
        .and_then(|n| n.parse().ok())
}

#[cfg(any(not(target_os = "windows"), test))]
fn same_display(a: &str, b: &str) -> bool {
    match (display_number(a), display_number(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

#[cfg(not(target_os = "windows"))]
fn display_ready(display: &str) -> bool {
    #[cfg(unix)]
    {
        let Some(num) = display_number(display) else {
            return false;
        };
        std::os::unix::net::UnixStream::connect(format!("/tmp/.X11-unix/X{num}")).is_ok()
    }
    #[cfg(not(unix))]
    {
        let _ = display;
        false
    }
}

fn cdp_ready(port: u16) -> bool {
    matches!(http(port, "GET", "/json/version"), Ok((200, _)))
}

fn read_pid(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn identity_path(pid_file: &Path) -> PathBuf {
    pid_file.with_extension("identity.json")
}

#[cfg(target_os = "linux")]
fn process_start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Field 22 overall, field 19 after the state field following ") ".
    stat.rsplit_once(") ")?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()
}

#[cfg(target_os = "windows")]
fn process_start_time(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut creation = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut exit = creation;
        let mut kernel = creation;
        let mut user = creation;
        let ok = GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user);
        CloseHandle(handle);
        if ok == 0 {
            return None;
        }
        Some(((creation.dwHighDateTime as u64) << 32) | (creation.dwLowDateTime as u64))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn process_start_time(_pid: u32) -> Option<u64> {
    None
}

fn process_identity(pid: u32) -> Option<Value> {
    #[cfg(target_os = "linux")]
    let boot_id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    #[cfg(target_os = "windows")]
    let boot_id = "windows-filetime".to_owned();
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let boot_id = String::new();
    Some(json!({
        "version": 1,
        "pid": pid,
        "start_time": process_start_time(pid)?,
        "boot_id": boot_id.trim(),
    }))
}

fn identity_matches(expected: &Value, current: &Value) -> bool {
    expected["version"] == 1
        && expected["pid"] == current["pid"]
        && expected["start_time"] == current["start_time"]
        && expected["boot_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
        && expected["boot_id"] == current["boot_id"]
}

fn register_process(pid_file: &Path, pid: u32) -> Result<(), String> {
    std::fs::write(pid_file, pid.to_string()).map_err(|e| e.to_string())?;
    let identity = process_identity(pid).ok_or("Prozessidentität nicht lesbar")?;
    std::fs::write(identity_path(pid_file), identity.to_string()).map_err(|e| e.to_string())
}

fn process_matches_file(pid_file: &Path, pid: u32) -> bool {
    let Ok(expected) = std::fs::read_to_string(identity_path(pid_file)) else {
        return false;
    };
    let Ok(expected) = serde_json::from_str::<Value>(&expected) else {
        return false;
    };
    process_identity(pid).is_some_and(|current| identity_matches(&expected, &current))
}

fn forget_process(pid_file: &Path) {
    let _ = std::fs::remove_file(pid_file);
    let _ = std::fs::remove_file(identity_path(pid_file));
}

fn process_alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        return !stat
            .rsplit_once(") ")
            .is_some_and(|(_, fields)| fields.starts_with("Z "));
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(handle, &mut code);
            CloseHandle(handle);
            ok != 0 && code == STILL_ACTIVE as u32
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new("kill")
            .arg("-0")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

fn terminate(pid: u32) {
    terminate_with_identity(pid, None);
}

fn terminate_confirmed(pid: u32, pid_file: &Path) {
    terminate_with_identity(pid, Some(pid_file));
}

#[cfg(target_os = "windows")]
fn terminate_with_identity(pid: u32, pid_file: Option<&Path>) {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_TERMINATE, TerminateProcess,
    };
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let confirmed = || pid_file.is_none_or(|pid_file| process_matches_file(pid_file, pid));
    if !process_alive(pid) || !confirmed() {
        return;
    }
    let _ = Command::new("taskkill.exe")
        .args(["/T", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if !process_alive(pid) || !confirmed() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if !process_alive(pid) || !confirmed() {
        return;
    }
    let _ = Command::new("taskkill.exe")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    if process_alive(pid) && confirmed() {
        unsafe {
            let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !handle.is_null() {
                let _ = TerminateProcess(handle, 1);
                CloseHandle(handle);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn terminate_with_identity(pid: u32, pid_file: Option<&Path>) {
    let confirmed = || pid_file.is_none_or(|pid_file| process_matches_file(pid_file, pid));
    if !process_alive(pid) || !confirmed() {
        return;
    }
    let _ = Command::new("kill")
        .arg("-TERM")
        .arg(pid.to_string())
        .status();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if !process_alive(pid) || !confirmed() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if !process_alive(pid) || !confirmed() {
        return;
    }
    let _ = Command::new("kill")
        .arg("-KILL")
        .arg(pid.to_string())
        .status();
}

fn stop_spawned_xvfb(pid_file: &Path, pid: Option<u32>) {
    if let Some(pid) = pid {
        terminate_confirmed(pid, pid_file);
    }
    forget_process(pid_file);
}

fn spawn_detached(
    program: &str,
    args: &[String],
    cwd: Option<&Path>,
    envs: &[(&str, String)],
    env_remove: &[&str],
    log_path: &Path,
) -> Result<u32, String> {
    #[cfg(target_os = "windows")]
    {
        spawn_detached_windows(program, args, cwd, envs, env_remove, log_path)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)
            .map_err(|e| format!("Log oeffnen {log_path:?}: {e}"))?;
        let log_err = log.try_clone().map_err(|e| e.to_string())?;

        // setsid loest den Prozess von unserer Session, damit er den CLI-Exit
        // ueberlebt. Fehlt setsid, starten wir direkt (klappt hier auch meist).
        let mut cmd = if Command::new("setsid").arg("--help").output().is_ok() {
            let mut c = Command::new("setsid");
            c.arg(program);
            c
        } else {
            Command::new(program)
        };
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(log_err));
        if let Some(cwd) = cwd {
            cmd.current_dir(cwd);
        }
        for (key, value) in envs {
            cmd.env(key, value);
        }
        for key in env_remove {
            cmd.env_remove(key);
        }
        let child = cmd
            .spawn()
            .map_err(|e| format!("{program} starten fehlgeschlagen: {e}"))?;
        Ok(child.id())
    }
}

#[cfg(any(target_os = "windows", test))]
fn push_quoted_windows_arg(out: &mut String, arg: &str) {
    if !arg.is_empty()
        && !arg.ends_with('\\')
        && !arg.chars().any(|c| c == '"' || c.is_whitespace())
    {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
            continue;
        }
        if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            out.push(ch);
        }
        backslashes = 0;
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
}

#[cfg(any(target_os = "windows", test))]
fn merge_windows_env(
    base: Vec<(String, String)>,
    envs: &[(&str, String)],
    env_remove: &[&str],
) -> Vec<u16> {
    let valid_key = |key: &str| !key.is_empty() && !key.starts_with('=') && !key.contains('=');
    let mut merged: Vec<(String, String)> = base
        .into_iter()
        .filter(|(key, value)| {
            valid_key(key)
                && !key.contains('\0')
                && !value.contains('\0')
                && !env_remove.iter().any(|r| key.eq_ignore_ascii_case(r))
        })
        .collect();
    for (key, value) in envs {
        if !valid_key(key) || key.contains('\0') || value.contains('\0') {
            continue;
        }
        merged.retain(|(existing, _)| !existing.eq_ignore_ascii_case(key));
        merged.push(((*key).to_owned(), value.clone()));
    }
    merged.sort_by(|a, b| a.0.to_uppercase().cmp(&b.0.to_uppercase()).then(a.0.cmp(&b.0)));
    let mut block = Vec::new();
    for (key, value) in merged {
        block.extend(format!("{key}={value}").encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
}

#[cfg(target_os = "windows")]
fn spawn_detached_windows(
    program: &str,
    args: &[String],
    cwd: Option<&Path>,
    envs: &[(&str, String)],
    env_remove: &[&str],
    log_path: &Path,
) -> Result<u32, String> {
    use std::iter::once;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{
        CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation,
    };
    use windows_sys::Win32::System::Threading::{
        CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT,
        CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
        InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute,
    };

    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .map_err(|e| format!("Log oeffnen {log_path:?}: {e}"))?;
    let log_err = log.try_clone().map_err(|e| e.to_string())?;
    let nul = std::fs::OpenOptions::new()
        .read(true)
        .open("NUL")
        .map_err(|e| format!("NUL oeffnen: {e}"))?;

    let handles: [HANDLE; 3] = [
        nul.as_raw_handle() as HANDLE,
        log.as_raw_handle() as HANDLE,
        log_err.as_raw_handle() as HANDLE,
    ];
    for handle in handles {
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
            return Err(format!(
                "Stdio-Handle nicht vererbbar: {}",
                std::io::Error::last_os_error()
            ));
        }
    }

    let mut command_line = String::new();
    push_quoted_windows_arg(&mut command_line, program);
    for arg in args {
        command_line.push(' ');
        push_quoted_windows_arg(&mut command_line, arg);
    }
    let mut command_line_wide: Vec<u16> = command_line.encode_utf16().chain(once(0)).collect();
    let app_wide: Vec<u16> = program.encode_utf16().chain(once(0)).collect();
    let cwd_wide: Option<Vec<u16>> = cwd.map(|dir| {
        dir.as_os_str()
            .encode_wide()
            .chain(once(0))
            .collect::<Vec<u16>>()
    });
    let env_block = merge_windows_env(
        std::env::vars_os()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned()))
            .collect(),
        envs,
        env_remove,
    );

    unsafe {
        let mut attr_size = 0usize;
        let _ = InitializeProcThreadAttributeList(
            std::ptr::null_mut(),
            1,
            0,
            &mut attr_size,
        );
        if attr_size == 0 {
            return Err(format!(
                "Attributlisten-Groesse fehlt: {}",
                std::io::Error::last_os_error()
            ));
        }
        let words = attr_size.div_ceil(std::mem::size_of::<usize>());
        let mut attr_buf = vec![0usize; words];
        let list_ptr = attr_buf.as_mut_ptr() as *mut core::ffi::c_void;
        if InitializeProcThreadAttributeList(list_ptr, 1, 0, &mut attr_size) == 0 {
            return Err(format!(
                "Attributliste nicht initialisierbar: {}",
                std::io::Error::last_os_error()
            ));
        }
        if UpdateProcThreadAttribute(
            list_ptr,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            handles.as_ptr() as *const core::ffi::c_void,
            std::mem::size_of_val(&handles),
            std::ptr::null_mut(),
            std::ptr::null(),
        ) == 0
        {
            let error = std::io::Error::last_os_error();
            DeleteProcThreadAttributeList(list_ptr);
            return Err(format!("Handle-Liste nicht setzbar: {error}"));
        }

        let mut si: STARTUPINFOEXW = std::mem::zeroed();
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = handles[0];
        si.StartupInfo.hStdOutput = handles[1];
        si.StartupInfo.hStdError = handles[2];
        si.lpAttributeList = list_ptr;

        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessW(
            app_wide.as_ptr(),
            command_line_wide.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            CREATE_NEW_PROCESS_GROUP
                | CREATE_NO_WINDOW
                | EXTENDED_STARTUPINFO_PRESENT
                | CREATE_UNICODE_ENVIRONMENT,
            env_block.as_ptr() as *const core::ffi::c_void,
            cwd_wide
                .as_ref()
                .map_or(std::ptr::null(), |v| v.as_ptr()),
            &si as *const STARTUPINFOEXW as *const _,
            &mut pi,
        );
        let error = std::io::Error::last_os_error();
        DeleteProcThreadAttributeList(list_ptr);
        if ok == 0 {
            return Err(format!("{program} starten fehlgeschlagen: {error}"));
        }
        CloseHandle(pi.hProcess);
        CloseHandle(pi.hThread);
        Ok(pi.dwProcessId)
    }
}

#[path = "../../viewport.rs"]
mod viewport;

fn screen_size(size: &str) -> Result<(String, String), String> {
    let (dimensions, depth) = match size.rsplit_once(['x', 'X']) {
        Some((dims, depth)) if dims.contains(['x', 'X']) => (dims, depth),
        _ => (size, "24"),
    };
    if !matches!(depth, "16" | "24" | "30") {
        return Err("--size: Farbtiefe muss 16, 24 oder 30 sein".into());
    }
    let (w, h) = viewport::parse(dimensions)
        .ok_or("--size: Breite x Höhe, je 1–8192, maximal 16777216 Pixel")?;
    Ok((format!("{w}x{h}"), format!("{w}x{h}x{depth}")))
}

#[test]
fn windows_argument_quoting_handles_spaces_quotes_and_backslashes() {
    let mut line = String::new();
    for arg in [
        r"C:\bundle\oxyd.exe",
        "--url=about:blank",
        r"C:\Temp\a b",
        "say \"hi\"",
        r"C:\end\",
        "",
    ] {
        if !line.is_empty() {
            line.push(' ');
        }
        push_quoted_windows_arg(&mut line, arg);
    }
    assert_eq!(
        line,
        r#"C:\bundle\oxyd.exe --url=about:blank "C:\Temp\a b" "say \"hi\"" "C:\end\\" """#
    );
}

#[test]
fn windows_env_block_overrides_case_insensitively_and_removes() {
    let base = vec![
        ("Path".to_owned(), "old".to_owned()),
        ("KEEP".to_owned(), "yes".to_owned()),
        ("DropMe".to_owned(), "gone".to_owned()),
        ("=C:".to_owned(), r"C:\weird".to_owned()),
    ];
    let overrides = [("path", "new".to_owned())];
    let block = merge_windows_env(base, &overrides, &["dropme"]);
    let text: String = String::from_utf16(&block).unwrap().replace('\0', "\n");
    assert_eq!(text, "KEEP=yes\npath=new\n\n");
}

#[test]
fn screen_size_validates_depth_and_normalizes_xvfb() {
    assert_eq!(screen_size("800X600").unwrap().1, "800x600x24");
    assert_eq!(screen_size("800x600x16").unwrap().0, "800x600");
    for bad in [
        "800x600x",
        "800x600x0",
        "800x600x32",
        "800x600x24x24",
        "0x0x24",
    ] {
        assert!(screen_size(bad).is_err());
    }
}

enum UpMode {
    /// Echt headless: CEF windowless/OSR, kein X-Server, kein Fenster.
    Headless { viewport: String },
    /// Sichtbares Fenster (Desktop oder Xvfb).
    #[cfg(not(target_os = "windows"))]
    Windowed {
        display: String,
        desc: String,
        xvfb: bool,
    },
}

fn cmd_up(mut args: Vec<String>, port: u16) -> Result<(), String> {
    let tor = take_flag(&mut args, "--tor");
    let private = take_flag(&mut args, "--private") || tor;
    let wants_profile = args.iter().any(|a| a == "--profile");
    let profile = take_opt(&mut args, "--profile")?;
    if wants_profile && profile.is_none() {
        return Err("--profile benötigt einen Namen".into());
    }
    if private && profile.is_some() {
        return Err("Private Sitzungen erlauben kein --profile".into());
    }
    if let Some(name) = &profile
        && (name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')))
    {
        return Err("Profil: 1-64 Zeichen (a-z, A-Z, 0-9, _ oder -)".into());
    }
    // Ohne --url zeigt oxyd seine eigene Startseite (oxyd://home).
    let url = take_opt(&mut args, "--url")?.map(|u| normalize_url(&u));
    let size = take_opt(&mut args, "--size")?.unwrap_or_else(|| DEFAULT_SCREEN.into());
    #[cfg(target_os = "windows")]
    let (viewport, _desc) = screen_size(&size)?;
    #[cfg(not(target_os = "windows"))]
    let (viewport, desc) = screen_size(&size)?;
    let display_opt = take_opt(&mut args, "--display")?;
    let _ = take_flag(&mut args, "--headless");
    let force_xvfb = take_flag(&mut args, "--xvfb");
    let bundle = take_opt(&mut args, "--bundle")?
        .map(PathBuf::from)
        .or_else(find_bundle)
        .ok_or("Bundle nicht gefunden (target/bundle/oxyd.exe) -- erst bauen/bundeln")?;

    if !args.is_empty() {
        return Err(format!("Unbekannte up-Argumente: {args:?}"));
    }
    std::fs::create_dir_all(daemon_dir()).map_err(|e| e.to_string())?;

    if cdp_ready(port) {
        if profile.is_some()
            || private
            || std::fs::read_to_string(daemon_dir().join("mode.txt"))
                .is_ok_and(|s| s.contains("Profil: Privat"))
        {
            return Err("Port belegt. Vor Profilwechsel: oxyd-cli down".into());
        }
        println!("laeuft bereits: CDP auf {}", cdp_endpoint(port));
        return Ok(());
    }

    let browser_pid_file = daemon_dir().join("browser.pid");
    if let Some(pid) = read_pid(&browser_pid_file) {
        if process_alive(pid) {
            if process_matches_file(&browser_pid_file, pid) {
                return Err("Oxyd-Daemon läuft bereits. Vor Profilwechsel: oxyd-cli down".into());
            }
            if !identity_path(&browser_pid_file).exists() {
                return Err(
                    "Lebender Prozess ohne gespeicherte Identität; nicht automatisch beenden oder ersetzen"
                        .into(),
                );
            }
            // The recorded daemon is gone and Linux reused its PID.
        }
        forget_process(&browser_pid_file);
    }
    // Default ist echt headless (kein X, kein Fenster). Ein Fenster gibt es
    // nur im Xvfb-Modus -- der ist unsichtbar und hat keinen WM. Auf dem
    // Desktop-Display oeffnet die CLI bewusst nichts.
    let mode = if force_xvfb || display_opt.is_some() {
        #[cfg(target_os = "windows")]
        return Err(
            "Xvfb/--display ist nur unter Linux verfügbar; bitte ohne --xvfb (headless) starten"
                .into(),
        );
        #[cfg(not(target_os = "windows"))]
        {
            let display = display_opt.unwrap_or_else(|| DEFAULT_DISPLAY.into());
            let current = std::env::var("DISPLAY").ok().filter(|d| !d.is_empty());
            if current
                .as_deref()
                .is_some_and(|current| same_display(current, &display))
            {
                return Err(format!(
                    "{display} ist der aktuelle Desktop-Display -- die CLI oeffnet dort keine Fenster. \
                     Nutze headless (Default) oder einen anderen Xvfb-Display."
                ));
            }
            UpMode::Windowed {
                display,
                desc,
                xvfb: true,
            }
        }
    } else {
        UpMode::Headless { viewport }
    };

    let mut envs: Vec<(&str, String)> = vec![("OXYD_AGENT_PORT", port.to_string())];
    #[cfg(not(target_os = "windows"))]
    {
        let ld_path = match std::env::var("LD_LIBRARY_PATH") {
            Ok(existing) if !existing.is_empty() => format!("{}:{}", bundle.display(), existing),
            _ => bundle.display().to_string(),
        };
        envs.push(("LD_LIBRARY_PATH", ld_path));
    }
    let mut env_remove = vec!["OXYD_SESSION_DIR", "OXYD_TOR_PORT"];
    let tor_status = daemon_dir().join("tor-status");
    let _ = std::fs::remove_file(&tor_status);
    let _ = std::fs::remove_file(tor_status.with_extension("session"));
    if tor {
        envs.push(("OXYD_TOR_STATUS", tor_status.display().to_string()));
    } else {
        env_remove.push("OXYD_TOR_STATUS");
    }
    if let Some(name) = &profile {
        envs.push(("OXYD_PROFILE", name.clone()));
    } else {
        env_remove.push("OXYD_PROFILE");
    }
    #[cfg_attr(target_os = "windows", allow(unused_mut))]
    let mut xvfb_pid: Option<u32> = None;

    let (mode_label, window_desc) = match &mode {
        UpMode::Headless { viewport } => {
            envs.push(("OXYD_HEADLESS", "1".into()));
            envs.push(("OXYD_VIEWPORT", viewport.clone()));
            envs.push((
                "OXYD_CONTROL_SOCKET",
                daemon_dir().join("control.sock").display().to_string(),
            ));
            // Garantiert kein Weg zur Desktop-Session.
            #[cfg(not(target_os = "windows"))]
            {
                env_remove.push("DISPLAY");
                env_remove.push("WAYLAND_DISPLAY");
            }
            (format!("headless {viewport}"), viewport.clone())
        }
        #[cfg(not(target_os = "windows"))]
        UpMode::Windowed {
            display,
            desc,
            xvfb,
        } => {
            if !display_ready(display) {
                if !xvfb {
                    return Err(format!("Display {display} nicht erreichbar"));
                }
                let xvfb_args = vec![display.clone(), "-screen".into(), "0".into(), desc.clone()];
                let pid = spawn_detached(
                    "Xvfb",
                    &xvfb_args,
                    None,
                    &[],
                    &[],
                    &daemon_dir().join("xvfb.log"),
                )
                .map_err(|e| format!("{e} -- ist xvfb installiert?"))?;
                let xvfb_pid_file = daemon_dir().join("xvfb.pid");
                if let Err(error) = register_process(&xvfb_pid_file, pid) {
                    terminate(pid);
                    forget_process(&xvfb_pid_file);
                    return Err(format!("Xvfb-Identität: {error}"));
                }
                xvfb_pid = Some(pid);

                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline && !display_ready(display) {
                    std::thread::sleep(Duration::from_millis(100));
                }
                if !display_ready(display) {
                    terminate_confirmed(pid, &daemon_dir().join("xvfb.pid"));
                    forget_process(&daemon_dir().join("xvfb.pid"));
                    return Err(format!(
                        "Xvfb ist nicht hochgekommen -- Log: {}",
                        daemon_dir().join("xvfb.log").display()
                    ));
                }
                eprintln!("Xvfb: {display} ({desc})");
            } else if *xvfb {
                eprintln!("Display {display} laeuft bereits");
            }

            envs.push(("DISPLAY", display.clone()));
            // Ein explizit angeforderter Fenstermodus gewinnt immer gegen
            // geerbte Headless-Einstellungen.
            env_remove.push("OXYD_HEADLESS");
            env_remove.push("OXYD_VIEWPORT");
            env_remove.push("OXYD_CONTROL_SOCKET");
            // Der virtuelle Screen ist X11 -- sonst gewinnt Wayland aus der
            // Session und das Fenster landet auf dem echten Desktop.
            env_remove.push("WAYLAND_DISPLAY");
            (format!("fenster {display}"), desc.clone())
        }
    };

    let mut browser_args = Vec::new();
    if tor {
        browser_args.push("--tor".into());
    } else if private {
        browser_args.push("--private".into());
    }
    if let Some(url) = &url {
        browser_args.push(format!("--url={url}"));
    }
    #[cfg(target_os = "linux")]
    if matches!(mode, UpMode::Windowed { .. }) {
        // Auf Xvfb existiert kein Wayland -- X11 erzwingen.
        browser_args.push("--ozone-platform=x11".into());
    } else {
        browser_args.push("--ozone-platform=headless".into());
    }
    let pid = match spawn_detached(
        &bundle.join("oxyd.exe").display().to_string(),
        &browser_args,
        Some(&bundle),
        &envs,
        &env_remove,
        &daemon_dir().join(if private {
            "session.log"
        } else {
            "browser.log"
        }),
    ) {
        Ok(pid) => pid,
        Err(error) => {
            stop_spawned_xvfb(&daemon_dir().join("xvfb.pid"), xvfb_pid);
            return Err(error);
        }
    };
    if let Err(error) = register_process(&browser_pid_file, pid) {
        terminate(pid);
        forget_process(&browser_pid_file);
        stop_spawned_xvfb(&daemon_dir().join("xvfb.pid"), xvfb_pid);
        return Err(format!("Browser-Identität: {error}"));
    }

    // Auf CDP warten.
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline && !cdp_ready(port) && process_alive(pid) {
        std::thread::sleep(Duration::from_millis(150));
    }
    if !cdp_ready(port) {
        terminate_confirmed(pid, &browser_pid_file);
        forget_process(&browser_pid_file);
        stop_spawned_xvfb(&daemon_dir().join("xvfb.pid"), xvfb_pid);
        let logfile = daemon_dir().join(if private {
            "session.log"
        } else {
            "browser.log"
        });
        let log = std::fs::read_to_string(&logfile).unwrap_or_default();
        if private {
            let _ = std::fs::remove_file(&logfile);
        }
        let tail: Vec<&str> = log
            .lines()
            .rev()
            .take(8)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return Err(format!(
            "Browser/CDP nicht erreichbar -- Log {}:\n{}",
            logfile.display(),
            tail.join("\n")
        ));
    }

    // Startseite fertig laden lassen (best effort, max. 10 s).
    wait_for_start_page(
        port,
        url.as_deref().unwrap_or("oxyd://home"),
        Duration::from_secs(10),
    );

    std::fs::write(daemon_dir().join("port.txt"), port.to_string()).map_err(|e| e.to_string())?;
    let name = if tor {
        "Privat mit Tor"
    } else if private {
        "Privat"
    } else {
        profile.as_deref().unwrap_or("(temporär)")
    };
    let mode_label = format!("{mode_label}, Profil: {name}");
    if private {
        println!("Sitzung: {name}");
        let _ = std::fs::remove_file(daemon_dir().join("session.log"));
    }
    std::fs::write(daemon_dir().join("mode.txt"), &mode_label).ok();

    match &mode {
        UpMode::Headless { .. } => {
            println!("up: headless (OSR, kein X), CDP auf {}", cdp_endpoint(port));
            println!("    viewport:  {window_desc}");
        }
        #[cfg(not(target_os = "windows"))]
        UpMode::Windowed { display, .. } => {
            println!(
                "up: Fenster auf {display} (Xvfb, unsichtbar), CDP auf {}",
                cdp_endpoint(port)
            );
            println!("    fenster:   {window_desc}");
        }
    }
    println!(
        "    start-url: {}",
        url.as_deref().unwrap_or("Startseite (oxyd://home)")
    );
    Ok(())
}

fn cmd_down(port: u16) -> Result<(), String> {
    let dir = daemon_dir();
    let mut stopped = Vec::new();
    let browser_pid_file = dir.join("browser.pid");
    let xvfb_pid_file = dir.join("xvfb.pid");

    if let Some(pid) = read_pid(&browser_pid_file)
        && process_alive(pid)
        && !process_matches_file(&browser_pid_file, pid)
    {
        return Err(
            "Browser-Prozessidentität stimmt nicht; kein Signal und kein CDP-Zugriff".into(),
        );
    }
    if let Some(pid) = read_pid(&xvfb_pid_file)
        && process_alive(pid)
        && !process_matches_file(&xvfb_pid_file, pid)
    {
        return Err("Xvfb-Prozessidentität stimmt nicht; kein Signal gesendet".into());
    }
    if !read_pid(&browser_pid_file).is_some_and(process_alive) && cdp_ready(port) {
        return Err("Kein eigener Oxyd-Daemon für diesen CDP-Port".into());
    }
    if let Ok(saved) = std::fs::read_to_string(dir.join("port.txt"))
        && saved.trim() != port.to_string()
    {
        return Err(format!("Daemon läuft auf Port {saved}; --port angeben"));
    }
    if cdp_ready(port) {
        // CEF OSR exits its message loop when the last browser closes.
        if let Ok(pages) = page_targets(port) {
            for page in pages {
                if let Some(id) = page["id"].as_str() {
                    let _ = http(port, "GET", &format!("/json/close/{}", url_encode(id)));
                }
            }
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while cdp_ready(port) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        if cdp_ready(port) {
            let _ = close_browser_via_cdp(port);
        }
        stopped.push("Browser (via CDP)".into());
    }
    if let Some(pid) = read_pid(&browser_pid_file) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while process_alive(pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        if process_alive(pid) {
            if !process_matches_file(&browser_pid_file, pid) {
                return Err("Browser-Prozessidentität hat sich verändert".into());
            }
            terminate_confirmed(pid, &browser_pid_file);
            stopped.push(format!("Browser (pid {pid})"));
        }
        forget_process(&browser_pid_file);
    }
    if let Some(pid) = read_pid(&xvfb_pid_file) {
        if process_alive(pid) {
            if !process_matches_file(&xvfb_pid_file, pid) {
                return Err("Xvfb-Prozessidentität hat sich verändert".into());
            }
            terminate_confirmed(pid, &xvfb_pid_file);
            stopped.push(format!("Xvfb (pid {pid})"));
        }
        forget_process(&xvfb_pid_file);
    }
    let _ = std::fs::remove_file(dir.join("tor-status"));
    let _ = std::fs::remove_file(dir.join("mode.txt"));
    let _ = std::fs::remove_file(dir.join("port.txt"));
    let _ = std::fs::remove_file(dir.join("control.sock"));
    clear_state();

    if stopped.is_empty() {
        println!("nichts zu stoppen");
    } else {
        println!("gestoppt: {}", stopped.join(", "));
    }
    Ok(())
}

fn close_browser_via_cdp(port: u16) -> Result<(), String> {
    let (_, body) = http(port, "GET", "/json/version")?;
    let version: Value = serde_json::from_slice(&body).map_err(|e| format!("JSON-Fehler: {e}"))?;
    let url = version
        .get("webSocketDebuggerUrl")
        .and_then(|v| v.as_str())
        .ok_or("keine webSocketDebuggerUrl")?;
    let mut ws =
        connect_ws(port, url).map_err(|e| format!("WebSocket-Verbindung fehlgeschlagen: {e}"))?;
    let _ = ws.send(Message::Text(
        r#"{"id":1,"method":"Browser.close"}"#.to_string(),
    ));
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if !cdp_ready(port) {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Hilfe
// ---------------------------------------------------------------------------

fn print_help() {
    println!(
        r##"oxyd-cli -- Agenten-Steuerung fuer den oxyd-Browser (CDP, privat)

Daemon
  oxyd-cli up [--profile <name>] [--url <url>] [--size 1280x800]     # headless (OSR, kein X)
  oxyd-cli up --xvfb [--display :99] [--size 1280x800x24]
  oxyd-cli up --private | --tor [--port <port>]
  oxyd-cli tor status [--port <port>]
  oxyd-cli down
  oxyd-cli status

Tabs
  oxyd-cli list
  oxyd-cli new <url>
  oxyd-cli close [--page <id>]

Seite
  oxyd-cli goto <url>            [--page <id>]
  oxyd-cli read                  [--selector <css>] [--max-chars N]
  oxyd-cli html                  [--selector <css>] [--max-chars N]
  oxyd-cli shot <datei.png>      [--full]
  oxyd-cli eval <javascript>
  oxyd-cli snapshot [--role <rolle>] [--name <exakt>]
  oxyd-cli extract [--max-chars N] [--json]
  oxyd-cli results [--max-results N] [--json]
  oxyd-cli evidence --text <zitat> [--selector <css>] [--json]
  oxyd-cli wait --selector <css> [--timeout-ms 5000]

Eingabe
  oxyd-cli type <text> [--enter]
  oxyd-cli click <x> <y> | --selector <css>
  oxyd-cli fill --selector <css> <text> [--enter]
  wait/click/fill: alternativ --role <rolle> [--name <exakt>], --timeout-ms N

Global
  --port <port>   logische CDP-Instanz (Default 9222 oder OXYD_AGENT_PORT)
                  Unix: privater Socket unter $XDG_RUNTIME_DIR/oxyd/cdp-<port>.sock
                  Windows: Loopback TCP 127.0.0.1:<port>
  --page <id>     Tab (eindeutiges ID-Prefix/Titel-Teilstring); Default: letzter Tab
  --json-errors   Fehler als JSON mit code und message auf stderr

Beispiele
  oxyd-cli up --url about:blank
  oxyd-cli new https://de.wikipedia.org/wiki/Rust_(Programmiersprache)
  oxyd-cli read --selector "#mw-content-text"
  oxyd-cli evidence --text "Rust ist eine Programmiersprache" --json
  oxyd-cli shot shots/wiki.png
"##
    );
}

#[cfg(test)]
mod tests {
    use super::{
        bundle_candidates, editable_file_name, error_code, identity_matches, is_editable_file_url,
        is_internal_overlay, navigation_load_matches, parse_headless_viewport, percent_decode,
        process_identity, same_display, select_explicit_target, take_opt,
    };
    use serde_json::{Value, json};
    use std::path::Path;

    #[test]
    fn json_error_codes_are_stable() {
        assert_eq!(error_code("evidence: not_found: Zitat fehlt"), "not_found");
        assert_eq!(error_code("evidence: ambiguous: 2 Treffer"), "ambiguous");
        assert_eq!(
            error_code("results: invalid_argument: Grenze"),
            "invalid_argument"
        );
        assert_eq!(error_code("CDP Runtime.evaluate: Timeout"), "timeout");
        assert_eq!(error_code("unbekannter Fehler"), "error");
    }

    #[test]
    fn headless_mode_provides_the_viewport_size() {
        assert_eq!(
            parse_headless_viewport("headless 1024x768, Profil: (temporär)\n"),
            Some((1024, 768))
        );
        assert_eq!(
            parse_headless_viewport("fenster :99, Profil: default"),
            None
        );
        assert_eq!(
            parse_headless_viewport("headless 9000x10, Profil: default"),
            None
        );
        assert_eq!(parse_headless_viewport(""), None);
    }

    #[cfg(unix)]
    #[test]
    fn bundle_candidates_include_the_debian_installation() {
        assert!(
            bundle_candidates()
                .iter()
                .any(|path| path == Path::new("/usr/lib/oxyd"))
        );
    }

    #[cfg(not(unix))]
    #[test]
    fn bundle_candidates_include_local_target_bundle() {
        assert!(
            bundle_candidates()
                .iter()
                .any(|path| path.ends_with(Path::new("target/bundle")))
        );
    }

    #[test]
    fn options_require_one_nonempty_value() {
        let mut missing = vec!["read".to_owned(), "--selector".to_owned()];
        assert!(take_opt(&mut missing, "--selector").is_err());

        let mut next_option = vec!["--profile".to_owned(), "--private".to_owned()];
        assert!(take_opt(&mut next_option, "--profile").is_err());

        let mut empty = vec!["--page=".to_owned()];
        assert!(take_opt(&mut empty, "--page").is_err());

        let mut explicit_hyphen = vec!["--page=--titel".to_owned()];
        assert_eq!(
            take_opt(&mut explicit_hyphen, "--page").unwrap(),
            Some("--titel".into())
        );

        let mut duplicate = vec![
            "--page".to_owned(),
            "one".to_owned(),
            "--page=two".to_owned(),
        ];
        assert!(take_opt(&mut duplicate, "--page").is_err());

        let mut valid = vec![
            "read".to_owned(),
            "--selector".to_owned(),
            "main".to_owned(),
        ];
        assert_eq!(
            take_opt(&mut valid, "--selector").unwrap(),
            Some("main".into())
        );
        assert_eq!(valid, ["read"]);
    }

    fn page(id: &str, title: &str) -> Value {
        json!({"id": id, "title": title, "type": "page"})
    }

    #[test]
    fn internal_overlays_are_not_user_tabs() {
        let overlay = json!({
            "id": "internal",
            "title": "Oxyd Lesezeichen",
            "type": "page",
            "url": "data:text/html;base64,PGh0bWw+"
        });
        let ordinary_data_page = json!({
            "id": "user",
            "title": "Oxyd Lesezeichen",
            "type": "page",
            "url": "https://example.com/"
        });
        assert!(is_internal_overlay(&overlay));
        assert!(!is_internal_overlay(&ordinary_data_page));
        for title in [
            "Oxyd Lesezeichen-Stern",
            "Oxyd Tab-Leiste",
            "Oxyd Tabs-Menü",
        ] {
            let mut other = overlay.clone();
            other["title"] = json!(title);
            assert!(is_internal_overlay(&other));
        }
        let data = "data:text/html;base64,PGh0bWw+#settings";
        assert_eq!(super::display_url(data), data);
    }

    #[test]
    fn explicit_target_must_be_unambiguous() {
        let pages = vec![page("abcdef", "Suche"), page("abc123", "Suche")];
        assert!(select_explicit_target(&pages, "Suche").is_err());
        assert!(select_explicit_target(&pages, "abc").is_err());
        assert_eq!(
            select_explicit_target(&pages, "abc123").unwrap()["id"],
            "abc123"
        );
        let pages = vec![page("one", "Einzigartig"), page("two", "Suche")];
        assert_eq!(
            select_explicit_target(&pages, "Einzig").unwrap()["id"],
            "one"
        );
    }

    #[test]
    fn lifecycle_load_is_bound_to_the_new_loader() {
        let old = json!({"params": {"loaderId": "old", "name": "load"}});
        let current = json!({"params": {"loaderId": "new", "name": "load"}});
        let early = json!({"params": {"loaderId": "new", "name": "init"}});
        assert!(!navigation_load_matches(&old, "new"));
        assert!(navigation_load_matches(&current, "new"));
        assert!(!navigation_load_matches(&early, "new"));
    }

    #[test]
    fn editable_file_redirects_are_recognized() {
        assert!(is_editable_file_url("file:///tmp/Notiz.MD"));
        assert!(is_editable_file_url(
            "FILE:///tmp/Notiz.markdown?raw=1#teil"
        ));
        assert!(is_editable_file_url("file:///tmp/Notiz.txt"));
        assert!(is_editable_file_url("file:///tmp/Notiz%2Emd"));
        assert_eq!(percent_decode("Notiz%20%C3%A4"), "Notiz ä");
        assert_eq!(
            editable_file_name("file:///tmp/Notiz%20%C3%A4.md"),
            Some("Notiz ä.md".to_owned())
        );
        assert!(!is_editable_file_url("https://example.com/Notiz.md"));
        assert!(!is_editable_file_url("file:///tmp/video.mp4"));
        assert_eq!(
            super::display_url("data:text/html;base64,PGh0bWw+#editor-0123456789abcdef"),
            "Oxyd Editor"
        );
    }

    #[test]
    fn display_aliases_name_the_same_x_server() {
        assert!(same_display(":0", ":0.0"));
        assert!(same_display("unix:0", ":0.0"));
        assert!(!same_display(":0", ":1"));
        assert!(same_display(":99", ":99.0"));
    }

    #[test]
    fn process_identity_detects_pid_reuse_and_reboots() {
        let current = process_identity(std::process::id()).unwrap();
        assert!(identity_matches(&current, &current));

        let mut reused = current.clone();
        reused["start_time"] = json!(0);
        assert!(!identity_matches(&current, &reused));

        let mut rebooted = current.clone();
        rebooted["boot_id"] = json!("another-boot");
        assert!(!identity_matches(&current, &rebooted));
    }
}
