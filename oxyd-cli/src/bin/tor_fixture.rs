//! Lokales Tor-Fixture fuer Offline-Integrationstests (`tests/tor_offline.py`).
//!
//! Wird im Test als `tor.exe` in einem isolierten `OXYD_TOR_RUNTIME`-Ordner
//! abgelegt und von Oxyd ueber denselben Produktivcode gestartet wie echtes Tor:
//!   `<fixture> -f <torrc> --DataDirectory <dir> --__OwningControllerProcess <pid>`
//!
//! Eigenschaften:
//! - SOCKS5 (RFC 1928, CONNECT, IPv4/Domain/IPv6): Beantwortet HTTP-Anfragen selbst
//!   und baut NIEMALS ausgehende TCP-Verbindungen auf (100 % offline by design).
//!   Jeder CONNECT wird als `<atyp>\t<host>\t<port>` in `fixture-socks.log`
//!   protokolliert. Hosts mit Prefix `refused.` bekommen SOCKS-Fehler 0x05
//!   (Connection refused), um Fallbacks auf Direktverbindungen nachzuweisen.
//! - Tor Control Protocol auf Loopback mit echter Cookie-Authentifizierung
//!   (CookieAuthFile / ControlPortWriteToFile aus der torrc), `GETINFO` und
//!   `SIGNAL NEWNYM` (protokolliert in `fixture-newnym.log`).
//! - Schreibt `Opened Socks listener connection (ready) on 127.0.0.1:<port>` und
//!   `Bootstrapped ...` auf stdout, exakt wie echtes Tor gelesen von Oxyd.
//! - Ueberwacht `--__OwningControllerProcess` und beendet sich selbst, wenn der
//!   Supervisor-Prozess nicht mehr existiert (keine Waisenprozesse).

use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const COOKIE_LEN: usize = 32;
static LOG_LOCK: Mutex<()> = Mutex::new(());

struct TorrcPaths {
    control_port_file: PathBuf,
    cookie_file: PathBuf,
}

fn unquote(value: &str) -> &str {
    let v = value.trim();
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        &v[1..v.len() - 1]
    } else {
        v
    }
}

fn parse_torrc(content: &str) -> io::Result<TorrcPaths> {
    let mut control_port_file = None;
    let mut cookie_file = None;
    for raw in content.lines() {
        let line = raw.trim();
        if line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("ControlPortWriteToFile") {
            control_port_file = Some(PathBuf::from(unquote(rest)));
        } else if let Some(rest) = line.strip_prefix("CookieAuthFile") {
            cookie_file = Some(PathBuf::from(unquote(rest)));
        }
    }
    match (control_port_file, cookie_file) {
        (Some(control_port_file), Some(cookie_file)) => Ok(TorrcPaths {
            control_port_file,
            cookie_file,
        }),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "torrc ohne ControlPortWriteToFile oder CookieAuthFile",
        )),
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn html_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

fn append_line(path: &Path, line: &str) -> io::Result<()> {
    let _guard: MutexGuard<'_, ()> = LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    let entry = format!("{line}\n");
    file.write_all(entry.as_bytes())?;
    file.flush()
}

fn process_alive(pid: u32) -> bool {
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

fn spawn_owner_watchdog(owner_pid: u32) {
    thread::spawn(move || {
        let mut missing = 0u32;
        loop {
            thread::sleep(Duration::from_millis(750));
            if process_alive(owner_pid) {
                missing = 0;
            } else {
                missing += 1;
                if missing >= 2 {
                    std::process::exit(0);
                }
            }
        }
    });
}

fn read_exact_vec(stream: &mut TcpStream, len: usize) -> io::Result<Vec<u8>> {
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf)?;
    Ok(buf)
}

/// Antwortet auf SOCKS5-CONNECT selbst mit HTTP (oder verweigert bei `refused.`).
fn handle_socks(mut stream: TcpStream, log_dir: PathBuf) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    // Greeting: VER=5, NMETHODS, METHODS
    let head = match read_exact_vec(&mut stream, 2) {
        Ok(h) if h[0] == 5 => h,
        _ => return,
    };
    let nmethods = head[1] as usize;
    if nmethods == 0 || read_exact_vec(&mut stream, nmethods).is_err() {
        return;
    }
    if stream.write_all(&[5, 0]).is_err() {
        return;
    }

    // Request: VER, CMD, RSV, ATYP
    let req = match read_exact_vec(&mut stream, 4) {
        Ok(r) if r[0] == 5 => r,
        _ => return,
    };
    let cmd = req[1];
    let atyp = req[3];
    let host = match atyp {
        1 => match read_exact_vec(&mut stream, 4) {
            Ok(b) => Ipv4Addr::new(b[0], b[1], b[2], b[3]).to_string(),
            Err(_) => return,
        },
        3 => {
            let len = match read_exact_vec(&mut stream, 1) {
                Ok(l) => l[0] as usize,
                Err(_) => return,
            };
            match read_exact_vec(&mut stream, len) {
                Ok(b) => String::from_utf8_lossy(&b).into_owned(),
                Err(_) => return,
            }
        }
        4 => match read_exact_vec(&mut stream, 16) {
            Ok(b) => {
                let mut octets = [0u8; 16];
                octets.copy_from_slice(&b);
                Ipv6Addr::from(octets).to_string()
            }
            Err(_) => return,
        },
        _ => {
            // ATYP not supported (0x08)
            let _ = stream.write_all(&[5, 8, 0, 1, 0, 0, 0, 0, 0, 0]);
            return;
        }
    };
    let port_bytes = match read_exact_vec(&mut stream, 2) {
        Ok(p) => p,
        Err(_) => return,
    };
    let port = u16::from_be_bytes([port_bytes[0], port_bytes[1]]);

    if let Err(e) = append_line(
        &log_dir.join("fixture-socks.log"),
        &format!("{atyp}\t{host}\t{port}"),
    ) {
        eprintln!("fixture: SOCKS-Log fehlgeschlagen: {e}");
    }

    if cmd != 1 {
        // Nur CONNECT (1); z. B. UDP ASSOCIATE (3) mit 0x07 (Command not supported) ablehnen.
        let _ = stream.write_all(&[5, 7, 0, 1, 127, 0, 0, 1, 0, 0]);
        return;
    }

    let refused = host
        .trim_end_matches('.')
        .to_ascii_lowercase()
        .starts_with("refused.");
    if refused {
        // Connection refused (0x05)
        let _ = stream.write_all(&[5, 5, 0, 1, 127, 0, 0, 1, 0, 0]);
        let _ = stream.flush();
        return;
    }

    // Succeeded (0x00)
    if stream
        .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
        .and_then(|_| stream.flush())
        .is_err()
    {
        return;
    }

    // Kurzes Lese-Timeout: TLS-ClientHellos oder Nicht-HTTP einfach schliessen,
    // HTTP-Requests mit Fixture-HTML beantworten.
    let _ = stream.set_read_timeout(Some(Duration::from_millis(2000)));
    let mut buf = vec![0u8; 16 * 1024];
    let mut filled = 0usize;
    loop {
        match stream.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => {
                filled += n;
                let window = &buf[..filled];
                if window.windows(4).any(|w| w == b"\r\n\r\n") || filled == buf.len() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let request = &buf[..filled];
    let is_http = [
        b"GET ".as_slice(),
        b"POST ",
        b"HEAD ",
        b"PUT ",
        b"OPTIONS ",
        b"DELETE ",
        b"PATCH ",
    ]
    .iter()
    .any(|m| request.starts_with(m));
    if !is_http {
        return;
    }

    let first_line = String::from_utf8_lossy(request)
        .lines()
        .next()
        .unwrap_or_default()
        .to_string();
    let target = first_line.split_whitespace().nth(1).unwrap_or("/").to_string();
    let body = format!(
        "<!doctype html><html lang=\"de\"><head><meta charset=\"utf-8\">\
         <title>Fixture {}</title></head><body><main id=\"fixture\">\
         FIXTURE-OK host={} port={} atyp={} target={}</main></body></html>",
        html_escape(&host),
        html_escape(&host),
        port,
        atyp,
        html_escape(&target)
    );
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{}",
        body.len(),
        body
    );
    if stream.write_all(response.as_bytes()).and_then(|_| stream.flush()).is_ok() {
        // Half-close + kurzes Drain, damit Windows kein TCP-RST schickt, bevor der
        // Browser die Antwort gelesen hat.
        let _ = stream.shutdown(Shutdown::Write);
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        let mut sink = [0u8; 1024];
        let _ = stream.read(&mut sink);
    }
}

fn handle_control(stream: TcpStream, cookie_hex: String, log_dir: PathBuf) -> io::Result<()> {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut writer = stream.try_clone()?;
    let reader = BufReader::new(stream);
    let mut authed = false;

    for line in reader.lines() {
        let line = line?;
        let line = line.trim_end_matches(['\r', '\n']);
        if let Some(arg) = line.strip_prefix("AUTHENTICATE") {
            if arg.trim().eq_ignore_ascii_case(&cookie_hex) {
                authed = true;
                writer.write_all(b"250 OK\r\n")?;
            } else {
                authed = false;
                writer.write_all(b"515 Bad authentication\r\n")?;
            }
        } else if line == "QUIT" {
            writer.write_all(b"250 closing connection\r\n")?;
            break;
        } else if !authed {
            writer.write_all(b"514 Authentication required\r\n")?;
        } else if line == "SIGNAL NEWNYM" {
            append_line(&log_dir.join("fixture-newnym.log"), "NEWNYM")?;
            writer.write_all(b"250 OK\r\n")?;
        } else if line == "GETINFO version" {
            writer.write_all(b"250-version=0.4.9.18-offline-fixture\r\n250 OK\r\n")?;
        } else if line == "GETINFO status/bootstrap-phase" {
            writer.write_all(
                b"250-status/bootstrap-phase=NOTICE BOOTSTRAP PROGRESS=100 TAG=done SUMMARY=\"Fixture ready\"\r\n250 OK\r\n",
            )?;
        } else if line == "GETINFO circuit-status" {
            writer.write_all(
                b"250+circuit-status=\r\n1 BUILT $0123456789ABCDEF0123456789ABCDEF01234567~fixture\r\n.\r\n250 OK\r\n",
            )?;
        } else {
            writer.write_all(b"250 OK\r\n")?;
        }
        writer.flush()?;
    }
    Ok(())
}

fn run() -> io::Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut torrc_path: Option<PathBuf> = None;
    let mut owner_pid: Option<u32> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-f" => {
                let next = args
                    .get(i + 1)
                    .ok_or_else(|| io::Error::other("-f ohne Pfad"))?;
                torrc_path = Some(PathBuf::from(next));
                i += 2;
            }
            "--__OwningControllerProcess" => {
                let next = args
                    .get(i + 1)
                    .ok_or_else(|| io::Error::other("OwningControllerProcess ohne PID"))?;
                owner_pid = next.parse::<u32>().ok();
                i += 2;
            }
            _ => i += 1,
        }
    }

    let torrc_path = torrc_path.ok_or_else(|| io::Error::other("torrc (-f) fehlt"))?;
    let torrc = fs::read_to_string(&torrc_path)?;
    let paths = parse_torrc(&torrc)?;
    let log_dir = env::var_os("OXYD_TOR_FIXTURE_DIR")
        .map(PathBuf::from)
        .or_else(|| torrc_path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    fs::create_dir_all(&log_dir)?;

    // Cookie und Control-Port-Datei schreiben, BEVOR Oxyd den SOCKS-Port sieht.
    let now_nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let mut cookie = [0u8; COOKIE_LEN];
    let mut state = (now_nanos as u64) ^ ((std::process::id() as u64) << 32) ^ 0x9E37_79B9_7F4A_7C15;
    for b in &mut cookie {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *b = (state & 0xff) as u8;
    }
    let cookie_hex = hex_encode(&cookie);
    fs::write(&paths.cookie_file, cookie)?;

    let control_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let ctrl_port = control_listener.local_addr()?.port();
    fs::write(
        &paths.control_port_file,
        format!("PORT=127.0.0.1:{ctrl_port}\n"),
    )?;

    let socks_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let socks_port = socks_listener.local_addr()?.port();

    let log_for_control = log_dir.clone();
    thread::spawn(move || {
        for incoming in control_listener.incoming() {
            match incoming {
                Ok(stream) => {
                    let cookie_hex = cookie_hex.clone();
                    let dir = log_for_control.clone();
                    thread::spawn(move || {
                        let _ = handle_control(stream, cookie_hex, dir);
                    });
                }
                Err(_) => thread::sleep(Duration::from_millis(50)),
            }
        }
    });

    thread::spawn(move || {
        for incoming in socks_listener.incoming() {
            match incoming {
                Ok(stream) => {
                    let dir = log_dir.clone();
                    thread::spawn(move || handle_socks(stream, dir));
                }
                Err(_) => thread::sleep(Duration::from_millis(50)),
            }
        }
    });

    if let Some(pid) = owner_pid {
        spawn_owner_watchdog(pid);
    }

    // Erst Logzeilen ausgeben, wenn alle Listener gebunden und Dateien geschrieben sind.
    println!("Opened Socks listener connection (ready) on 127.0.0.1:{socks_port}");
    let _ = io::stdout().flush();
    println!("Bootstrapped 0% (starting): Starting");
    println!("Bootstrapped 50% (loading_descriptors): Loading relay descriptors");
    println!("Bootstrapped 100% (done): Done");
    let _ = io::stdout().flush();

    loop {
        thread::sleep(Duration::from_secs(3600));
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("oxyd-tor-fixture Fehler: {e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quoted_torrc_paths_with_spaces_and_slashes() {
        let cfg = "SocksPort auto\nControlPortWriteToFile \"C:/Temp dir/session/control_port\"\nCookieAuthFile \"C:/Temp dir/session/control_auth_cookie\"\n";
        let paths = parse_torrc(cfg).unwrap();
        assert_eq!(
            paths.control_port_file,
            PathBuf::from("C:/Temp dir/session/control_port")
        );
        assert_eq!(
            paths.cookie_file,
            PathBuf::from("C:/Temp dir/session/control_auth_cookie")
        );
        assert!(parse_torrc("SocksPort auto\n").is_err());
    }

    #[test]
    fn escapes_html_in_fixture_marker() {
        assert_eq!(html_escape("a<b>&\"c"), "a&lt;b&gt;&amp;&quot;c");
        assert_eq!(hex_encode(&[0x00, 0xab, 0xff]), "00abff");
    }
}
