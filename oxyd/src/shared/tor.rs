//! Tor-Laufzeitbereitstellung und Tor Control Protocol (Cookie-Auth über
//! Loopback-TCP, `SIGNAL NEWNYM`, `GETINFO`). `tor.exe` wird aus dem
//! Runtime-Ordner oder dem `PATH` geladen; fehlt er dort, lädt Oxyd auf Wunsch
//! (Standard, abschaltbar per `OXYD_TOR_NO_DOWNLOAD=1`) das offizielle
//! Tor Expert Bundle mit gepinntem SHA-256-Hash nach.

use sha2::{Digest, Sha256};
use std::env;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const TOR_BUNDLE_VERSION: &str = "16.0.4";
const TOR_BUNDLE_URL: &str =
    "https://dist.torproject.org/torbrowser/16.0.4/tor-expert-bundle-windows-x86_64-16.0.4.tar.gz";
/// Aus der GPG-signierten `sha256sums-signed-build.txt` von Tor 16.0.4
/// (Tor Browser Developers, Fingerprint EF6E286DDA85EA2A4BA7DE684E2C6E8793298290;
/// zusaetzlich gegen die direkte `.asc`-Signatur des Archivs verifiziert).
const TOR_BUNDLE_SHA256: &str =
    "a604c095282582fb7a466a47c945715f0ea148cbe8bbfe71a070970c702dbbd9";

/// Aufgelöste Transport-/Bridge-Konfiguration für die `torrc`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportConfig {
    pub label: &'static str,
    pub status_prefix: Option<&'static str>,
    pub torrc_snippet: String,
}

impl TransportConfig {
    fn direct() -> Self {
        Self {
            label: "direct",
            status_prefix: None,
            torrc_snippet: String::new(),
        }
    }
}

/// Bestimmt Transportmodus & `torrc`-Bridge-Zeilen aus `OXYD_TOR_TRANSPORT`:
/// `direct`, `snowflake`, `obfs4`, `meek`/`meek_lite` (liest `lyrebird` +
/// `pt_config.json` aus dem Tor Expert Bundle, mit Fallback auf `snowflake-client`).
pub fn resolve_transport(runtime: &Path, requested: Option<&str>) -> io::Result<TransportConfig> {
    let mode = requested
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();

    let legacy_snowflake = runtime.join(if cfg!(windows) {
        "snowflake-client.exe"
    } else {
        "snowflake-client"
    });
    let pt_dir = runtime.join("pluggable_transports");
    let lyrebird = pt_dir.join(if cfg!(windows) {
        "lyrebird.exe"
    } else {
        "lyrebird"
    });
    let pt_config_path = pt_dir.join("pt_config.json");

    match mode.as_str() {
        "direct" => Ok(TransportConfig::direct()),
        "" => {
            if legacy_snowflake.is_file() {
                return build_legacy_snowflake(&legacy_snowflake);
            }
            Ok(TransportConfig::direct())
        }
        "snowflake" => {
            if lyrebird.is_file()
                && pt_config_path.is_file()
                && let Ok(cfg) = build_lyrebird_transport(&lyrebird, &pt_config_path, "snowflake")
            {
                return Ok(cfg);
            }
            if legacy_snowflake.is_file() {
                return build_legacy_snowflake(&legacy_snowflake);
            }
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Snowflake-Transport nicht gefunden (weder lyrebird noch snowflake-client vorhanden)",
            ))
        }
        "obfs4" => build_lyrebird_transport(&lyrebird, &pt_config_path, "obfs4"),
        "meek" | "meek_lite" => build_lyrebird_transport(&lyrebird, &pt_config_path, "meek"),
        other => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Unbekannter OXYD_TOR_TRANSPORT='{other}' (erlaubt: direct, snowflake, obfs4, meek)"
            ),
        )),
    }
}

fn build_legacy_snowflake(transport: &Path) -> io::Result<TransportConfig> {
    let path = transport
        .to_str()
        .filter(|s| !s.contains(char::is_whitespace))
        .ok_or_else(|| io::Error::other("Ungültiger Snowflake-Pfad"))?;
    let mut snippet = format!("UseBridges 1\nClientTransportPlugin snowflake exec {path}\n");
    snippet.push_str(include_str!("../../resources/snowflake.conf"));
    Ok(TransportConfig {
        label: "snowflake",
        status_prefix: Some("Tor · Snowflake ·"),
        torrc_snippet: snippet,
    })
}

fn build_lyrebird_transport(
    lyrebird: &Path,
    pt_config_path: &Path,
    bridge_key: &str,
) -> io::Result<TransportConfig> {
    if !lyrebird.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("lyrebird fehlt: {}", lyrebird.display()),
        ));
    }
    let path = lyrebird
        .to_str()
        .filter(|s| !s.contains(char::is_whitespace))
        .ok_or_else(|| io::Error::other("Ungültiger lyrebird-Pfad"))?;
    let raw = fs::read_to_string(pt_config_path)?;
    let parsed: serde_json::Value = serde_json::from_str(&raw)?;
    let bridges = parsed["bridges"][bridge_key]
        .as_array()
        .filter(|arr| !arr.is_empty())
        .ok_or_else(|| {
            io::Error::other(format!(
                "Keine Bridges für '{bridge_key}' in pt_config.json gefunden"
            ))
        })?;
    let (label, status_prefix, transports) = match bridge_key {
        "obfs4" => ("obfs4", "Tor · obfs4 ·", "obfs4"),
        "meek" => ("meek_lite", "Tor · meek ·", "meek_lite"),
        "snowflake" => ("snowflake", "Tor · Snowflake ·", "snowflake"),
        _ => ("bridge", "Tor · Bridge ·", bridge_key),
    };
    let mut snippet =
        format!("UseBridges 1\nClientTransportPlugin {transports} exec {path}\n");
    for bridge in bridges {
        if let Some(line) = bridge.as_str() {
            snippet.push_str("Bridge ");
            snippet.push_str(line.trim());
            snippet.push('\n');
        }
    }
    Ok(TransportConfig {
        label,
        status_prefix: Some(status_prefix),
        torrc_snippet: snippet,
    })
}

/// Prüft, ob eine ausführbare `tor`-Binary im `PATH` liegt.
fn system_tor_available() -> bool {
    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path_var).any(|dir| {
        let candidate = dir.join("tor.exe");
        candidate.is_file()
    })
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

fn hidden_command(program: &str) -> Command {
    let mut cmd = super::command(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(Stdio::null());
    cmd
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if file_type.is_file() {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn install_atomic_files(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    // tor.exe zuletzt schreiben, damit is_file() nie eine halbfertige EXE meldet.
    let mut entries: Vec<_> = fs::read_dir(src)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name() == "tor.exe");
    for entry in entries {
        let file_type = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if file_type.is_dir() {
            install_atomic_files(&entry.path(), &target)?;
        } else if file_type.is_file() {
            let tmp_name = format!(
                ".oxyd-tmp-{}-{}.part",
                std::process::id(),
                target
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default()
            );
            let tmp_path = dst.join(tmp_name);
            fs::copy(entry.path(), &tmp_path)?;
            let mut renamed = false;
            for _ in 0..20 {
                match fs::rename(&tmp_path, &target) {
                    Ok(()) => {
                        renamed = true;
                        break;
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
            }
            if !renamed {
                let _ = fs::remove_file(&tmp_path);
                if !target.is_file() {
                    return Err(io::Error::other(format!(
                        "Konnte {} nicht in die Tor-Runtime verschieben",
                        target.display()
                    )));
                }
            }
        }
    }
    Ok(())
}

fn download_tor_bundle(runtime: &Path, status: &impl Fn(&str)) -> io::Result<()> {
    let parent = runtime
        .parent()
        .ok_or_else(|| io::Error::other("Ungültiger Tor-Runtime-Pfad"))?;
    fs::create_dir_all(parent)?;

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let stage = parent.join(format!(".tor-download-{}-{stamp}", std::process::id()));
    fs::create_dir_all(&stage)?;

    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(stage.clone());

    let archive = stage.join("tor-expert-bundle.tar.gz");
    status(&format!("Tor · Laufzeit {TOR_BUNDLE_VERSION} wird geladen (0 MB)…"));
    let mut child = hidden_command("curl.exe")
        .args([
            "-fSL",
            "--silent",
            "--show-error",
            "--retry",
            "2",
            "--max-time",
            "180",
            "--connect-timeout",
            "20",
            "-o",
        ])
        .arg(&archive)
        .arg(TOR_BUNDLE_URL)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| io::Error::other(format!("curl.exe fehlt oder fehlgeschlagen: {e}")))?;
    // Waehrend curl laeuft Status mit Fortschritt fortschreiben (Heartbeat fuer
    // `oxyd-cli up --tor`, damit langsamen Leitungen nicht der Stecker gezogen wird).
    let mut last_report = std::time::Instant::now() - Duration::from_secs(10);
    let mut last_mb: u64 = u64::MAX;
    let curl_status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if last_report.elapsed() >= Duration::from_secs(3) {
                    last_report = std::time::Instant::now();
                    let mb = fs::metadata(&archive).map(|m| m.len()).unwrap_or(0) / (1024 * 1024);
                    if mb != last_mb {
                        last_mb = mb;
                        status(&format!(
                            "Tor · Laufzeit {TOR_BUNDLE_VERSION} wird geladen ({mb} MB)…"
                        ));
                    }
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::other(format!("curl.exe Laufzeitfehler: {e}")));
            }
        }
    };
    if !curl_status.success() {
        let mut stderr = String::new();
        if let Some(mut pipe) = child.stderr.take() {
            let _ = pipe.read_to_string(&mut stderr);
        }
        return Err(io::Error::other(format!(
            "Download des Tor Expert Bundle fehlgeschlagen: {}",
            stderr.trim()
        )));
    }

    status("Tor · Prüfsumme wird verifiziert…");
    let digest = sha256_file(&archive)?;
    if digest != TOR_BUNDLE_SHA256 {
        return Err(io::Error::other(format!(
            "SHA-256-Abweichung beim Tor-Bundle (erwartet {TOR_BUNDLE_SHA256}, erhalten {digest})"
        )));
    }

    status("Tor · Laufzeit wird entpackt…");
    let extracted = stage.join("extracted");
    fs::create_dir_all(&extracted)?;
    let tar_output = hidden_command("tar.exe")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&extracted)
        .output()
        .map_err(|e| io::Error::other(format!("tar.exe fehlt oder fehlgeschlagen: {e}")))?;
    if !tar_output.status.success() {
        return Err(io::Error::other(format!(
            "Entpacken des Tor-Bundles fehlgeschlagen: {}",
            String::from_utf8_lossy(&tar_output.stderr).trim()
        )));
    }

    // Im Archiv liegt alles unter tor/ (inkl. pluggable_transports/), GeoIP unter data/.
    let tor_src = extracted.join("tor");
    if !tor_src.join("tor.exe").is_file() {
        return Err(io::Error::other("tor.exe fehlt im heruntergeladenen Archiv"));
    }
    let target_stage = stage.join("runtime");
    copy_dir_recursive(&tor_src, &target_stage)?;

    let data_src = extracted.join("data");
    if data_src.is_dir() {
        let data_dst = target_stage.join("data");
        fs::create_dir_all(&data_dst)?;
        for name in ["geoip", "geoip6"] {
            let src = data_src.join(name);
            if src.is_file() {
                fs::copy(&src, data_dst.join(name))?;
            }
        }
    }

    // Bestehenden Runtime-Ordner nicht pauschal loeschen (kann OXYD_TOR_RUNTIME des
    // Nutzers sein): nur atomar umbenennen, wenn er noch nicht existiert, sonst pro
    // Datei atomar (Temp + Rename, tor.exe zuletzt) hineinschreiben.
    if !runtime.exists() {
        match fs::rename(&target_stage, runtime) {
            Ok(()) => {}
            Err(_) => {
                // Parallel installiert: kein Blind-Copy-Fehler verschlucken; nur wenn
                // der Parallelprozess bereits eine vollstaendige tor.exe ablegte, ok.
                install_atomic_files(&target_stage, runtime)?;
            }
        }
    } else {
        install_atomic_files(&target_stage, runtime)?;
    }

    if !runtime.join("tor.exe").is_file() {
        return Err(io::Error::other("Tor-Laufzeit nach Installation nicht vorhanden"));
    }
    status("Tor · Laufzeit bereit");
    Ok(())
}

/// Stellt sicher, dass `tor.exe` im Runtime-Ordner oder im `PATH` vorhanden ist,
/// sonst lädt es das offizielle Tor Expert Bundle mit SHA-256-Prüfung nach.
pub fn ensure_runtime(runtime: &Path, status: &impl Fn(&str)) -> io::Result<()> {
    if runtime.join("tor.exe").is_file() || system_tor_available() {
        return Ok(());
    }
    if env::var("OXYD_TOR_NO_DOWNLOAD").as_deref() == Ok("1") {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "tor.exe nicht gefunden und OXYD_TOR_NO_DOWNLOAD=1 ist gesetzt",
        ));
    }
    download_tor_bundle(runtime, status)
}

/// Parst den Inhalt einer `ControlPortWriteToFile`-Datei (z. B. `PORT=127.0.0.1:41234`).
pub fn parse_control_port(content: &str) -> Option<u16> {
    for line in content.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("PORT=")
            && let Some((_, port_str)) = rest.rsplit_once(':')
                && let Ok(port) = port_str.trim().parse::<u16>() {
                    return Some(port);
                }
    }
    None
}

/// Extrahiert den Prozentwert aus `status/bootstrap-phase` (z. B. `PROGRESS=85`).
pub fn parse_bootstrap_percent(line: &str) -> Option<u8> {
    let (_, rest) = line.split_once("PROGRESS=")?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u8>().ok()
}

/// Ein schlanker Client für das Tor Control Protocol über Loopback-TCP.
pub struct TorControl {
    reader: BufReader<TcpStream>,
}

impl TorControl {
    pub fn connect(port: u16, cookie_path: &Path) -> io::Result<Self> {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3))?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        let mut client = Self {
            reader: BufReader::new(stream),
        };
        let cookie = fs::read(cookie_path)?;
        let hex = hex_encode(&cookie);
        let reply = client.command(&format!("AUTHENTICATE {hex}"))?;
        if !reply.starts_with("250") {
            return Err(io::Error::other(format!(
                "Tor-Control-Auth fehlgeschlagen: {reply}"
            )));
        }
        Ok(client)
    }

    pub fn command(&mut self, cmd: &str) -> io::Result<String> {
        let stream = self.reader.get_mut();
        stream.write_all(cmd.as_bytes())?;
        stream.write_all(b"\r\n")?;
        stream.flush()?;
        read_reply(&mut self.reader)
    }

    pub fn newnym(&mut self) -> io::Result<()> {
        let reply = self.command("SIGNAL NEWNYM")?;
        if reply.starts_with("250") {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "SIGNAL NEWNYM fehlgeschlagen: {reply}"
            )))
        }
    }

    pub fn get_info(&mut self, key: &str) -> io::Result<String> {
        let reply = self.command(&format!("GETINFO {key}"))?;
        parse_getinfo_value(&reply, key)
    }

    pub fn info_json(&mut self, transport: &str) -> serde_json::Value {
        let version = self.get_info("version").unwrap_or_default();
        let bootstrap = self
            .get_info("status/bootstrap-phase")
            .unwrap_or_default();
        let progress = parse_bootstrap_percent(&bootstrap);
        let circuits_raw = self.get_info("circuit-status").unwrap_or_default();
        let circuits: Vec<&str> = circuits_raw
            .lines()
            .filter(|l| !l.trim().is_empty())
            .collect();
        let built_circuits = circuits.iter().filter(|l| l.contains(" BUILT ")).count();
        serde_json::json!({
            "version": version.trim(),
            "transport": transport,
            "bootstrap_phase": bootstrap.trim(),
            "bootstrap_percent": progress,
            "built_circuits": built_circuits,
            "circuits": circuits,
        })
    }
}

fn read_reply<R: BufRead>(reader: &mut R) -> io::Result<String> {
    let mut out = String::new();
    let mut in_data = false;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Tor-Control-Verbindung geschlossen",
            ));
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if in_data {
            out.push_str(trimmed);
            out.push('\n');
            if trimmed == "." {
                in_data = false;
            }
            continue;
        }
        out.push_str(trimmed);
        out.push('\n');
        let bytes = trimmed.as_bytes();
        if bytes.len() >= 4 {
            match bytes[3] {
                b'+' => in_data = true,
                b'-' => {}
                b' ' => return Ok(out),
                _ => return Ok(out),
            }
        } else {
            return Ok(out);
        }
    }
}

fn parse_getinfo_value(reply: &str, key: &str) -> io::Result<String> {
    let prefix_single = format!("250-{key}=");
    let prefix_multi = format!("250+{key}=");
    let mut lines = reply.lines();
    while let Some(line) = lines.next() {
        if let Some(val) = line.strip_prefix(&prefix_single) {
            return Ok(val.to_owned());
        }
        if line.starts_with(&prefix_multi) {
            let mut body = String::new();
            for l in lines.by_ref() {
                if l == "." {
                    break;
                }
                body.push_str(l);
                body.push('\n');
            }
            return Ok(body.trim_end().to_owned());
        }
    }
    Err(io::Error::other(format!(
        "Unerwartete Antwort auf GETINFO {key}: {reply}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_encodes_bytes() {
        assert_eq!(hex_encode(&[0x00, 0x0a, 0xff]), "000aff");
    }

    #[test]
    fn sha256_file_hashes_known_content() {
        let dir = std::env::temp_dir().join(format!("oxyd-sha-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.bin");
        fs::write(&file, b"abc").unwrap();
        assert_eq!(
            sha256_file(&file).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_control_port_file() {
        assert_eq!(parse_control_port("PORT=127.0.0.1:41234\n"), Some(41234));
        assert_eq!(parse_control_port("PORT=[::1]:9051\r\n"), Some(9051));
        assert_eq!(parse_control_port("INVALID"), None);
    }

    #[test]
    fn parses_bootstrap_percent() {
        assert_eq!(
            parse_bootstrap_percent(
                "NOTICE BOOTSTRAP PROGRESS=85 TAG=ap_conn_done SUMMARY=\"Connected to a relay\""
            ),
            Some(85)
        );
        assert_eq!(parse_bootstrap_percent("NO PROGRESS HERE"), None);
    }

    #[test]
    fn parses_single_and_multiline_getinfo() {
        let single = "250-version=0.4.9.11\n250 OK\n";
        assert_eq!(parse_getinfo_value(single, "version").unwrap(), "0.4.9.11");

        let multi = "250+circuit-status=\n1 BUILT foo\n2 LAUNCHED bar\n.\n250 OK\n";
        assert_eq!(
            parse_getinfo_value(multi, "circuit-status").unwrap(),
            "1 BUILT foo\n2 LAUNCHED bar"
        );
    }

    #[test]
    fn reads_multiline_reply_until_final_250() {
        let data = b"250+circuit-status=\r\n1 BUILT abc\r\n.\r\n250 OK\r\n";
        let mut cursor = BufReader::new(&data[..]);
        let reply = read_reply(&mut cursor).unwrap();
        assert_eq!(
            parse_getinfo_value(&reply, "circuit-status").unwrap(),
            "1 BUILT abc"
        );
    }

    #[test]
    fn resolves_lyrebird_bridges_from_pt_config() {
        let base = env::temp_dir().join(format!("oxyd-tor-pt-test-{}", std::process::id()));
        let pt_dir = base.join("pluggable_transports");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&pt_dir).unwrap();
        let lyrebird = pt_dir.join(if cfg!(windows) {
            "lyrebird.exe"
        } else {
            "lyrebird"
        });
        fs::write(&lyrebird, b"").unwrap();
        fs::write(
            pt_dir.join("pt_config.json"),
            r#"{
                "bridges": {
                    "obfs4": ["obfs4 1.2.3.4:443 ABC cert=xyz iat-mode=0"],
                    "meek": ["meek_lite 192.0.2.20:80 url=https://example.invalid front=example.com"],
                    "snowflake": ["snowflake 192.0.2.3:80 DEF fingerprint=DEF"]
                }
            }"#,
        )
        .unwrap();

        assert_eq!(resolve_transport(&base, Some("direct")).unwrap().label, "direct");
        let obfs4 = resolve_transport(&base, Some("obfs4")).unwrap();
        assert_eq!(obfs4.label, "obfs4");
        assert!(obfs4.torrc_snippet.contains("ClientTransportPlugin obfs4 exec"));
        assert!(obfs4.torrc_snippet.contains("Bridge obfs4 1.2.3.4:443"));

        assert_eq!(resolve_transport(&base, Some("meek")).unwrap().label, "meek_lite");
        let meek = resolve_transport(&base, Some("meek_lite")).unwrap();
        assert_eq!(meek.label, "meek_lite");
        assert!(meek.torrc_snippet.contains("Bridge meek_lite 192.0.2.20:80"));

        let sf = resolve_transport(&base, Some("snowflake")).unwrap();
        assert_eq!(sf.label, "snowflake");
        assert!(sf.torrc_snippet.contains("Bridge snowflake 192.0.2.3:80"));

        assert!(resolve_transport(&base, Some("invalid_mode")).is_err());
        let _ = fs::remove_dir_all(&base);
    }
}
