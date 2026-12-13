//! Rust port of the [`cefsimple`](https://github.com/chromiumembedded/cef/tree/master/tests/cefsimple) example.

use cef::*;

pub mod adblock;
pub mod chrome;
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

/// Headless (windowless OSR) gewuenscht? Per OXYD_HEADLESS=1 oder --headless.
/// Wird auch vom CLI gesetzt; der Browser Prozess bekommt dann
/// --ozone-platform=headless und rendert ohne X-Fenster.
pub fn headless_requested(cmd_line: &CommandLine) -> bool {
    let from_env = std::env::var("OXYD_HEADLESS")
        .map(|v| !v.is_empty() && v != "0")
        .unwrap_or(false);
    from_env || cmd_line.has_switch(Some(&CefString::from("headless"))) != 0
}

#[allow(dead_code)]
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

    let mut app = simple_app::SimpleApp::new();

    // Eigener Cache-Pfad statt CEF-Default (behebt die root_cache_path-Warnung)
    let mut cache_dir = std::env::var("HOME")
        .map(|h| format!("{h}/.cache/oxyd"))
        .unwrap_or_else(|_| "/tmp/oxyd-cache".to_string());
    let mut profile_path = String::new();
    if let Some(root) = session::root() {
        cache_dir = root.join("cef").to_string_lossy().into_owned();
    } else if let Some(name) = std::env::var_os("OXYD_PROFILE") {
        let name = name.to_str().expect("Invalid OXYD_PROFILE");
        assert!(
            !name.is_empty()
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')),
            "Invalid OXYD_PROFILE"
        );
        let home = std::env::var("HOME").expect("Profile requires HOME");
        assert!(std::path::Path::new(&home).is_absolute());
        cache_dir = format!("{home}/.local/share/oxyd/profiles/{name}");
        profile_path = cache_dir.clone();
    }
    let mut dirs = std::fs::DirBuilder::new();
    dirs.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700);
    dirs.create(&cache_dir)
        .expect("Cannot create Oxyd cache directory");

    let settings = Settings {
        no_sandbox: !cfg!(feature = "sandbox") as _,
        root_cache_path: CefString::from(cache_dir.as_str()),
        cache_path: CefString::from(profile_path.as_str()),
        background_color: if headless_requested(cmd_line) {
            0xffff_ffff
        } else {
            theme::palette().window
        },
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
