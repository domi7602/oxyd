//! Profildaten-Import: Cookies per CDP in ein Oxyd-Profil sowie Lesezeichen
//! und Verlauf direkt aus installierten Chromium-Profilen (Brave).
//!
//! Cookies werden nie selbst entschluesselt: Der Import laeuft ueber die
//! DevTools-Protokoll-APIs (`Storage.setCookies`) der laufenden headless
//! Sitzung, damit Chromium die Werte mit dem eigenen Profilschluessel
//! verschluesselt. Brave-Cookies sind seit Chromium 127 app-bound
//! verschluesselt und deshalb nur ueber einen Export aus Brave selbst
//! (z. B. Netscape-`cookies.txt` oder Cookie-Editor-JSON) lesbar.
//!
//! Lesezeichen und Verlauf liegen bei Brave unverschluesselt und werden
//! direkt aus dem Brave-Profil gelesen und in Oxyds Profildateien gemappt
//! (Lesezeichen/Ordner und Omnibox-Verlauf) sowie in Chromiums History-DB
//! (`chrome://history`) gemischt. Beide Browser muessen dafuer geschlossen
//! sein.
use super::{
    Cdp, cdp_ready, cmd_down, cmd_up, daemon_dir, no_positional, pick_target, take_flag,
    take_opt,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const IMPORT_USAGE: &str = "Nutzung: oxyd-cli import cookies --file <pfad> [--format auto|netscape|json] [--profile default] | oxyd-cli import brave [--data bookmarks,history] [--profile default] [--brave-user-data <pfad>] [--brave-profile Default] [--dry-run]";

/// Maximale Groesse der Importdateien (Cookies-Export, Bookmarks, History).
const INPUT_LIMIT: u64 = 16 * 1024 * 1024;
/// Oxyds Omnibox-Verlauf ist auf 200 Eintraege begrenzt (wie MAX_HISTORY).
const MAX_HISTORY: usize = 200;
/// Cookies pro `Storage.setCookies`-Aufruf (haelt CDP-Nachrichten klein).
const COOKIE_CHUNK: usize = 100;
/// Ordnerpfade: Hoechsttiefe und Segmentlaenge wie Oxyds Lesezeichenleiste.
const FOLDER_MAX_SEGMENTS: usize = 6;
const FOLDER_SEGMENT_MAX_CHARS: usize = 64;

pub(super) fn run(args: Vec<String>, port: u16, page: Option<String>) -> Result<(), String> {
    let mut args = args;
    let Some(sub) = args.first().cloned() else {
        return Err(IMPORT_USAGE.into());
    };
    args.remove(0);
    match sub.as_str() {
        "cookies" => cookies(args, port, page),
        "brave" => brave(args),
        other => Err(format!("unbekannter Import: {other} ({IMPORT_USAGE})")),
    }
}

// ---------------------------------------------------------------------------
// Cookies (CDP in ein Profil)
// ---------------------------------------------------------------------------

struct Cookie {
    name: String,
    value: String,
    domain: String,
    path: String,
    secure: bool,
    http_only: bool,
    same_site: Option<&'static str>,
    expires: Option<f64>,
    host_only: bool,
}

fn cookies(mut args: Vec<String>, port: u16, page: Option<String>) -> Result<(), String> {
    let file = take_opt(&mut args, "--file")?
        .ok_or("Nutzung: import cookies --file <pfad> [--format auto|netscape|json] [--profile default]")?;
    let format = take_opt(&mut args, "--format")?.unwrap_or_else(|| "auto".into());
    // Ohne --profile gilt Profil 'default' fuer eine neue Sitzung; eine
    // laufende Sitzung ohne explizites --profile wird aber unverändert als
    // Ziel uebernommen, sonst wuerde der Import sein eigenes Ziel verweigern.
    let explicit_profile = args.iter().any(|a| a == "--profile");
    let mut profile = take_opt(&mut args, "--profile")?.unwrap_or_else(|| "default".into());
    let bundle = take_opt(&mut args, "--bundle")?;
    no_positional(&args, "import cookies")?;
    validate_profile(&profile)?;
    if !matches!(format.as_str(), "auto" | "netscape" | "json") {
        return Err("--format: auto, netscape oder json".into());
    }

    let bytes = read_input(Path::new(&file))?;
    let text = String::from_utf8_lossy(&bytes);
    let parsed = match format.as_str() {
        "json" => parse_cookie_json(&text),
        "netscape" => parse_netscape(&text),
        _ => {
            if text.trim_start().starts_with(['[', '{']) {
                parse_cookie_json(&text)
            } else {
                parse_netscape(&text)
            }
        }
    };
    let total = parsed.len();
    if total == 0 {
        return Err("Keine gueltigen Cookies in der Datei gefunden.".into());
    }

    // Sitzung mit dem Zielprofil: laufende Sitzung uebernehmen (explizites
    // --profile muss passen), sonst eine eigene headless-Sitzung starten und
    // danach stoppen.
    let started_here = if cdp_ready(port) {
        match running_profile() {
            Some(running) => {
                if explicit_profile && running != profile {
                    return Err(format!(
                        "Laufende Sitzung auf Port {port} gehoert Profil '{running}' \
                         -- oxyd-cli down oder passenden --port angeben"
                    ));
                }
                profile = running;
                false
            }
            None => {
                return Err(format!(
                    "Laufende Sitzung auf Port {port} ist temporaer/privat \
                     -- oxyd-cli down oder passenden --port angeben"
                ));
            }
        }
    } else {
        let mut up_args = vec!["--profile".into(), profile.clone()];
        if let Some(bundle) = bundle {
            up_args.push("--bundle".into());
            up_args.push(bundle);
        }
        cmd_up(up_args, port)?;
        true
    };

    let result = set_cookies(port, page.as_deref(), &parsed);
    let session = if started_here {
        match cmd_down(port) {
            Ok(()) => "Sitzung beendet (Profil fuer das GUI frei)",
            Err(error) => {
                eprintln!("Warnung: Sitzung konnte nicht gestoppt werden: {error}");
                "Sitzung laeuft noch (oxyd-cli down)"
            }
        }
    } else {
        "Sitzung laeuft weiter"
    };
    let set = result?;
    println!("Cookies importiert: {set}/{total} in Profil '{profile}' ({session})");
    if set < total {
        eprintln!("{}/{} Cookies wurden vom Browser abgelehnt.", total - set, total);
    }
    Ok(())
}

/// Profilname der laufenden Sitzung aus mode.txt ("headless WxH, Profil: X").
fn running_profile() -> Option<String> {
    let mode = std::fs::read_to_string(daemon_dir().join("mode.txt")).ok()?;
    let line = mode.lines().next()?;
    let name = line.rsplit("Profil: ").next()?.trim();
    match name {
        "(temporär)" | "Privat" | "Privat mit Tor" | "" => None,
        other => Some(other.to_owned()),
    }
}

fn parse_netscape(text: &str) -> Vec<Cookie> {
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
            if !valid_cookie_name(parts[5]) || domain.is_empty() {
                return None;
            }
            Some(Cookie {
                name: parts[5].into(),
                value: parts[6].into(),
                domain: domain.into(),
                path: if path.is_empty() { "/".into() } else { path.into() },
                secure,
                http_only,
                same_site: None,
                expires: (expiry > 0).then_some(expiry as f64),
                host_only,
            })
        })
        .collect()
}

fn parse_cookie_json(text: &str) -> Vec<Cookie> {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|value| value.as_array().cloned())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let name = item.get("name")?.as_str()?;
                    let domain = item.get("domain")?.as_str()?.trim_start_matches('.');
                    if !valid_cookie_name(name) || domain.is_empty() {
                        return None;
                    }
                    let same_site = match item
                        .get("sameSite")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                    {
                        "no_restriction" | "None" | "none" => Some("None"),
                        "lax" | "Lax" => Some("Lax"),
                        "strict" | "Strict" => Some("Strict"),
                        _ => None,
                    };
                    let session = item.get("session").and_then(Value::as_bool).unwrap_or(false);
                    Some(Cookie {
                        name: name.into(),
                        value: item.get("value").and_then(Value::as_str).unwrap_or("").into(),
                        domain: domain.into(),
                        path: item
                            .get("path")
                            .and_then(Value::as_str)
                            .filter(|p| !p.is_empty())
                            .unwrap_or("/")
                            .into(),
                        secure: item.get("secure").and_then(Value::as_bool).unwrap_or(false),
                        http_only: item.get("httpOnly").and_then(Value::as_bool).unwrap_or(false),
                        same_site,
                        expires: (!session)
                            .then(|| item.get("expirationDate").and_then(Value::as_f64))
                            .flatten(),
                        host_only: item.get("hostOnly").and_then(Value::as_bool).unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn valid_cookie_name(name: &str) -> bool {
    !name.is_empty()
        && name.is_ascii()
        && !name.bytes().any(|b| b <= b' ' || b == 0x7f || b == b'=')
}

fn set_cookies(port: u16, page: Option<&str>, cookies: &[Cookie]) -> Result<usize, String> {
    let target = pick_target(port, page)?;
    let mut cdp = Cdp::connect(&target)?;
    let mut set = 0;
    for chunk in cookies.chunks(COOKIE_CHUNK) {
        let items: Vec<Value> = chunk.iter().map(cdp_cookie).collect();
        // Storage.setCookies ist die aktuelle API; aeltere CEF-Builds ohne
        // Storage-Domain laufen ueber Network.setCookies (gleiches Format).
        let result = match cdp.request("Storage.setCookies", json!({ "cookies": items })) {
            Ok(result) => result,
            Err(storage_error)
                if storage_error.contains("wasn't found")
                    || storage_error.contains("not found")
                    || storage_error.contains("Unknown method")
                    || storage_error.contains("Unrecognized") =>
            {
                cdp.request("Network.setCookies", json!({ "cookies": items }))
                    .map_err(|_| storage_error)?
            }
            Err(error) => return Err(error),
        };
        let failed = result
            .get("failedCookies")
            .and_then(Value::as_array)
            .map(|list| list.len())
            .unwrap_or(0);
        set += chunk.len().saturating_sub(failed);
    }
    Ok(set)
}

fn cdp_cookie(cookie: &Cookie) -> Value {
    let mut item = json!({
        "name": cookie.name,
        "value": cookie.value,
        "path": cookie.path,
    });
    if cookie.host_only {
        // url setzt ein Host-Only-Cookie fuer genau diese Domain.
        let scheme = if cookie.secure { "https" } else { "http" };
        item["url"] = json!(format!("{scheme}://{}{}", cookie.domain, cookie.path));
    } else {
        item["domain"] = json!(cookie.domain);
    }
    if cookie.secure {
        item["secure"] = json!(true);
    }
    if cookie.http_only {
        item["httpOnly"] = json!(true);
    }
    if let Some(same_site) = cookie.same_site {
        // SameSite=None ist ohne Secure ungueltig; Secure mitschreiben,
        // damit der Browser das Cookie nicht verwirft.
        if same_site == "None" && !cookie.secure {
            item["secure"] = json!(true);
        }
        item["sameSite"] = json!(same_site);
    }
    if let Some(expires) = cookie.expires {
        item["expires"] = json!(expires);
    }
    item
}

// ---------------------------------------------------------------------------
// Brave: Lesezeichen und Verlauf aus dem Profilordner
// ---------------------------------------------------------------------------

fn brave(mut args: Vec<String>) -> Result<(), String> {
    let profile = take_opt(&mut args, "--profile")?.unwrap_or_else(|| "default".into());
    // Explizites --brave-user-data zeigt auf ein gezielt gewaehltes Verzeichnis
    // (Kopie oder Testfixture): dort entfaellt der Brave-Laufzeitcheck.
    let explicit_user_data = args.iter().any(|a| a == "--brave-user-data");
    let brave_user_data = take_opt(&mut args, "--brave-user-data")?
        .map(PathBuf::from)
        .unwrap_or_else(default_brave_user_data);
    let brave_profile = take_opt(&mut args, "--brave-profile")?.unwrap_or_else(|| "Default".into());
    let data = take_opt(&mut args, "--data")?.unwrap_or_else(|| "bookmarks,history".into());
    let dry_run = take_flag(&mut args, "--dry-run");
    no_positional(&args, "import brave")?;
    validate_profile(&profile)?;
    let wants_bookmarks = data.split(',').any(|part| part.trim() == "bookmarks");
    let wants_history = data.split(',').any(|part| part.trim() == "history");
    if !wants_bookmarks && !wants_history {
        return Err("--data: bookmarks und/oder history".into());
    }

    let source = brave_user_data.join(&brave_profile);
    if !source.is_dir() {
        return Err(format!(
            "Brave-Profil nicht gefunden: {} (--brave-user-data/--brave-profile)",
            source.display()
        ));
    }
    if !explicit_user_data && process_running("brave.exe") {
        return Err(
            "Brave laeuft -- bitte zuerst beenden (Profil-Dateien sind nur geschlossen konsistent)"
                .into(),
        );
    }
    if process_running("oxyd.exe") {
        return Err(
            "Oxyd laeuft (GUI oder headless) -- fuer den Profildaten-Import beenden \
             (import cookies funktioniert auch bei laufendem Oxyd)"
                .into(),
        );
    }

    let config = config_dir()?;
    if wants_bookmarks {
        import_bookmarks(&source, &config, &profile, dry_run)?;
    }
    if wants_history {
        import_history(&source, &config, &profile, dry_run)?;
    }
    if dry_run {
        println!("Probelauf: keine Dateien geschrieben.");
    }
    Ok(())
}

fn default_brave_user_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("BraveSoftware")
        .join("Brave-Browser")
        .join("User Data")
}

fn config_dir() -> Result<PathBuf, String> {
    std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|base| PathBuf::from(base).join("Oxyd"))
        .ok_or_else(|| "APPDATA/USERPROFILE fehlt".to_string())
}

fn profile_dir(profile: &str) -> Result<PathBuf, String> {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|base| {
            PathBuf::from(base)
                .join("Oxyd")
                .join("profiles")
                .join(profile)
        })
        .ok_or_else(|| "LOCALAPPDATA/USERPROFILE fehlt".to_string())
}

// --- Lesezeichen -----------------------------------------------------------

/// Ein importiertes Lesezeichen: (Titel, URL, Ordnerpfad).
type BookmarkImport = (String, String, String);
/// Oxyds Lesezeichen: Eintraege (Titel, URL) plus Ordnerzuordnung (URL -> Pfad).
type BookmarkStores = (Vec<(String, String)>, HashMap<String, String>);

fn import_bookmarks(source: &Path, config: &Path, profile: &str, dry_run: bool) -> Result<(), String> {
    let source_file = source.join("Bookmarks");
    let bytes = read_input(&source_file)?;
    let parsed: Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Brave-Bookmarks JSON ungueltig: {e}"))?;
    let mut imported: Vec<BookmarkImport> = Vec::new();
    if let Some(roots) = parsed.get("roots") {
        if let Some(bar) = roots.get("bookmark_bar") {
            collect_bookmarks(bar, "", &mut imported);
        }
        if let Some(other) = roots.get("other") {
            collect_bookmarks(other, "Weitere", &mut imported);
        }
        if let Some(synced) = roots.get("synced") {
            collect_bookmarks(synced, "Mobile", &mut imported);
        }
    }
    if imported.is_empty() {
        println!("Lesezeichen: keine Eintraege in Brave gefunden.");
        return Ok(());
    }

    let bookmarks_path = config.join(format!("{profile}.bookmarks.json"));
    let folders_path = config.join(format!("{profile}.bookmark-folders.json"));
    let (mut entries, mut folders) = load_bookmark_stores(&bookmarks_path, &folders_path)?;

    let existing: HashSet<String> = entries.iter().map(|(_, url)| url.clone()).collect();
    let mut added = 0;
    let mut skipped = 0;
    let mut folder_count = 0;
    for (title, url, folder) in imported {
        if existing.contains(&url) {
            skipped += 1;
            continue;
        }
        // Nur neue URLs bekommen einen Ordner; bestehende Zuordnungen
        // bleiben unangetastet (leere Titel wie im GUI: URL als Titel).
        let title = if title.trim().is_empty() { url.clone() } else { title };
        if !folder.is_empty() && !folders.contains_key(&url) {
            folders.insert(url.clone(), folder.clone());
            folder_count += 1;
        }
        entries.push((title, url));
        added += 1;
    }

    println!(
        "Lesezeichen: {added} neu, {skipped} bereits vorhanden, {folder_count} Ordnerzuordnungen \
         (Quelle: {})",
        source_file.display()
    );
    if dry_run {
        return Ok(());
    }
    save_bookmark_stores(&bookmarks_path, &folders_path, &entries, &folders)
}

/// Laeuft Chromiums Bookmarks-Baum und mappt Ordner auf Oxyds
/// Schraegstrich-Pfade ("Weitere/Projekte").
fn collect_bookmarks(node: &Value, prefix: &str, out: &mut Vec<BookmarkImport>) {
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
                let sub = join_folder(prefix, name);
                collect_bookmarks(child, &sub, out);
            }
            _ => {}
        }
    }
}

/// Haengt ein Ordnersegment an den Pfad, mit Oxyds Normalisierung
/// (Segmentlaenge, Tiefe, keine Steuerzeichen). Ungueltige Segmente werden
/// wie im GUI verworfen; zu tiefe Stapel behalten die innersten Ebenen.
fn join_folder(prefix: &str, segment: &str) -> String {
    let segment = segment.trim();
    if segment.is_empty()
        || segment == "__new__"
        || segment.chars().any(char::is_control)
    {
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

fn load_bookmark_stores(
    bookmarks_path: &Path,
    folders_path: &Path,
) -> Result<BookmarkStores, String> {
    let entries = match read_input(bookmarks_path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| format!("Oxyd-Lesezeichen unlesbar: {e}"))?,
        Err(_) if !bookmarks_path.exists() => Vec::new(),
        Err(error) => return Err(error),
    };
    let folders = match read_input(folders_path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| format!("Oxyd-Lesezeichen-Ordner unlesbar: {e}"))?,
        Err(_) if !folders_path.exists() => HashMap::new(),
        Err(error) => return Err(error),
    };
    Ok((entries, folders))
}

/// Schreibt beide Lesezeichendateien unter deren Lock-Dateien und atomar,
/// genau wie die Lesezeichenleiste im Browser.
fn save_bookmark_stores(
    bookmarks_path: &Path,
    folders_path: &Path,
    entries: &[(String, String)],
    folders: &HashMap<String, String>,
) -> Result<(), String> {
    if let Some(parent) = bookmarks_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Ordner anlegen: {e}"))?;
    }
    // Lock a stable inode: the JSON file itself is replaced on each edit.
    let bookmarks_lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(bookmarks_path.with_extension("lock"))
        .and_then(|lock| lock.lock().map(|_| lock))
        .map_err(|e| format!("Lesezeichen-Sperre: {e}"))?;
    let folders_lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(folders_path.with_extension("lock"))
        .and_then(|lock| lock.lock().map(|_| lock))
        .map_err(|e| format!("Ordner-Sperre: {e}"))?;
    let entries_json = serde_json::to_vec_pretty(entries).map_err(|e| e.to_string())?;
    let folders_json = serde_json::to_vec_pretty(folders).map_err(|e| e.to_string())?;
    atomic_write(bookmarks_path, &entries_json)?;
    atomic_write(folders_path, &folders_json)?;
    drop(folders_lock);
    drop(bookmarks_lock);
    Ok(())
}

// --- Verlauf ---------------------------------------------------------------

/// Adresse aus Braves History-DB (Chromium-Zeit: Mikrosesekunden seit 1601).
struct BraveUrl {
    id: i64,
    url: String,
    title: String,
    typed_count: i64,
    last_visit_time: i64,
    visits: i64,
}

/// Besuch aus Braves History-DB (visit_time ebenfalls Chromium-Zeit).
struct BraveVisit {
    url_id: i64,
    visit_time: i64,
    transition: i64,
}

/// Eintrag in Oxyds Omnibox-Verlauf (Unix-Sekunden, wie omnibox.rs).
struct HistoryVisit {
    title: String,
    url: String,
    last_visit: u64,
    visits: u64,
}

fn import_history(source: &Path, config: &Path, profile: &str, dry_run: bool) -> Result<(), String> {
    let source_db = source.join("History");
    if !source_db.exists() {
        return Err(format!("Brave-History fehlt: {}", source_db.display()));
    }
    let (brave_urls, brave_visits) = read_brave_history(&source_db)?;

    // Oxyds Omnibox-Verlauf (JSON) befuellen: neueste zuerst, dedupliziert.
    let history_path = config.join(format!("{profile}.history.json"));
    let mut history: Vec<HistoryVisit> = match read_input(&history_path) {
        Ok(bytes) => parse_history(&bytes),
        Err(_) if !history_path.exists() => Vec::new(),
        Err(error) => return Err(error),
    };
    let existing: HashSet<String> = history.iter().map(|visit| visit.url.clone()).collect();
    let mut added = 0;
    let mut skipped = 0;
    for brave in &brave_urls {
        if existing.contains(&brave.url) {
            skipped += 1;
            continue;
        }
        let Some(unix) = chromium_time_to_unix(brave.last_visit_time) else {
            continue;
        };
        history.push(HistoryVisit {
            title: if brave.title.trim().is_empty() {
                brave.url.clone()
            } else {
                brave.title.clone()
            },
            url: brave.url.clone(),
            last_visit: unix,
            visits: brave.visits.max(1) as u64,
        });
        added += 1;
    }
    history.sort_unstable_by_key(|visit| std::cmp::Reverse(visit.last_visit));
    let total = history.len();
    history.truncate(MAX_HISTORY);
    println!(
        "Verlauf (Omnibox): {added} neu, {skipped} bereits vorhanden, \
         {total} gesamt, max. {MAX_HISTORY} behalten"
    );
    if !dry_run {
        let data =
            serde_json::to_vec_pretty(&history_json(&history)).map_err(|e| e.to_string())?;
        atomic_write(&history_path, &data)?;
        if total > MAX_HISTORY {
            eprintln!(
                "Hinweis: Omnibox-Verlauf wie im Browser auf {MAX_HISTORY} Eintraege begrenzt; \
                 alles Weitere nur in chrome://history."
            );
        }
    }

    // ... und Chromiums History-DB fuer chrome://history mischen.
    if dry_run {
        return Ok(());
    }
    let target_db = profile_dir(profile)?.join("Default").join("History");
    match merge_chromium_history(&target_db, &brave_urls, &brave_visits) {
        Ok((urls, visits)) => println!(
            "Verlauf (chrome://history): {urls} Adressen, {visits} Besuche eingefuegt \
             (Ziel: {})",
            target_db.display()
        ),
        Err(error) => eprintln!("Warnung: chrome://history nicht gemischt: {error}"),
    }
    Ok(())
}

/// Liest Braves urls/visits. Gefiltert wie Oxyds Verlauf (recovery::safe):
/// nur http/https ohne Zugangsdaten, keine Onion-Adressen, laengenbegrenzt.
fn read_brave_history(path: &Path) -> Result<(Vec<BraveUrl>, Vec<BraveVisit>), String> {
    let connection = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|e| format!("Brave-History oeffnen (Brave beendet?): {e}"))?;
    let mut urls = Vec::new();
    {
        let mut statement = connection
            .prepare(
                "SELECT id, url, title, typed_count, last_visit_time, visit_count FROM urls \
                 WHERE hidden = 0 ORDER BY last_visit_time DESC",
            )
            .map_err(|e| format!("Brave-History-Schema: {e}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok(BraveUrl {
                    id: row.get(0)?,
                    url: row.get(1)?,
                    title: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    typed_count: row.get(3)?,
                    last_visit_time: row.get(4)?,
                    visits: row.get(5)?,
                })
            })
            .map_err(|e| format!("Brave-History lesen: {e}"))?;
        for row in rows {
            let brave = row.map_err(|e| format!("Brave-History Zeile: {e}"))?;
            if safe_url(&brave.url) {
                urls.push(brave);
            }
        }
    }
    let mut visits = Vec::new();
    {
        let mut statement = connection
            .prepare("SELECT url, visit_time, transition FROM visits ORDER BY visit_time")
            .map_err(|e| format!("Brave-History-Schema: {e}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok(BraveVisit {
                    url_id: row.get(0)?,
                    visit_time: row.get(1)?,
                    transition: row.get(2)?,
                })
            })
            .map_err(|e| format!("Brave-Besuche lesen: {e}"))?;
        for row in rows {
            visits.push(row.map_err(|e| format!("Brave-Besuch Zeile: {e}"))?);
        }
    }
    Ok((urls, visits))
}

/// http/https ohne Zugangsdaten und ohne Onion-Host, laengenbegrenzt.
fn safe_url(url: &str) -> bool {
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
fn chromium_time_to_unix(microseconds: i64) -> Option<u64> {
    let seconds = microseconds.checked_div(1_000_000)?;
    let unix = seconds.checked_sub(11_644_473_600)?;
    (unix > 0).then_some(unix as u64)
}

fn parse_history(bytes: &[u8]) -> Vec<HistoryVisit> {
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|value| value.as_array().cloned())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    Some(HistoryVisit {
                        title: item.get("title")?.as_str()?.to_owned(),
                        url: item.get("url")?.as_str()?.to_owned(),
                        last_visit: item.get("last_visit")?.as_u64()?,
                        visits: item
                            .get("visits")
                            .and_then(Value::as_u64)
                            .unwrap_or(1)
                            .max(1),
                    })
                })
                .take(MAX_HISTORY)
                .collect()
        })
        .unwrap_or_default()
}

fn history_json(history: &[HistoryVisit]) -> Value {
    Value::Array(
        history
            .iter()
            .map(|visit| {
                json!({
                    "title": visit.title,
                    "url": visit.url,
                    "last_visit": visit.last_visit,
                    "visits": visit.visits,
                })
            })
            .collect(),
    )
}

/// Mischt Braves Adressen und Besuche in Chromiums History-DB: neue urls
/// plus deren visits (Originalzeitpunkte, from_visit-Ketten bewusst nicht
/// rekonstruiert), Adressen per exakter URL dedupliziert, in einer
/// Transaktion.
fn merge_chromium_history(
    target: &Path,
    brave_urls: &[BraveUrl],
    brave_visits: &[BraveVisit],
) -> Result<(usize, usize), String> {
    if !target.exists() {
        return Err("History-DB fehlt (Profil einmal per GUI oder up anlegen)".into());
    }
    let mut connection =
        rusqlite::Connection::open(target).map_err(|e| format!("History-DB oeffnen: {e}"))?;
    let schema_ok: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' \
             AND name IN ('urls','visits')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| format!("History-DB-Schema: {e}"))?;
    if schema_ok != 2 {
        return Err("History-DB-Schema ungueltig (urls/visits fehlen)".into());
    }
    let mut existing: HashSet<String> = HashSet::new();
    {
        let mut statement = connection
            .prepare("SELECT url FROM urls")
            .map_err(|e| format!("History lesen: {e}"))?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| format!("History lesen: {e}"))?;
        for row in rows {
            existing.insert(row.map_err(|e| format!("History Zeile: {e}"))?);
        }
    }

    let transaction = connection
        .transaction()
        .map_err(|e| format!("Transaktion: {e}"))?;
    let mut id_map: HashMap<i64, i64> = HashMap::new();
    let mut urls_added = 0;
    for brave in brave_urls {
        if existing.contains(&brave.url) {
            continue;
        }
        transaction
            .execute(
                "INSERT INTO urls (url, title, visit_count, typed_count, last_visit_time, hidden) \
                 VALUES (?1, ?2, ?3, ?4, ?5, 0)",
                rusqlite::params![
                    brave.url,
                    brave.title,
                    brave.visits.max(1),
                    brave.typed_count,
                    brave.last_visit_time
                ],
            )
            .map_err(|e| format!("History einfuegen: {e}"))?;
        id_map.insert(brave.id, transaction.last_insert_rowid());
        urls_added += 1;
    }
    let mut visits_added = 0;
    for visit in brave_visits {
        let Some(new_url_id) = id_map.get(&visit.url_id) else {
            continue;
        };
        transaction
            .execute(
                "INSERT INTO visits (url, visit_time, from_visit, transition) \
                 VALUES (?1, ?2, 0, ?3)",
                rusqlite::params![new_url_id, visit.visit_time, visit.transition],
            )
            .map_err(|e| format!("Besuch einfuegen: {e}"))?;
        visits_added += 1;
    }
    transaction
        .commit()
        .map_err(|e| format!("History-Transaktion: {e}"))?;
    Ok((urls_added, visits_added))
}

// ---------------------------------------------------------------------------
// Gemeinsame Helfer
// ---------------------------------------------------------------------------

fn validate_profile(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return Err("Profil: 1-64 Zeichen (a-z, A-Z, 0-9, _ oder -)".into());
    }
    Ok(())
}

fn read_input(path: &Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("{} nicht lesbar: {e}", path.display()))?;
    if meta.len() > INPUT_LIMIT {
        return Err(format!(
            "{} ist zu gross (max. {} Bytes)",
            path.display(),
            INPUT_LIMIT
        ));
    }
    std::fs::read(path).map_err(|e| format!("{} nicht lesbar: {e}", path.display()))
}

/// Atomar schreiben wie im Browser: tempfile im selben Ordner, dann ersetzen.
fn atomic_write(path: &Path, data: &[u8]) -> Result<(), String> {
    let temp = path.with_extension("import.tmp");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Ordner anlegen: {e}"))?;
    }
    std::fs::write(&temp, data).map_err(|e| format!("{} schreiben: {e}", temp.display()))?;
    match std::fs::rename(&temp, path) {
        Ok(()) => Ok(()),
        Err(rename_error) => {
            let _ = std::fs::remove_file(&temp);
            Err(format!("{} ersetzen: {rename_error}", path.display()))
        }
    }
}

/// Prueft, ob ein Prozess mit diesem Bildnamen laeuft (Toolhelp-Snapshot).
fn process_running(exe: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        };
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        if unsafe { Process32FirstW(snapshot, &mut entry) } != 0 {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                if name.eq_ignore_ascii_case(exe) {
                    found = true;
                    break;
                }
                if unsafe { Process32NextW(snapshot, &mut entry) } == 0 {
                    break;
                }
            }
        }
        unsafe { CloseHandle(snapshot) };
        found
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = exe;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netscape_zeilen_werden_vollstaendig_gemappt() {
        let text = "# Netscape HTTP Cookie File\n\
                    .example.com\tTRUE\t/\tTRUE\t1893456000\tsid\tabc=\n\
                    #HttpOnly_login.test\tFALSE\t/pfad\tFALSE\t0\tjs\tx y\n\
                    example.org\tfalse\t/\tTRUE\t0\tleer\t\n";
        let cookies = parse_netscape(text);
        assert_eq!(cookies.len(), 3);

        assert_eq!(cookies[0].domain, "example.com");
        assert!(!cookies[0].host_only);
        assert!(cookies[0].secure);
        assert_eq!(cookies[0].expires, Some(1_893_456_000.0));
        assert_eq!(cookies[0].same_site, None);

        // #HttpOnly_ markiert httpOnly, expiry 0 ist ein Session-Cookie.
        assert!(cookies[1].http_only);
        assert!(cookies[1].host_only);
        assert_eq!(cookies[1].path, "/pfad");
        assert_eq!(cookies[1].expires, None);

        // FALSE/false case-insensitiv, leere Werte sind gueltig.
        assert!(cookies[2].host_only);
        assert_eq!(cookies[2].value, "");
    }

    #[test]
    fn netscape_ungueltige_zeilen_werden_uebersprungen() {
        let text = "# Kommentar\n\
                    zu\twenig\tfelder\n\
                    \tTRUE\t/\tTRUE\t1\tname\twert\n\
                    .example.com\tTRUE\t/\tTRUE\tkeinzahl\ta\tb\n\
                    .example.com\tTRUE\t/\tTRUE\t1\tmit=gleich\ta\tb\n";
        assert!(parse_netscape(text).is_empty());
    }

    #[test]
    fn cookie_editor_json_wird_gemappt() {
        let text = r#"[
            {"name":"sid","value":"v1","domain":".example.com","path":"/",
             "secure":true,"httpOnly":true,"sameSite":"no_restriction",
             "hostOnly":false,"session":false,"expirationDate":1893456000.5},
            {"name":"kurz","value":"v2","domain":"a.test","session":true,
             "sameSite":"unspecified"}
        ]"#;
        let cookies = parse_cookie_json(text);
        assert_eq!(cookies.len(), 2);
        assert_eq!(cookies[0].same_site, Some("None"));
        assert_eq!(cookies[0].expires, Some(1_893_456_000.5));
        assert_eq!(cookies[1].same_site, None);
        assert_eq!(cookies[1].expires, None);
        assert_eq!(cookies[1].path, "/");
    }

    #[test]
    fn cdp_cookie_unterscheidet_host_und_domain_cookie() {
        let host_only = Cookie {
            name: "a".into(),
            value: "b".into(),
            domain: "x.test".into(),
            path: "/p".into(),
            secure: false,
            http_only: true,
            same_site: None,
            expires: Some(2.0),
            host_only: true,
        };
        let item = cdp_cookie(&host_only);
        assert_eq!(item["url"], "http://x.test/p");
        assert!(item.get("domain").is_none());
        assert_eq!(item["httpOnly"], true);
        assert_eq!(item["expires"], 2.0);

        let mut domain_cookie = host_only;
        domain_cookie.host_only = false;
        domain_cookie.secure = true;
        let item = cdp_cookie(&domain_cookie);
        assert_eq!(item["domain"], "x.test");
        assert!(item.get("url").is_none());
        assert_eq!(item["secure"], true);
    }

    #[test]
    fn samesite_none_bekommt_secure() {
        let cookie = Cookie {
            name: "a".into(),
            value: "b".into(),
            domain: "x.test".into(),
            path: "/".into(),
            secure: false,
            http_only: false,
            same_site: Some("None"),
            expires: None,
            host_only: false,
        };
        assert_eq!(cdp_cookie(&cookie)["secure"], true);
    }

    #[test]
    fn ordnerpfade_werden_normalisiert_und_begrenzt() {
        assert_eq!(join_folder("", "Arbeit"), "Arbeit");
        assert_eq!(join_folder("Arbeit", "Projekte"), "Arbeit/Projekte");
        // Ungueltige Segmente (leer, Steuerzeichen, reserviert) entfallen.
        assert_eq!(join_folder("Arbeit", "  "), "Arbeit");
        assert_eq!(join_folder("Arbeit", "\u{7}x"), "Arbeit");
        assert_eq!(join_folder("Arbeit", "__new__"), "Arbeit");
        // Sechs Segmente sind erlaubt, der siebte klemmt auf die innersten.
        assert_eq!(join_folder("a/b/c/d/e", "f"), "a/b/c/d/e/f");
        assert_eq!(join_folder("a/b/c/d/e/f", "g"), "b/c/d/e/f/g");
        assert!(join_folder("", "x").chars().count() <= FOLDER_SEGMENT_MAX_CHARS);
        let long: String = "l".repeat(100);
        assert_eq!(join_folder("", &long).chars().count(), FOLDER_SEGMENT_MAX_CHARS);
    }

    #[test]
    fn safe_url_liest_nur_web_adressen_ohne_geheimnisse() {
        assert!(safe_url("https://example.com/pfad?q=1"));
        assert!(safe_url("http://example.com:8080/"));
        assert!(!safe_url("https://nutzer:pass@example.com/"));
        assert!(!safe_url("https://beispiel.onion/"));
        assert!(!safe_url("https://x.onion:443/"));
        assert!(!safe_url("javascript:alert(1)"));
        assert!(!safe_url("file:///C:/geheim.txt"));
        assert!(!safe_url(&format!("https://example.com/{}", "a".repeat(8192))));
    }

    #[test]
    fn chromium_zeit_wird_umschlüsselt() {
        // 2023-11-14T22:13:20Z als Unix-Sekunden.
        let micros = (1_700_000_000i64 + 11_644_473_600) * 1_000_000;
        assert_eq!(chromium_time_to_unix(micros), Some(1_700_000_000));
        assert_eq!(chromium_time_to_unix(0), None);
        assert_eq!(chromium_time_to_unix(11_644_473_600 * 1_000_000), None);
    }

    #[test]
    fn brave_bookmarks_baum_wird_zu_ordnerpfaden() {
        let tree = serde_json::json!({
            "children": [
                {"type": "url", "name": "Seite", "url": "https://a.test/"},
                {"type": "url", "name": "Skript", "url": "javascript:alert(1)"},
                {"type": "url", "name": "", "url": "https://leer.test/"},
                {"type": "folder", "name": "Projekte", "children": [
                    {"type": "url", "name": "Rust", "url": "https://rust.test/"},
                    {"type": "folder", "name": "Tief", "children": [
                        {"type": "url", "name": "In", "url": "https://tief.test/"}
                    ]}
                ]}
            ]
        });
        let mut out = Vec::new();
        collect_bookmarks(&tree, "Weitere", &mut out);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0], ("Seite".into(), "https://a.test/".into(), "Weitere".into()));
        assert_eq!(out[1], ("".into(), "https://leer.test/".into(), "Weitere".into()));
        assert_eq!(
            out[2],
            ("Rust".into(), "https://rust.test/".into(), "Weitere/Projekte".into())
        );
        assert_eq!(
            out[3],
            ("In".into(), "https://tief.test/".into(), "Weitere/Projekte/Tief".into())
        );
    }

    #[test]
    fn verlauf_json_bleibt_kompatibel_und_begrenzt() {
        let mut visits: Vec<Value> = (0..MAX_HISTORY + 10)
            .map(|i| {
                json!({"title": format!("t{i}"), "url": format!("https://x{i}.test/"),
                       "last_visit": i as u64 + 1, "visits": 2})
            })
            .collect();
        visits.reverse();
        let bytes = serde_json::to_vec(&visits).unwrap();
        let parsed = parse_history(&bytes);
        assert_eq!(parsed.len(), MAX_HISTORY);
        assert_eq!(parsed[0].url, format!("https://x{}.test/", MAX_HISTORY + 9));
        assert_eq!(parsed[0].visits, 2);
        // Alte Dateien ohne visits zaehlen als ein Besuch.
        let legacy = serde_json::to_vec(&json!([
            {"title": "t", "url": "https://a.test/", "last_visit": 5}
        ]))
        .unwrap();
        assert_eq!(parse_history(&legacy)[0].visits, 1);
    }
}
