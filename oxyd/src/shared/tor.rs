//! Tor-Laufzeitprüfung (Windows) und Tor Control Protocol (Cookie-Auth über
//! Loopback-TCP, `SIGNAL NEWNYM`, `GETINFO`). `tor.exe` wird aus dem
//! Runtime-Ordner oder dem `PATH` geladen, nicht automatisch heruntergeladen.

use std::env;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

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

/// Prüft, dass `tor.exe` im Runtime-Ordner oder im `PATH` vorhanden ist.
pub fn ensure_runtime(runtime: &Path, status: &impl Fn(&str)) -> io::Result<()> {
    if runtime.join("tor.exe").is_file() || system_tor_available() {
        return Ok(());
    }
    let _ = status;
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "tor.exe nicht gefunden: bitte in den Runtime-Ordner (OXYD_TOR_RUNTIME bzw. %LOCALAPPDATA%\\Oxyd\\runtime) oder in den PATH legen",
    ))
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
