#![cfg_attr(
    all(not(debug_assertions), not(feature = "sandbox"), target_os = "windows"),
    windows_subsystem = "windows"
)]

pub mod shared;

#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "linux")]
mod linux;

#[cfg(not(all(feature = "sandbox", target_os = "windows")))]
fn main() -> Result<(), &'static str> {
    #[cfg(target_os = "linux")]
    use_staged_cef();
    match shared::session::supervise() {
        Ok(Some(code)) => std::process::exit(code),
        Err(error) => {
            eprintln!("Oxyd: {error}");
            std::process::exit(1);
        }
        Ok(None) => {}
    }
    let _library = shared::load_cef();

    let args = cef::args::Args::new();
    let Some(cmd_line) = args.as_cmd_line() else {
        return Err("Failed to parse command line arguments");
    };

    // Die Agent-Steuerleitung (OXYD_AGENT_PORT / --agent-port) wird im
    // App-Callback on_before_command_line_processing gesetzt -- nur dort
    // landet der Switch in der echten CEF-Command-Line des Browser-Prozesses.
    shared::run_main(args.as_main_args(), &cmd_line, std::ptr::null_mut());
    Ok(())
}

#[cfg(all(feature = "sandbox", target_os = "windows"))]
fn main() -> Result<(), &'static str> {
    Err("Running in sandbox mode on Windows requires bootstrap.exe or bootstrapc.exe.")
}

// Execute only the exact binary that passed the staged runtime tests. A local
// rebuild invalidates the hard link until the next successful update check.
#[cfg(target_os = "linux")]
fn use_staged_cef() {
    use std::os::unix::{fs::MetadataExt, process::CommandExt};
    use std::{env, fs, process::Command};
    let Ok(exe) = env::current_exe() else { return };
    let Some(dir) = exe.parent() else { return };
    let Ok(runtime) = dir.join("cef-current").canonicalize() else {
        return;
    };
    if runtime.parent() != Some(dir) {
        return;
    }
    let next = runtime.join("oxyd.exe");
    let (Ok(a), Ok(b)) = (fs::metadata("/proc/self/exe"), fs::metadata(&next)) else {
        return;
    };
    if (a.dev(), a.ino()) != (b.dev(), b.ino()) {
        return;
    }
    let error = Command::new(next)
        .args(env::args_os().skip(1))
        .env("LD_LIBRARY_PATH", runtime)
        .exec();
    eprintln!("Oxyd: CEF-Update nicht startbar: {error}");
}
