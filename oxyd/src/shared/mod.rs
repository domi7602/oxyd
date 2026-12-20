//! Rust port of the [`cefsimple`](https://github.com/chromiumembedded/cef/tree/master/tests/cefsimple) example.

use cef::*;

pub mod adblock;
pub mod adblock_resources;
pub mod chrome;
pub mod control;
pub mod dialog;
pub mod icons;
pub mod resources;
pub mod session;
pub mod simple_app;
pub mod simple_handler;
pub mod theme;

#[cfg(target_os = "macos")]
pub type Library = library_loader::LibraryLoader;

#[cfg(not(target_os = "macos"))]
pub struct Library;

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
    if let Ok(url) = url::Url::parse(value) {
        return matches!(url.scheme(), "http" | "https" | "file" | "about")
            .then(|| url.to_string());
    }

    let path = std::path::PathBuf::from(value);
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

    let ret = execute_process(Some(main_args), None, sandbox_info);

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
    let mut app = simple_app::SimpleApp::new();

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
        assert_eq!(
            positional_url("/tmp/Oxyd Test.html"),
            Some("file:///tmp/Oxyd%20Test.html".to_owned())
        );
    }

    #[test]
    fn positional_arguments_reject_searches_and_active_content() {
        assert_eq!(positional_url("example.com"), None);
        assert_eq!(positional_url("Was ist Oxyd?"), None);
        assert_eq!(positional_url("javascript:alert(1)"), None);
        assert_eq!(positional_url("--headless"), None);
    }
}
