//! Rust port of the [`cefsimple`](https://github.com/chromiumembedded/cef/tree/master/tests/cefsimple) example.

use cef::*;

pub mod adblock;
pub mod adblock_resources;
pub mod chrome;
pub mod cdp;
pub mod control;
pub mod icons;
pub mod import;
pub mod mods;
pub mod resources;
pub mod session;
pub mod simple_app;
pub mod simple_handler;
pub mod theme;
pub mod tor;
pub mod win_dialogs;

pub struct Library;

/// Vorbereitung fuer externe Helfer (curl.exe, PowerShell, Tor, ...).
pub(crate) fn command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    std::process::Command::new(program)
}

/// Schreibt Browser-Zustand atomar: neue Temp-Datei mit `create_new` (kein
/// Symlink-Folgen) im Zielverzeichnis, fsync, rename. Die Datei erbt die ACL
/// des Benutzerprofil-Verzeichnisses. Ein Symlink am Zielpfad wird durch die
/// neue Datei ersetzt, nicht befolgt.
pub(crate) fn atomic_write(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;

    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("Zielpfad ohne Verzeichnis"))?;
    std::fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("oxyd");
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let mut last_error = None;
    for attempt in 0..32u32 {
        let temp = parent.join(format!(
            ".{name}.{}.{nonce}.{attempt}.tmp",
            std::process::id()
        ));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        let mut file = match options.open(&temp) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                last_error = Some(error);
                continue;
            }
            Err(error) => return Err(error),
        };
        let result = file.write_all(data).and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = result {
            let _ = std::fs::remove_file(&temp);
            return Err(error);
        }
        if let Err(error) = std::fs::rename(&temp, path) {
            let _ = std::fs::remove_file(&temp);
            return Err(error);
        }
        return Ok(());
    }
    Err(last_error.unwrap_or_else(|| std::io::Error::other("Keine temporaere Datei verfuegbar")))
}

/// Liest eine Zustandsdatei nur bis `max_bytes`. Zu grosse, fehlende oder
/// nicht-regulaere Dateien liefern `None`, ohne den Inhalt unbegrenzt in den
/// Speicher zu laden (schuetzt vor kaputten/aufgeblaehten Profildateien).
pub(crate) fn read_bounded(path: &std::path::Path, max_bytes: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max_bytes {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut data = Vec::with_capacity(meta.len() as usize);
    file.take(max_bytes + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= max_bytes).then_some(data)
}

/// Baut aus eingebettetem HTML eine data:-URL (base64 + URL-Encoding).
/// Damit braucht die Startseite keine Scheme-Registrierung und keine Dateien
/// zur Laufzeit.
pub fn html_data_url(html: &str) -> String {
    let encoded = CefString::from(&base64_encode(Some(html.as_bytes())));
    let encoded = CefString::from(&uriencode(Some(&encoded), 0)).to_string();
    format!("data:text/html;base64,{encoded}")
}

#[allow(dead_code)]
pub fn load_cef() -> Library {
    // Initialize the CEF API version.
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    Library
}

/// Positional argument passed by a desktop launcher or the command line.
/// Search terms still belong in the address bar, not in process arguments.
pub fn positional_url(value: &str) -> Option<String> {
    if value.starts_with('-') || value.chars().any(char::is_control) {
        return None;
    }
    let path = std::path::PathBuf::from(value);
    if !path.is_absolute() {
        if let Ok(url) = url::Url::parse(value) {
            return matches!(url.scheme(), "http" | "https" | "file" | "about")
                .then(|| url.to_string());
        }
        // Relative Dateipfade nicht gegen das CWD aufloesen: CEFs bootstrap.exe
        // setzt das Arbeitsverzeichnis vor RunWinMain auf den Programmordner,
        // wodurch sonst fremde Dateien aus dem Bundle geoeffnet wuerden.
        return None;
    }
    url::Url::from_file_path(path)
        .ok()
        .map(|url| url.to_string())
}

/// Headless (windowless OSR) gewuenscht? Per OXYD_HEADLESS=1 oder --headless.
/// Wird auch vom CLI gesetzt; der Browser Prozess bekommt dann
/// `--ozone-platform=headless` und rendert ohne Fenster.
pub fn headless_requested(cmd_line: &CommandLine) -> bool {
    let from_env = std::env::var("OXYD_HEADLESS")
        .map(|v| !v.is_empty() && v != "0")
        .unwrap_or(false);
    from_env || cmd_line.has_switch(Some(&CefString::from("headless"))) != 0
}

/// Einheitliche Erkennung in CEF-Callbacks. Dort ist die globale
/// Kommandozeile verfügbar und `--headless` muss genauso wirken wie das
/// Umgebungsflag. `OXYD_HEADLESS=0` bedeutet ausdrücklich Desktopmodus.
pub fn headless_active() -> bool {
    command_line_get_global().is_some_and(|command_line| headless_requested(&command_line))
}

#[allow(dead_code)]
pub fn config_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|base| std::path::PathBuf::from(base).join("Oxyd"))
}

pub fn data_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|base| std::path::PathBuf::from(base).join("Oxyd"))
}

pub fn run_main(sandbox_info: *mut u8) -> i32 {
    // Wie in CEFs cefsimple_win.cc zuerst execute_process mit sandbox_info
    // aufrufen: Kindprozesse (--type=...) laufen dort und liefern >= 0 zurueck.
    // api_hash initialisiert den libcef_dll_wrapper VOR execute_process
    // (sonst schlagen CefApp-Callbacks mit "invalid version -1" fehl).
    let _library = load_cef();
    let args = cef::args::Args::new();
    let mut app = simple_app::SimpleApp::new();
    let ret = execute_process(Some(args.as_main_args()), Some(&mut app), sandbox_info);
    if ret >= 0 {
        return ret;
    }
    assert_eq!(ret, -1, "cannot execute browser process");
    let Some(cmd_line) = args.as_cmd_line() else {
        return 1;
    };
    println!("launch browser process");
    if headless_requested(&cmd_line) {
        println!("headless active: windowless OSR");
    }

    session::init_profile(&cmd_line);

    // Uebernommene Erweiterungen brauchen die OS-Kommandozeile des Browser-
    // prozesses (CEF ohne Load-Extension-API): einmal unsichtbar neu starten,
    // bevor Fenster oder Profil angelegt werden. Der gestartete Nachfolger
    // wartet zuvor auf das Ende dieses Prozesses (ProcessSingleton).
    session::wait_for_relaunch_parent(&cmd_line);
    if session::relaunch_with_extensions(&cmd_line) {
        return 0;
    }

    // Auch bei leerem cache_path kann CEF Default/ unter root_cache_path
    // anlegen. Ein unbenannter Agent braucht deshalb einen eigenen Cache.
    let temporary;
    let cache_dir = if let Some(root) = session::root() {
        root.join("cef")
    } else if let Some(name) = session::profile() {
        let base = data_dir().expect("Profil benötigt LOCALAPPDATA oder USERPROFILE");
        assert!(base.is_absolute());
        base.join("profiles").join(name)
    } else {
        temporary = session::temporary().expect("Temporäres Agentenprofil");
        temporary.cef_path()
    };
    let mut dirs = std::fs::DirBuilder::new();
    dirs.recursive(true);
    dirs.create(&cache_dir)
        .expect("Cannot create Oxyd cache directory");

    let cache_dir = cache_dir.to_str().expect("Invalid cache path");
    let settings = Settings {
        // Sandbox ist nur aktiv, wenn bootstrap.exe sandbox_info geliefert hat.
        no_sandbox: if sandbox_info.is_null() { 1 } else { 0 },
        root_cache_path: CefString::from(cache_dir),
        cache_path: CefString::from(if session::profile().is_some() {
            cache_dir
        } else {
            ""
        }),
        persist_session_cookies: (session::profile().is_some() && chrome::persist_session_cookies())
            as i32,
        // Seiten ohne eigene Hintergrundfarbe rechnen mit einer weißen Fläche.
        // Das Fenster-Theme darf den Kontrast ihres Textes nicht verändern.
        background_color: 0xffff_ffff,
        windowless_rendering_enabled: headless_requested(&cmd_line) as _,
        ..Default::default()
    };
    if initialize(
        Some(args.as_main_args()),
        Some(&settings),
        Some(&mut app),
        sandbox_info,
    ) != 1
    {
        return get_exit_code();
    }

    run_message_loop();
    shutdown();
    0
}

#[cfg(test)]
mod tests {
    use super::positional_url;

    #[test]
    fn read_bounded_rejects_oversized_files_and_directories() {
        let dir = std::env::temp_dir().join(format!(
            "oxyd-bounded-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("small.json");
        std::fs::write(&small, b"{\"ok\":true}").unwrap();
        assert_eq!(super::read_bounded(&small, 1024).unwrap(), b"{\"ok\":true}");
        assert!(super::read_bounded(&small, 4).is_none());
        // Grosse Datei ohne grosse Allokation im Test.
        let large = dir.join("large.json");
        let file = std::fs::File::create(&large).unwrap();
        file.set_len(1024 * 1024 + 1).unwrap();
        assert!(super::read_bounded(&large, 1024 * 1024).is_none());
        assert!(super::read_bounded(&dir, 1024 * 1024).is_none());
        assert!(super::read_bounded(&dir.join("fehlt"), 1024).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn atomic_write_replaces_existing_files_and_symlinks() {
        let dir = std::env::temp_dir().join(format!(
            "oxyd-atomic-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("state.json");
        std::fs::write(&target, b"alt").unwrap();
        super::atomic_write(&target, b"neu").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"neu");

        // Symlink am Ziel wird ersetzt, nicht befolgt (falls Symlink-Rechte bestehen).
        let outside = dir.join("outside.txt");
        std::fs::write(&outside, b"geheim").unwrap();
        std::fs::remove_file(&target).unwrap();
        match std::os::windows::fs::symlink_file(&outside, &target) {
            Ok(()) => {
                super::atomic_write(&target, b"ersetzt").unwrap();
                assert_eq!(std::fs::read(&outside).unwrap(), b"geheim");
                assert_eq!(std::fs::read(&target).unwrap(), b"ersetzt");
                assert!(std::fs::symlink_metadata(&target).unwrap().file_type().is_file());
            }
            Err(error) if error.raw_os_error() == Some(1314) => {
                std::fs::write(&target, b"neu").unwrap();
                super::atomic_write(&target, b"ersetzt").unwrap();
                assert_eq!(std::fs::read(&target).unwrap(), b"ersetzt");
            }
            Err(error) => panic!("Symlink-Anlage fehlgeschlagen: {error}"),
        }

        // Keine Temp-Dateien bleiben liegen.
        let leftovers = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftovers, 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn positional_arguments_accept_uris_and_file_paths() {
        assert_eq!(
            positional_url("https://example.com"),
            Some("https://example.com/".to_owned())
        );
        assert_eq!(
            positional_url("about:blank"),
            Some("about:blank".to_owned())
        );
        let (path, expected) = (r"C:\Temp\Oxyd Test.html", "file:///C:/Temp/Oxyd%20Test.html");
        assert_eq!(positional_url(path), Some(expected.to_owned()));
    }

    #[test]
    fn positional_arguments_reject_searches_and_active_content() {
        assert_eq!(positional_url("example.com"), None);
        assert_eq!(positional_url("Was ist Oxyd?"), None);
        assert_eq!(positional_url("javascript:alert(1)"), None);
        assert_eq!(positional_url("--headless"), None);
        assert_eq!(positional_url("Cargo.toml"), None);
    }
}
