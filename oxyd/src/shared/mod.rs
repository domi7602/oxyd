//! Rust port of the [`cefsimple`](https://github.com/chromiumembedded/cef/tree/master/tests/cefsimple) example.

use cef::*;

pub mod adblock;
pub mod adblock_resources;
pub mod chrome;
pub mod cdp;
pub mod control;
pub mod dialog;
pub mod icons;
pub mod mods;
pub mod resources;
pub mod session;
pub mod simple_app;
pub mod simple_handler;
pub mod theme;
pub mod tor;

#[cfg(target_os = "macos")]
pub type Library = library_loader::LibraryLoader;

#[cfg(not(target_os = "macos"))]
pub struct Library;

#[cfg(target_os = "linux")]
fn close_inherited_fds() {
    // close_range(2) ab Linux 5.9; aeltere Kernel fallen auf die ueblichen
    // niedrigen Deskriptoren zurueck. Laeuft im Kind nach fork() vor exec(),
    // daher nur async-signal-sichere Aufrufe (Syscall/libc::close).
    let result = unsafe {
        libc::syscall(
            libc::SYS_close_range,
            3 as libc::c_long,
            u32::MAX as libc::c_long,
            0 as libc::c_long,
        )
    };
    if result == 0 {
        return;
    }
    for fd in 3..=4095 {
        unsafe {
            libc::close(fd);
        }
    }
}

/// Vorbereitung fuer externe Helfer (curl, zenity, xdg-open, Tor, ...).
/// Schliesst im Kind alle geerbten Deskriptoren ab 3. Sonst erbt z. B. der
/// Adblock-Downloader den DevTools-Listen-Socket von CEF und haelt den Port
/// nach einem Browser-Crash weiter besetzt.
pub(crate) fn command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut cmd = std::process::Command::new(program);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                close_inherited_fds();
                Ok(())
            });
        }
    }
    cmd
}

/// Schreibt Browser-Zustand atomar und privat (0600): neue Temp-Datei mit
/// `create_new` (kein Symlink-Folgen) im Zielverzeichnis, fsync, rename.
/// Ein Symlink am Zielpfad wird durch die neue Datei ersetzt, nicht befolgt.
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
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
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
    #[cfg(target_os = "macos")]
    let library = {
        let loader = library_loader::LibraryLoader::new(&std::env::current_exe().unwrap(), false);
        assert!(loader.load());
        loader
    };
    #[cfg(not(target_os = "macos"))]
    let library = Library;

    // Initialize the CEF API version.
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    #[cfg(target_os = "macos")]
    crate::mac::setup_simple_application();

    library
}

/// Positional argument passed by a desktop launcher or the command line.
/// Search terms still belong in the address bar, not in process arguments.
pub fn positional_url(value: &str) -> Option<String> {
    if value.starts_with('-') || value.chars().any(char::is_control) {
        return None;
    }
    let path = std::path::PathBuf::from(value);
    // On Windows, `url::Url::parse` treats a drive letter (`C:\...`) as a URL scheme.
    if !path.is_absolute()
        && let Ok(url) = url::Url::parse(value)
    {
        return matches!(url.scheme(), "http" | "https" | "file" | "about")
            .then(|| url.to_string());
    }
    if !path.is_absolute() && !path.exists() {
        return None;
    }
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    url::Url::from_file_path(path)
        .ok()
        .map(|url| url.to_string())
}

/// Headless (windowless OSR) gewuenscht? Per OXYD_HEADLESS=1 oder --headless.
/// Wird auch vom CLI gesetzt; der Browser Prozess bekommt dann
/// --ozone-platform=headless und rendert ohne X-Fenster.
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
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|base| std::path::PathBuf::from(base).join("Oxyd"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config/oxyd"))
    }
}

pub fn data_dir() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|base| std::path::PathBuf::from(base).join("Oxyd"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME")
            .map(|home| std::path::PathBuf::from(home).join(".local/share/oxyd"))
    }
}

pub fn run_main(main_args: &MainArgs, cmd_line: &CommandLine, sandbox_info: *mut u8) {
    let switch = CefString::from("type");
    let is_browser_process = cmd_line.has_switch(Some(&switch)) != 1;

    let mut app = simple_app::SimpleApp::new();
    let ret = execute_process(Some(main_args), Some(&mut app), sandbox_info);

    if is_browser_process {
        println!("launch browser process");
        assert_eq!(ret, -1, "cannot execute browser process");
        if headless_requested(cmd_line) {
            println!("headless active: windowless OSR, kein X-Fenster");
        }
    } else {
        let process_type = CefString::from(&cmd_line.switch_value(Some(&switch)));
        println!("launch process {process_type}");
        assert!(ret >= 0, "cannot execute non-browser process");
        // non-browser process does not initialize cef
        return;
    }

    session::init_profile(cmd_line);

    // Auch bei leerem cache_path kann CEF Default/ unter root_cache_path
    // anlegen. Ein unbenannter Agent braucht deshalb einen eigenen Cache.
    let temporary;
    let cache_dir = if let Some(root) = session::root() {
        root.join("cef")
    } else if let Some(name) = session::profile() {
        let base = data_dir().expect("Profile requires HOME or LOCALAPPDATA");
        assert!(base.is_absolute());
        base.join("profiles").join(name)
    } else {
        temporary = session::temporary().expect("Temporäres Agentenprofil");
        temporary.cef_path()
    };
    let mut dirs = std::fs::DirBuilder::new();
    dirs.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700);
    dirs.create(&cache_dir)
        .expect("Cannot create Oxyd cache directory");

    let cache_dir = cache_dir.to_str().expect("Invalid cache path");
    let settings = Settings {
        no_sandbox: !cfg!(feature = "sandbox") as _,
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
        windowless_rendering_enabled: headless_requested(cmd_line) as _,
        ..Default::default()
    };
    assert_eq!(
        initialize(
            Some(main_args),
            Some(&settings),
            Some(&mut app),
            sandbox_info,
        ),
        1
    );

    #[cfg(target_os = "macos")]
    let _delegate = crate::mac::setup_simple_app_delegate();

    run_message_loop();

    shutdown();
}

#[cfg(test)]
mod tests {
    use super::positional_url;

    #[cfg(unix)]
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

    #[cfg(unix)]
    #[test]
    fn atomic_write_is_private_and_replaces_symlinks() {
        use std::os::unix::fs::PermissionsExt;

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
        // Bestehende Datei mit zu offenen Rechten wird ersetzt.
        std::fs::write(&target, b"alt").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
        super::atomic_write(&target, b"neu").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"neu");
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // Symlink am Ziel wird ersetzt, nicht befolgt.
        let outside = dir.join("outside.txt");
        std::fs::write(&outside, b"geheim").unwrap();
        std::fs::remove_file(&target).unwrap();
        std::os::unix::fs::symlink(&outside, &target).unwrap();
        super::atomic_write(&target, b"ersetzt").unwrap();
        assert_eq!(std::fs::read(&outside).unwrap(), b"geheim");
        assert_eq!(std::fs::read(&target).unwrap(), b"ersetzt");
        assert!(std::fs::symlink_metadata(&target).unwrap().file_type().is_file());
        // Keine Temp-Dateien bleiben liegen.
        let leftovers = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftovers, 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn child_commands_do_not_inherit_browser_fds() {
        use std::os::fd::AsRawFd;
        // dup2 loescht FD_CLOEXEC: ohne close_range im Kind waere FD 987
        // fuer den Helfer sichtbar (z. B. ein CEF-Listen-Socket).
        let devnull = std::fs::File::open("/dev/null").unwrap();
        let fd = unsafe { libc::dup2(devnull.as_raw_fd(), 987) };
        assert_eq!(fd, 987);
        let inherited = super::command("sh")
            .args(["-c", "test -e /proc/self/fd/987"])
            .status()
            .expect("sh starten");
        unsafe {
            libc::close(987);
        }
        assert!(
            !inherited.success(),
            "FD 987 wurde an den Kindprozess vererbt"
        );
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
        #[cfg(windows)]
        let (path, expected) = (r"C:\Temp\Oxyd Test.html", "file:///C:/Temp/Oxyd%20Test.html");
        #[cfg(not(windows))]
        let (path, expected) = ("/tmp/Oxyd Test.html", "file:///tmp/Oxyd%20Test.html");
        assert_eq!(positional_url(path), Some(expected.to_owned()));
    }

    #[test]
    fn positional_arguments_reject_searches_and_active_content() {
        assert_eq!(positional_url("example.com"), None);
        assert_eq!(positional_url("Was ist Oxyd?"), None);
        assert_eq!(positional_url("javascript:alert(1)"), None);
        assert_eq!(positional_url("--headless"), None);
    }
}
