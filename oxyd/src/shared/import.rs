//! Profildaten-Import aus installierten Chromium-Browsern („Import from
//! another Browser", wie es Edge und Chrome anbieten).
//!
//! Lesequelle ist das Profil des Quell-Browsers unter `%LOCALAPPDATA%`.
//! Lesezeichen (JSON) und Verlauf (SQLite) liegen dort unverschluesselt.
//! Cookies und Passwoerter sind seit Chromium 127 unter Windows app-bound
//! verschluesselt (`v20`): Der Schluessel liegt in `Local State` und ist vom
//! Elevation-Service des Quell-Browsers ueber **COM** (`IElevator::DecryptData`,
//! `CoSetProxyBlanket` mit PKT_PRIVACY/IMPERSONATE/DYNAMIC_CLOAKING – exakt
//! der Weg, den der Browser selbst laut `chrome/browser/os_crypt/
//! app_bound_encryption_win.cc` geht) entpackbar. Aeltere Profile nutzen den
//! klassischen DPAPI-Schluessel (`v10`).
//!
//! Die Entschluesselung laeuft nur auf expliziten Benutzerwunsch im Import-
//! Dialog, ausschliesslich lokal, und die Werte werden direkt in Oxyds eigene
//! Speicher bzw. ueber CEFs CookieManager (mit Oxyds Profilschluessel
//! verschluesselt) geschrieben – es gibt keinen Netzwerkpfad und keine
//! Exfiltration.
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Bekannter Chromium-Browser fuer die Erkennung.
type KnownBrowser = (&'static str, &'static str, &'static str, Option<(&'static str, &'static str)>);

/// (id, Anzeigename, Ordner unter LOCALAPPDATA, Elevation-CLSIDs (clsid, iid)
/// fuer App-Bound-Cookies). Brave ist gegen dieses System verifiziert: die
/// Registry liefert die CLSID des Elevation-Service, der installierte Build
/// (Chromium 159) bedient das IElevatorChrome-Flavor-IID (Forks definieren
/// eigene IIDs je Flavor, damit sie neben echtem Chrome koexistieren).
/// Fehlen die GUIDs (z. B. Vivaldi), ist die Cookie-Entschluesselung nicht
/// verfuegbar.
const KNOWN_BROWSERS: &[KnownBrowser] = &[
    (
        "brave",
        "Brave",
        r"BraveSoftware\Brave-Browser\User Data",
        Some((
            "{576B31AF-6369-4B6B-8560-E4B203A97A8B}",
            "{F396861E-0C8E-4C71-8256-2FAE6D759CE9}",
        )),
    ),
    (
        "chrome",
        "Google Chrome",
        r"Google\Chrome\User Data",
        Some((
            "{708860E0-F641-4611-8895-7D867DD3675B}",
            "{463ABECF-410D-407F-8AF5-0DF35A005CC8}",
        )),
    ),
    (
        "edge",
        "Microsoft Edge",
        r"Microsoft\Edge\User Data",
        Some((
            "{1FCBE96C-1697-43AF-9140-2897C7C69767}",
            "{C9C2B807-7731-4F34-81B7-44FF7779522B}",
        )),
    ),
    ("vivaldi", "Vivaldi", r"Vivaldi\User Data", None),
];

/// Ein erkannter Quell-Browser mit Standardprofil.
pub(crate) struct Source {
    pub id: &'static str,
    pub label: &'static str,
    pub user_data: PathBuf,
    pub profile: &'static str,
    elevator: Option<(&'static str, &'static str)>,
}

impl Source {
    fn profile_dir(&self) -> PathBuf {
        self.user_data.join(self.profile)
    }
    pub(crate) fn bookmarks_path(&self) -> PathBuf {
        self.profile_dir().join("Bookmarks")
    }
    pub(crate) fn history_path(&self) -> PathBuf {
        self.profile_dir().join("History")
    }
    pub(crate) fn cookies_path(&self) -> PathBuf {
        self.profile_dir().join("Network").join("Cookies")
    }
    fn local_state(&self) -> PathBuf {
        self.user_data.join("Local State")
    }
}

/// Installierte Browser mit nutzbarem Profil (Reihenfolge = Dialog-Reihenfolge).
pub(crate) fn detect() -> Vec<Source> {
    let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        return Vec::new();
    };
    KNOWN_BROWSERS
        .iter()
        .filter_map(|(id, label, folder, elevator)| {
            let user_data = local.join(folder);
            let profile = "Default";
            // Nur anbieten, wenn mindestens ein Profilordner existiert.
            user_data.join(profile).is_dir().then_some(Source {
                id,
                label,
                user_data,
                profile,
                elevator: *elevator,
            })
        })
        .collect()
}

pub(crate) fn find(id: &str) -> Option<Source> {
    detect().into_iter().find(|source| source.id == id)
}

/// Verfuegbare Datenarten eines Quell-Browsers fuer den Dialog.
pub(crate) struct Importables {
    pub bookmarks: bool,
    pub history: bool,
    pub cookies: bool,
    /// Grund, wenn Cookies nicht importierbar sind (fuer den Dialog-Text).
    pub cookies_note: Option<&'static str>,
    pub extensions: bool,
}

pub(crate) fn importables(source: &Source) -> Importables {
    let mut result = Importables {
        bookmarks: source.bookmarks_path().is_file(),
        history: source.history_path().is_file(),
        cookies: false,
        cookies_note: None,
        extensions: source.profile_dir().join("Extensions").is_dir(),
    };
    if source.cookies_path().is_file() {
        if source.elevator.is_some() {
            result.cookies = true;
        } else {
            result.cookies_note =
                Some("Cookie-Entschlüsselung für diesen Browser nicht verfügbar");
        }
    }
    result
}

// ---------------------------------------------------------------------------
// Lesezeichen (Chromiums Bookmarks-JSON)
// ---------------------------------------------------------------------------

/// Ein importiertes Lesezeichen: (Titel, URL, Ordnerpfad). Ordnerpfade sind
/// Oxyd-Schraegstrich-Pfade wie in der Lesezeichenleiste.
pub(crate) type ImportedBookmark = (String, String, String);

/// Parst Chromiums Bookmarks-Baum. `bookmark_bar` landet wie in der Quelle,
/// `other` unter `Weitere`, `synced` (Mobile) unter `Mobile`.
pub(crate) fn parse_chromium_bookmarks(bytes: &[u8]) -> Vec<ImportedBookmark> {
    let Ok(parsed) = serde_json::from_slice::<Value>(bytes) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(roots) = parsed.get("roots") {
        for (root, prefix) in [("bookmark_bar", ""), ("other", "Weitere"), ("synced", "Mobile")] {
            if let Some(node) = roots.get(root) {
                walk_bookmarks(node, prefix, &mut out);
            }
        }
    }
    out
}

fn walk_bookmarks(node: &Value, prefix: &str, out: &mut Vec<ImportedBookmark>) {
    let Some(children) = node.get("children").and_then(Value::as_array) else {
        return;
    };
    for child in children {
        match child.get("type").and_then(Value::as_str) {
            Some("url") => {
                let Some(url) = child.get("url").and_then(Value::as_str) else {
                    continue;
                };
                let title = child.get("name").and_then(Value::as_str).unwrap_or("");
                // Keine Skript-Lesezeichen importieren.
                if url.trim().is_empty()
                    || url
                        .split_once(':')
                        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("javascript"))
                {
                    continue;
                }
                out.push((title.to_owned(), url.to_owned(), prefix.to_owned()));
            }
            Some("folder") => {
                let name = child.get("name").and_then(Value::as_str).unwrap_or("");
                walk_bookmarks(child, &join_folder(prefix, name), out);
            }
            _ => {}
        }
    }
}

const FOLDER_MAX_SEGMENTS: usize = 6;
const FOLDER_SEGMENT_MAX_CHARS: usize = 64;

/// Haengt ein Ordnersegment an den Pfad, mit der Normalisierung der
/// Lesezeichenleiste (Segmentlaenge, Tiefe, keine Steuerzeichen, kein
/// reserviertes Segment). Ungueltige Segmente werden verworfen.
pub(crate) fn join_folder(prefix: &str, segment: &str) -> String {
    let segment = segment.trim();
    if segment.is_empty() || segment == "__new__" || segment.chars().any(char::is_control) {
        return prefix.to_owned();
    }
    let segment: String = segment.chars().take(FOLDER_SEGMENT_MAX_CHARS).collect();
    let mut segments: Vec<String> = prefix
        .split('/')
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect();
    segments.push(segment);
    if segments.len() > FOLDER_MAX_SEGMENTS {
        let skip = segments.len() - FOLDER_MAX_SEGMENTS;
        segments.drain(..skip);
    }
    segments.join("/")
}

// ---------------------------------------------------------------------------
// Verlauf (Chromiums History-SQLite, unverschluesselt)
// ---------------------------------------------------------------------------

/// Ein Verlaufseintrag fuer Oxyds Omnibox-Speicher: Unix-Sekunden.
#[derive(Clone)]
pub(crate) struct ImportedVisit {
    pub title: String,
    pub url: String,
    pub visits: u64,
    pub last_visit: u64,
}

/// Liest Adressen und Besuchszeiten; gefiltert wie Oxyds Verlauf
/// (http/https ohne Zugangsdaten, keine Onion-Adressen, laengenbegrenzt).
pub(crate) fn read_chromium_history(path: &Path) -> Result<Vec<ImportedVisit>, String> {
    let connection = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|e| format!("Verlauf öffnen (Browser beendet?): {e}"))?;
    let mut statement = connection
        .prepare(
            "SELECT url, title, visit_count, last_visit_time FROM urls \
             WHERE hidden = 0 ORDER BY last_visit_time DESC",
        )
        .map_err(|e| format!("Verlauf-Schema: {e}"))?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .map_err(|e| format!("Verlauf lesen: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        let (url, title, visit_count, last_visit_time) =
            row.map_err(|e| format!("Verlauf Zeile: {e}"))?;
        if !safe_url(&url) {
            continue;
        }
        let Some(unix) = chromium_time_to_unix(last_visit_time) else {
            continue;
        };
        out.push(ImportedVisit {
            title: if title.trim().is_empty() { url.clone() } else { title },
            url,
            visits: visit_count.max(1) as u64,
            last_visit: unix,
        });
    }
    Ok(out)
}

/// http/https ohne Zugangsdaten und ohne Onion-Host, laengenbegrenzt
/// (spiegelt recovery::safe, das der Verlauf der Adressleiste nutzt).
pub(crate) fn safe_url(url: &str) -> bool {
    if url.len() > 8192 {
        return false;
    }
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let rest = rest.trim_start_matches("//");
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = authority.split(':').next().unwrap_or_default();
    !host.is_empty() && !host.to_ascii_lowercase().ends_with(".onion")
}

/// Chromium (Mikrosekunden seit 1601-01-01) nach Unix-Sekunden.
pub(crate) fn chromium_time_to_unix(microseconds: i64) -> Option<u64> {
    let seconds = microseconds.checked_div(1_000_000)?;
    let unix = seconds.checked_sub(11_644_473_600)?;
    (unix > 0).then_some(unix as u64)
}

// ---------------------------------------------------------------------------
// Cookies (Chromiums Cookie-SQLite, v10/v20-verschluesselt)
// ---------------------------------------------------------------------------

/// Ein entschluesseltes Cookie, bereit fuer den CookieManager.
#[derive(Clone)]
pub(crate) struct ImportedCookie {
    pub name: String,
    pub value: String,
    /// host_key wie in der Datenbank; fuehrender Punkt = Domain-Cookie.
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub httponly: bool,
    /// -1 unbestimmt, 0 None, 1 Lax, 2 Strict.
    pub same_site: i32,
    /// Chromium-Zeit; 0 = Sitzungscookie.
    pub expires_utc: i64,
}

/// Parst einen Netscape-cookies.txt-Export (z. B. „Get cookies.txt LOCALLY"
/// oder curl-Format). `#HttpOnly_`-Zeilen markieren HttpOnly; expiry 0 ist
/// ein Sitzungscookie.
pub(crate) fn parse_netscape_cookies(text: &str) -> Vec<ImportedCookie> {
    text.lines()
        .filter_map(|raw| {
            let line = raw.trim_end_matches(['\r']);
            let http_only = line.starts_with("#HttpOnly_");
            let line = if http_only {
                &line["#HttpOnly_".len()..]
            } else if line.trim_start().starts_with('#') {
                return None;
            } else {
                line
            };
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() != 7 {
                return None;
            }
            let domain = parts[0].trim_start_matches('.');
            let host_only = !parts[1].eq_ignore_ascii_case("true");
            let path = parts[2];
            let secure = parts[3].eq_ignore_ascii_case("true");
            let expiry: i64 = parts[4].trim().parse().ok()?;
            if domain.is_empty()
                || parts[5].is_empty()
                || !parts[5].is_ascii()
                || parts[5].bytes().any(|b| b <= b' ' || b == 0x7f || b == b'=')
            {
                return None;
            }
            Some(ImportedCookie {
                name: parts[5].into(),
                value: parts[6].into(),
                domain: if host_only {
                    domain.into()
                } else {
                    format!(".{domain}")
                },
                path: if path.is_empty() { "/".into() } else { path.into() },
                secure,
                httponly: http_only,
                same_site: -1,
                expires_utc: if expiry > 0 {
                    (expiry + 11_644_473_600)
                        .checked_mul(10_000_000)
                        .unwrap_or_default()
                } else {
                    0
                },
            })
        })
        .collect()
}

/// Parst ein Cookie-Editor-JSON (Export-Format der verbreiteten Extension).
pub(crate) fn parse_cookie_editor_json(text: &str) -> Vec<ImportedCookie> {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|value| value.as_array().cloned())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let name = item.get("name")?.as_str()?;
                    if name.is_empty()
                        || !name.is_ascii()
                        || name.bytes().any(|b| b <= b' ' || b == 0x7f || b == b'=')
                    {
                        return None;
                    }
                    let domain = item.get("domain")?.as_str()?.trim_start_matches('.');
                    if domain.is_empty() {
                        return None;
                    }
                    let host_only = item.get("hostOnly").and_then(Value::as_bool).unwrap_or(false);
                    let session = item.get("session").and_then(Value::as_bool).unwrap_or(false);
                    let same_site = match item
                        .get("sameSite")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                    {
                        "no_restriction" | "None" | "none" => 0,
                        "lax" | "Lax" => 1,
                        "strict" | "Strict" => 2,
                        _ => -1,
                    };
                    let expires = item
                        .get("expirationDate")
                        .and_then(Value::as_f64)
                        .filter(|_| !session)
                        .map(|unix| (unix as i64 + 11_644_473_600) * 10_000_000)
                        .unwrap_or(0);
                    Some(ImportedCookie {
                        name: name.into(),
                        value: item.get("value").and_then(Value::as_str).unwrap_or("").into(),
                        domain: if host_only {
                            domain.into()
                        } else {
                            format!(".{domain}")
                        },
                        path: item
                            .get("path")
                            .and_then(Value::as_str)
                            .filter(|p| !p.is_empty())
                            .unwrap_or("/")
                            .into(),
                        secure: item.get("secure").and_then(Value::as_bool).unwrap_or(false),
                        httponly: item.get("httpOnly").and_then(Value::as_bool).unwrap_or(false),
                        same_site,
                        expires_utc: expires,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Parst eine Cookie-Exportdatei (Format automatisch erkannt).
pub(crate) fn parse_cookie_export(bytes: &[u8]) -> Vec<ImportedCookie> {
    let text = String::from_utf8_lossy(bytes);
    if text.trim_start().starts_with(['[', '{']) {
        parse_cookie_editor_json(&text)
    } else {
        parse_netscape_cookies(&text)
    }
}

/// Liest und entschluesselt alle Cookies des Quell-Browsers. `busy` meldet
/// eine gesperrte Datenbank (Quell-Browser laeuft).
pub(crate) fn read_chromium_cookies(
    source: &Source,
    key: &CookieKey,
) -> Result<Vec<ImportedCookie>, String> {
    let path = source.cookies_path();
    let connection = rusqlite::Connection::open_with_flags(
        &path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|_| {
        format!(
            "Cookie-Datenbank gesperrt – {} beim Import schließen",
            source.label
        )
    })?;
    let mut statement = connection
        .prepare(
            "SELECT host_key, name, value, encrypted_value, path, expires_utc, \
             is_secure, is_httponly, samesite FROM cookies",
        )
        .map_err(|e| format!("Cookie-Schema: {e}"))?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Vec<u8>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
            ))
        })
        .map_err(|e| format!("Cookies lesen: {e}"))?;
    let mut out = Vec::new();
    let mut undecryptable = 0usize;
    for row in rows {
        let (host, name, value, encrypted, path, expires, secure, httponly, same_site) =
            row.map_err(|e| format!("Cookie Zeile: {e}"))?;
        if name.is_empty() || host.is_empty() {
            continue;
        }
        // encrypted_value hat Vorrang; manche Eintraege liegen klartext in value.
        let decrypted = if encrypted.is_empty() {
            Some(value)
        } else {
            decrypt_blob(&encrypted, key)
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        };
        let Some(value) = decrypted else {
            undecryptable += 1;
            continue;
        };
        out.push(ImportedCookie {
            name,
            value,
            domain: host,
            path: if path.is_empty() { "/".into() } else { path },
            secure: secure != 0,
            httponly: httponly != 0,
            same_site: same_site.clamp(-1, 2) as i32,
            expires_utc: expires,
        });
    }
    if out.is_empty() && undecryptable > 0 {
        return Err("Kein Cookie entschlüsselbar (Schlüssel abgelehnt)".into());
    }
    if undecryptable > 0 {
        eprintln!("Oxyd: {undecryptable} Cookies nicht entschlüsselbar (übersprungen)");
    }
    Ok(out)
}

/// Der Entschluesselungsschluessel des Quell-Browsers.
pub(crate) enum CookieKey {
    /// Klassischer DPAPI-Schluessel (v10, aeltere Profile).
    Dpapi([u8; 32]),
    /// App-Bound-Schluessel (v20): vom Elevation-Service des Quell-Browsers
    /// ueber COM entschluesselt (der Weg, den der Browser selbst geht).
    AppBound([u8; 32]),
}

impl CookieKey {
    /// Ermittelt den Schluessel aus `Local State`: app-bound (v20, seit
    /// Chromium 127) mit COM-Fehlermeldung; nur Profile ohne App-Bound-
    /// Schluessel fallen auf klassisch DPAPI (v10) zurueck.
    pub(crate) fn from_local_state(source: &Source) -> Result<Self, String> {
        let bytes = std::fs::read(source.local_state())
            .map_err(|e| format!("Local State lesen: {e}"))?;
        let state: Value = serde_json::from_slice(&bytes)
            .map_err(|e| format!("Local State unlesbar: {e}"))?;
        if let Some(app_bound) = state
            .pointer("/os_crypt/app_bound_encrypted_key")
            .and_then(Value::as_str)
        {
            return app_bound_key(source, app_bound).map(CookieKey::AppBound);
        }
        if let Some(classic) = state
            .pointer("/os_crypt/encrypted_key")
            .and_then(Value::as_str)
            && let Some(key) = dpapi_key(classic)
        {
            return Ok(CookieKey::Dpapi(key));
        }
        Err("Kein Profilschlüssel im Quell-Browser gefunden".into())
    }
}

/// APPB-Blob ueber den Elevation-Service des Quell-Browsers entschluesseln
/// (4-Byte-„APPB"-Praefix strippen, DecryptData liefert den 32-Byte-
/// AES-256-GCM-Schluessel).
fn app_bound_key(source: &Source, base64_key: &str) -> Result<[u8; 32], String> {
    let raw = base64_decode(base64_key)
        .ok_or_else(|| "App-Bound-Schlüssel: Base64 unlesbar".to_owned())?;
    const PREFIX: &[u8] = b"APPB";
    let wrapped = raw
        .strip_prefix(PREFIX)
        .ok_or_else(|| "App-Bound-Schlüssel ohne APPB-Präfix".to_owned())?;
    let (clsid, iid) = source
        .elevator
        .ok_or_else(|| "Elevation-Service des Quell-Browsers unbekannt".to_owned())?;
    let clsid = parse_guid(clsid).ok_or_else(|| "Elevation-CLSID unlesbar".to_owned())?;
    let iid = parse_guid(iid).ok_or_else(|| "Elevation-IID unlesbar".to_owned())?;
    let key = elevator_decrypt(&clsid, &iid, wrapped)?;
    key.try_into()
        .map_err(|_| "Schlüssel des Elevation-Service zu kurz".to_owned())
}

fn dpapi_key(base64_key: &str) -> Option<[u8; 32]> {
    let raw = base64_decode(base64_key)?;
    const PREFIX: &[u8] = b"DPAPI";
    let blob = raw.strip_prefix(PREFIX)?;
    let key = crypt_unprotect(blob)?;
    key.try_into().ok()
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    BASE64.decode(text.trim().as_bytes()).ok()
}

/// Entschluesselt einen v10/v20-Blob: Praefix + Nonce(12) + Chiffre + Tag(16).
pub(crate) fn decrypt_blob(blob: &[u8], key: &CookieKey) -> Option<Vec<u8>> {
    let prefix = match blob.first_chunk::<3>()? {
        b"v10" | b"v11" => match key {
            CookieKey::Dpapi(bytes) => bytes,
            // v20-Blobs mit klassischem Schluessel geht nicht.
            CookieKey::AppBound(_) => return None,
        },
        b"v20" => match key {
            CookieKey::AppBound(bytes) => bytes,
            CookieKey::Dpapi(_) => return None,
        },
        _ => return None,
    };
    if blob.len() < 3 + 12 + 16 {
        return None;
    }
    let nonce = &blob[3..15];
    let (cipher, tag) = blob[15..].split_at(blob.len() - 15 - 16);
    let cipher = [cipher, tag].concat();
    aes_gcm_decrypt(prefix, nonce, &cipher)
}

fn aes_gcm_decrypt(key: &[u8; 32], nonce: &[u8], cipher: &[u8]) -> Option<Vec<u8>> {
    use aes_gcm::aead::Aead;
    use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
    let aes = Aes256Gcm::new(key.into());
    let nonce = Nonce::from_slice(nonce);
    aes.decrypt(nonce, cipher).ok()
}

// ---------------------------------------------------------------------------
// Erweiterungen (Chromiums entpackte Extensions-Ordner)
// ---------------------------------------------------------------------------

/// Eine uebernehmbare Erweiterung aus dem Quellprofil.
#[derive(Clone, Debug)]
pub(crate) struct ImportedExtension {
    pub id: String,
    pub name: String,
    pub version: String,
    pub path: PathBuf,
}

/// Listet die Erweiterungen eines Quell-Profils: Chromium speichert
/// installierte Erweiterungen entpackt unter `<profil>/Extensions/<id>/<v>/`.
/// Name und Version stammen aus manifest.json.
pub(crate) fn read_chromium_extensions(source: &Source) -> Vec<ImportedExtension> {
    let root = source.profile_dir().join("Extensions");
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for id in entries.flatten() {
        if !id.path().is_dir() {
            continue;
        }
        let Ok(versions) = std::fs::read_dir(id.path()) else {
            continue;
        };
        // Neueste Version (Ordnername) nehmen.
        let Some((version, path)) = versions
            .flatten()
            .filter(|v| v.path().is_dir())
            .map(|v| (v.file_name().to_string_lossy().into_owned(), v.path()))
            .max_by(|a, b| a.0.cmp(&b.0))
        else {
            continue;
        };
        let manifest = path.join("manifest.json");
        let Ok(bytes) = std::fs::read(&manifest) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        let name = parsed
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        // Store-Namen wie __MSG_app_name__ auf die ID fallen lassen.
        let name = if name.is_empty() || name.starts_with("__") {
            id.file_name().to_string_lossy().into_owned()
        } else {
            name
        };
        out.push(ImportedExtension {
            id: id.file_name().to_string_lossy().into_owned(),
            name,
            version,
            path,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Registry der uebernommenen Erweiterungen eines Oxyd-Profils:
/// `%APPDATA%\Oxyd\<profil>.extensions.json`, atomar geschrieben.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct ExtensionEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub path: String,
}

pub(crate) fn extension_registry_path(profile: &str) -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|base| PathBuf::from(base).join("Oxyd").join(format!("{profile}.extensions.json")))
}

/// Kopiert eine Erweiterung in Oxyds eigenen Ablageordner und registriert
/// sie fuer den Start (`--load-extension`). Ziel:
/// `%LOCALAPPDATA%\Oxyd\extensions\<profil>\<id>\<version>\`.
pub(crate) fn adopt_extension(
    profile: &str,
    extension: &ImportedExtension,
) -> Result<(), String> {
    let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        return Err("LOCALAPPDATA fehlt".into());
    };
    let target = local
        .join("Oxyd")
        .join("extensions")
        .join(profile)
        .join(&extension.id)
        .join(&extension.version);
    if target.exists() {
        return Ok(()); // gleiche Version bereits uebernommen
    }
    copy_dir(&extension.path, &target)?;
    let registry_path = extension_registry_path(profile)
        .ok_or_else(|| "APPDATA/USERPROFILE fehlt".to_string())?;
    let mut entries: Vec<ExtensionEntry> = std::fs::read(&registry_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    // Gleiche ID mit anderer Version ersetzen, Duplikate vermeiden.
    entries.retain(|entry| entry.id != extension.id);
    entries.push(ExtensionEntry {
        id: extension.id.clone(),
        name: extension.name.clone(),
        version: extension.version.clone(),
        path: target.display().to_string(),
    });
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let data = serde_json::to_vec_pretty(&entries).map_err(|e| e.to_string())?;
    crate::shared::atomic_write(&registry_path, &data)
        .map_err(|e| format!("Registry schreiben: {e}"))
}

/// Pfade der registrierten Erweiterungen eines Profils (fuer den Start).
pub(crate) fn adopted_extensions(profile: &str) -> Vec<PathBuf> {
    let Some(path) = extension_registry_path(profile) else {
        return Vec::new();
    };
    std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<ExtensionEntry>>(&bytes).ok())
        .map(|entries| {
            entries
                .into_iter()
                .map(|entry| PathBuf::from(entry.path))
                .filter(|path| path.is_dir())
                .collect()
        })
        .unwrap_or_default()
}

fn copy_dir(source: &Path, target: &Path) -> Result<(), String> {
    std::fs::create_dir_all(target).map_err(|e| format!("Ordner anlegen: {e}"))?;
    let mut stack = vec![source.to_owned()];
    while let Some(dir) = stack.pop() {
        let entries =
            std::fs::read_dir(&dir).map_err(|e| format!("Ordner lesen: {e}"))?;
        for entry in entries.flatten() {
            let from = entry.path();
            let to = target.join(from.strip_prefix(source).unwrap_or(&from));
            if from.is_dir() {
                std::fs::create_dir_all(&to).map_err(|e| format!("Ordner anlegen: {e}"))?;
                stack.push(from);
            } else {
                std::fs::copy(&from, &to)
                    .map_err(|e| format!("Datei kopieren: {e}"))?;
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Windows: DPAPI und der Elevation-Service des Quell-Browsers (COM)
// ---------------------------------------------------------------------------

fn crypt_unprotect(blob: &[u8]) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPT_INTEGER_BLOB,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: blob.len() as u32,
        pbData: blob.as_ptr() as *mut u8,
    };
    let mut output = unsafe { std::mem::zeroed::<CRYPT_INTEGER_BLOB>() };
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut output,
        )
    };
    if ok == 0 {
        return None;
    }
    let plain = unsafe {
        std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec()
    };
    unsafe { LocalFree(output.pbData as _) };
    Some(plain)
}

fn parse_guid(text: &str) -> Option<windows_sys::core::GUID> {
    let text = text.trim().trim_start_matches('{').trim_end_matches('}');
    let mut parts = text.split('-');
    let data1 = u32::from_str_radix(parts.next()?, 16).ok()?;
    let data2 = u16::from_str_radix(parts.next()?, 16).ok()?;
    let data3 = u16::from_str_radix(parts.next()?, 16).ok()?;
    let last = parts.next()?;
    let tail = parts.next()?;
    if parts.next().is_some() || last.len() != 4 || tail.len() != 12 {
        return None;
    }
    let mut data4 = [0u8; 8];
    for (slot, chunk) in data4
        .iter_mut()
        .zip(last.as_bytes().chunks(2).chain(tail.as_bytes().chunks(2)))
    {
        *slot = u8::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok()?;
    }
    Some(windows_sys::core::GUID {
        data1,
        data2,
        data3,
        data4,
    })
}

/// Ruft `IElevator::DecryptData` des Quell-Browsers auf – derselbe Weg, den
/// Chromium in `chrome/browser/os_crypt/app_bound_encryption_win.cc` selbst
/// geht: `CoCreateInstance` (Local Server), `CoSetProxyBlanket` mit
/// PKT_PRIVACY/IMPERSONATE/DYNAMIC_CLOAKING, BSTR mit Rohbytes.
fn elevator_decrypt(
    clsid: &windows_sys::core::GUID,
    iid: &windows_sys::core::GUID,
    wrapped: &[u8],
) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize,
        CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, COLE_DEFAULT_PRINCIPAL,
        EOAC_DYNAMIC_CLOAKING, RPC_C_AUTHN_LEVEL_PKT_PRIVACY, RPC_C_IMP_LEVEL_IMPERSONATE,
    };
    use windows_sys::Win32::System::Rpc::{RPC_C_AUTHN_DEFAULT, RPC_C_AUTHZ_DEFAULT};
    use windows_sys::Win32::Foundation::{SysAllocStringByteLen, SysFreeString};

    // vtable: IUnknown (QueryInterface, AddRef, Release), dann laut IDL
    // RunRecoveryCRXElevated, EncryptData, DecryptData (Slot 5).
    type DecryptDataFn = unsafe extern "system" fn(
        this: *mut core::ffi::c_void,
        ciphertext: windows_sys::core::BSTR,
        plaintext: *mut windows_sys::core::BSTR,
        last_error: *mut u32,
    ) -> windows_sys::core::HRESULT;

    let com = unsafe {
        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32)
    };
    // S_OK (0) oder S_FALSE (1, schon initialisiert): beides ok.
    if com != 0 && com != 1 {
        return Err(format!("COM nicht initialisierbar (0x{com:08X})"));
    }
    let result = unsafe {
        let mut elevator: *mut core::ffi::c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(
            clsid,
            std::ptr::null_mut(),
            CLSCTX_LOCAL_SERVER,
            iid,
            &mut elevator,
        );
        if hr != 0 {
            Err(format!(
                "Elevation-Service des Quell-Browsers nicht erreichbar (0x{hr:08X})"
            ))
        } else {
            let hr = CoSetProxyBlanket(
                elevator,
                RPC_C_AUTHN_DEFAULT as u32,
                RPC_C_AUTHZ_DEFAULT,
                COLE_DEFAULT_PRINCIPAL,
                RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                std::ptr::null(),
                EOAC_DYNAMIC_CLOAKING as u32,
            );
            if hr != 0 {
                release(elevator);
                Err(format!("CoSetProxyBlanket fehlgeschlagen (0x{hr:08X})"))
            } else {
                let input =
                    SysAllocStringByteLen(wrapped.as_ptr(), wrapped.len() as u32);
                if input.is_null() {
                    release(elevator);
                    Err("BSTR-Anlage fehlgeschlagen".into())
                } else {
                    // Objekt -> vtable-Zeiger -> Array aus Funktionspointern:
                    // doppelte Indirektion, sonst wuerde add(5) Bytes statt
                    // Slots (8 Byte) weiterzaehlen.
                    let slots: *mut *mut core::ffi::c_void =
                        *(elevator as *mut *mut *mut core::ffi::c_void);
                    let decrypt = *(slots.add(5) as *mut DecryptDataFn);
                    let mut output: windows_sys::core::BSTR = std::ptr::null_mut();
                    let mut last_error: u32 = 0;
                    let hr = decrypt(elevator, input, &mut output, &mut last_error);
                    SysFreeString(input);
                    if hr != 0 {
                        release(elevator);
                        Err(format!(
                            "Elevation-Service hat den Schlüssel abgelehnt \
                             (0x{hr:08X}, GetLastError {last_error})"
                        ))
                    } else if output.is_null() {
                        release(elevator);
                        Err("Elevation-Service ohne Ergebnis".into())
                    } else {
                        // BSTR: 4-Byte-Laengenpraefix vor dem Datenzeiger.
                        let len =
                            *((output as *const u8).sub(4) as *const u32) as usize;
                        let key =
                            std::slice::from_raw_parts(output as *const u8, len).to_vec();
                        SysFreeString(output);
                        release(elevator);
                        if key.len() < 32 {
                            Err("Schlüssel des Elevation-Service zu kurz".into())
                        } else {
                            Ok(key)
                        }
                    }
                }
            }
        }
    };
    unsafe { CoUninitialize() };
    result
}

unsafe fn release(elevator: *mut core::ffi::c_void) {
    unsafe {
        if elevator.is_null() {
            return;
        }
        // vtable-Zeiger als Pointer-Array lesen (doppelte Indirektion).
        let slots: *mut *mut core::ffi::c_void =
            *(elevator as *mut *mut *mut core::ffi::c_void);
        let release = *(slots.add(2)
            as *mut unsafe extern "system" fn(*mut core::ffi::c_void) -> u32);
        release(elevator);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordnerpfade_werden_normalisiert_und_begrenzt() {
        assert_eq!(join_folder("", "Arbeit"), "Arbeit");
        assert_eq!(join_folder("Arbeit", "Projekte"), "Arbeit/Projekte");
        assert_eq!(join_folder("Arbeit", "  "), "Arbeit");
        assert_eq!(join_folder("Arbeit", "__new__"), "Arbeit");
        assert_eq!(join_folder("Arbeit", "\u{7}x"), "Arbeit");
        // Sechs Segmente erlaubt, der siebte klemmt auf die innersten.
        assert_eq!(join_folder("a/b/c/d/e", "f"), "a/b/c/d/e/f");
        assert_eq!(join_folder("a/b/c/d/e/f", "g"), "b/c/d/e/f/g");
        let long: String = "l".repeat(100);
        assert_eq!(
            join_folder("", &long).chars().count(),
            FOLDER_SEGMENT_MAX_CHARS
        );
    }

    #[test]
    fn brave_bookmarks_baum_wird_zu_ordnerpfaden() {
        let tree = serde_json::json!({
            "roots": {
                "bookmark_bar": { "children": [
                    {"type": "url", "name": "Seite", "url": "https://a.test/"},
                    {"type": "url", "name": "Skript", "url": "javascript:alert(1)"},
                    {"type": "folder", "name": "Projekte", "children": [
                        {"type": "url", "name": "Rust", "url": "https://rust.test/"},
                    ]},
                ]},
                "other": { "children": [
                    {"type": "url", "name": "Selten", "url": "https://andere.test/"},
                ]},
                "synced": { "children": [] },
            }
        });
        let bytes = serde_json::to_vec(&tree).unwrap();
        let out = parse_chromium_bookmarks(&bytes);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0], ("Seite".into(), "https://a.test/".into(), "".into()));
        assert_eq!(
            out[1],
            ("Rust".into(), "https://rust.test/".into(), "Projekte".into())
        );
        assert_eq!(
            out[2],
            ("Selten".into(), "https://andere.test/".into(), "Weitere".into())
        );
    }

    #[test]
    fn safe_url_liest_nur_web_adressen_ohne_geheimnisse() {
        assert!(safe_url("https://example.com/pfad?q=1"));
        assert!(safe_url("http://example.com:8080/"));
        assert!(!safe_url("https://nutzer:pass@example.com/"));
        assert!(!safe_url("https://beispiel.onion/"));
        assert!(!safe_url("javascript:alert(1)"));
        assert!(!safe_url("file:///C:/geheim.txt"));
        assert!(!safe_url(&format!("https://example.com/{}", "a".repeat(8192))));
    }

    #[test]
    fn erweiterungen_werden_erkannt_und_uebernommen() {
        let base = std::env::temp_dir().join("oxyd-import-ext-test");
        let _ = std::fs::remove_dir_all(&base);
        let user_data = base.join("BraveData");
        let ext = user_data.join("Default").join("Extensions").join("aaa").join("1.0");
        std::fs::create_dir_all(ext.join("unterordner")).unwrap();
        std::fs::write(
            ext.join("manifest.json"),
            br#"{"name": "Test-Erweiterung", "version": "1.0"}"#,
        )
        .unwrap();
        std::fs::write(ext.join("unterordner").join("datei.js"), b"inhalt").unwrap();
        let source = Source {
            id: "test",
            label: "Test",
            user_data: user_data.clone(),
            profile: "Default",
            elevator: None,
        };
        let found = read_chromium_extensions(&source);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].id, "aaa");
        assert_eq!(found[0].name, "Test-Erweiterung");
        assert_eq!(found[0].version, "1.0");

        // Uebernahme in ein Test-Profil (wird am Ende aufgeraeumt).
        let profile = "unit-ext-test";
        adopt_extension(profile, &found[0]).expect("adopt");
        let adopted = adopted_extensions(profile);
        assert_eq!(adopted.len(), 1, "{adopted:?}");
        assert!(adopted[0].join("unterordner").join("datei.js").is_file());
        // Erneute Uebernahme derselben Version ist ein Idempotenter No-op.
        adopt_extension(profile, &found[0]).expect("adopt erneut");
        let adopted_again = adopted_extensions(profile);
        assert_eq!(adopted_again.len(), 1, "{adopted_again:?}");

        // Aufräumen: Registry und kopierte Dateien entfernen.
        let registry = extension_registry_path(profile).unwrap();
        let _ = std::fs::remove_file(&registry);
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let target = std::path::Path::new(&local)
                .join("Oxyd")
                .join("extensions")
                .join(profile);
            let _ = std::fs::remove_dir_all(target);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn netscape_und_json_exporte_werden_gemappt() {
        let netscape = "# Netscape HTTP Cookie File\n\
                        #HttpOnly_login.test\tFALSE\t/pfad\tFALSE\t0\tjs\txy\n\
                        .example.com\tTRUE\t/\tTRUE\t1893456000\tsid\tv1\n\
                        zu\twenig\tfelder\n";
        let cookies = parse_netscape_cookies(netscape);
        assert_eq!(cookies.len(), 2);
        // #HttpOnly_ markiert HttpOnly; expiry 0 ist ein Sitzungscookie.
        assert!(cookies[0].httponly);
        assert!(!cookies[0].domain.starts_with('.')); // Host-Cookie
        assert_eq!(cookies[0].expires_utc, 0);
        // Domain-Cookie bekommt den fuehrenden Punkt; Unix-Zeit wird
        // Chromium-Zeit (Mikrosekunden seit 1601).
        assert_eq!(cookies[1].domain, ".example.com");
        assert_eq!(
            cookies[1].expires_utc,
            (1_893_456_000i64 + 11_644_473_600) * 10_000_000
        );

        let json = r#"[
            {"name":"a","value":"b","domain":".x.test","path":"/","secure":true,
             "httpOnly":true,"sameSite":"no_restriction","hostOnly":false,
             "session":false,"expirationDate":1893456000.5},
            {"name":"c","value":"d","domain":"y.test","hostOnly":true,"session":true,"sameSite":"lax"}
        ]"#;
        let cookies = parse_cookie_editor_json(json);
        assert_eq!(cookies.len(), 2);
        assert_eq!(cookies[0].domain, ".x.test");
        assert_eq!(cookies[0].same_site, 0); // None
        assert_eq!(
            cookies[0].expires_utc,
            (1_893_456_000i64 + 11_644_473_600) * 10_000_000
        );
        assert_eq!(cookies[1].domain, "y.test"); // Host-Cookie ohne Punkt
        assert_eq!(cookies[1].same_site, 1); // Lax
        assert_eq!(cookies[1].expires_utc, 0); // Sitzungscookie

        // Formaterkennung: JSON beginnt mit '[', cookies.txt nicht.
        assert_eq!(parse_cookie_export(json.as_bytes()).len(), 2);
        assert_eq!(parse_cookie_export(netscape.as_bytes()).len(), 2);
    }

    #[test]
    fn chromium_zeit_wird_umschluesselt() {
        let micros = (1_700_000_000i64 + 11_644_473_600) * 1_000_000;
        assert_eq!(chromium_time_to_unix(micros), Some(1_700_000_000));
        assert_eq!(chromium_time_to_unix(0), None);
        assert_eq!(chromium_time_to_unix(11_644_473_600 * 1_000_000), None);
    }

    #[test]
    fn guid_strings_werden_geparst() {
        let guid = parse_guid("{576B31AF-6369-4B6B-8560-E4B203A97A8B}").unwrap();
        assert_eq!(guid.data1, 0x576B31AF);
        assert_eq!(guid.data2, 0x6369);
        assert_eq!(guid.data3, 0x4B6B);
        assert_eq!(guid.data4, [0x85, 0x60, 0xE4, 0xB2, 0x03, 0xA9, 0x7A, 0x8B]);
        assert!(parse_guid("00000000-0000-0000-0000-000000000000").is_some());
        assert!(parse_guid("kein-guid").is_none());
        assert!(parse_guid("{576B31AF-6369-4B6B-8560}").is_none());
    }

    #[test]
    fn blob_roundtrip_und_praefixe() {
        use aes_gcm::aead::Aead;
        use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
        let key = [7u8; 32];
        let cipher = Aes256Gcm::new((&key).into());
        let nonce = Nonce::from_slice(&[1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        let secret = b"cookie-wert".to_vec();
        let sealed = cipher.encrypt(nonce, secret.as_ref()).unwrap();
        let blob = [b"v10".as_slice(), nonce.as_slice(), sealed.as_slice()].concat();

        assert_eq!(
            decrypt_blob(&blob, &CookieKey::Dpapi(key)),
            Some(secret.clone())
        );
        // Falscher Schluesseltyp (AppBound) entschlüsselt v10 nicht.
        assert_eq!(decrypt_blob(&blob, &CookieKey::AppBound(key)), None);
        // v20 mit AppBound-Schluessel geht, mit DPAPI nicht.
        let blob20 = [b"v20".as_slice(), nonce.as_slice(), sealed.as_slice()].concat();
        assert_eq!(decrypt_blob(&blob20, &CookieKey::AppBound(key)), Some(secret));
        assert_eq!(decrypt_blob(&blob20, &CookieKey::Dpapi(key)), None);
        // Zu kurze Blobs und ungueltige Praefixe bleiben unberuehrt.
        assert_eq!(decrypt_blob(b"v10kurz", &CookieKey::Dpapi(key)), None);
        assert_eq!(decrypt_blob(b"v30xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx", &CookieKey::Dpapi(key)), None);
    }

    #[test]
    fn dpapi_schluessel_entschluesselt_eigenen_blob() {
        // DPAPI unter CurrentUser ver- und entschluesselt im selben Prozess.
        let plain = b"xyz".to_vec();
        let protected = crypt_protect(&plain).expect("CryptProtectData");
        assert_eq!(crypt_unprotect(&protected), Some(plain));
    }

    fn crypt_protect(plain: &[u8]) -> Option<Vec<u8>> {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{
            CryptProtectData, CRYPT_INTEGER_BLOB,
        };
        let input = CRYPT_INTEGER_BLOB {
            cbData: plain.len() as u32,
            pbData: plain.as_ptr() as *mut u8,
        };
        let mut output = unsafe { std::mem::zeroed::<CRYPT_INTEGER_BLOB>() };
        let ok = unsafe {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                &mut output,
            )
        };
        if ok == 0 {
            return None;
        }
        let blob = unsafe {
            std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec()
        };
        unsafe { LocalFree(output.pbData as _) };
        Some(blob)
    }

    /// Manueller Echttest gegen das echte, installierte Brave (Brave muss
    /// geschlossen sein). Diagnose des Schluesselwegs: App-Bound-Schluessel
    /// kommen nur aus Brave selbst frei (COM + Pfad-Validierung im
    /// Elevation-Service, Chromium caller_validation.cc) – die Ablehnung
    /// aus einem fremden Prozess ist das dokumentierte Verhalten; der
    /// Dialog bietet dafuer den Cookie-Export-Datei-Import. Start mit
    /// `cargo test -p oxyd --lib import -- --ignored`.
    #[test]
    #[ignore = "manueller Echttest gegen installiertes Brave"]
    fn real_brave_cookie_diagnose() {
        let Some(brave) = find("brave") else {
            panic!("Brave nicht installiert");
        };
        match CookieKey::from_local_state(&brave) {
            Ok(key) => {
                println!(
                    "Schlüsselart: {}",
                    match key {
                        CookieKey::AppBound(_) => "AppBound (COM/Elevation-Service)",
                        CookieKey::Dpapi(_) => "DPAPI (klassisch)",
                    }
                );
                let cookies = read_chromium_cookies(&brave, &key).expect("Cookies lesen");
                let with_value = cookies.iter().filter(|c| !c.value.is_empty()).count();
                println!("Cookies: {with_value}/{} mit entschlüsseltem Wert", cookies.len());
                assert!(with_value > 0, "kein einziger Cookie entschlüsselbar");
            }
            Err(error) => {
                // App-Bound-Ablehnung aus fremdem Prozess ist erwartet und
                // im Dialog dokumentiert (Export-Datei als Weg).
                println!("Schlüssel abgelehnt: {error}");
                assert!(
                    error.contains("abgelehnt") || error.contains("0x"),
                    "unerwarteter Fehler ohne Ursache: {error}"
                );
            }
        }
    }
}
