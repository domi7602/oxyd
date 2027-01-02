//! Manueller Update-Dialog in `oxyd://settings`.
//!
//! Netzwerk, Hashing und Installer-Start laufen im separaten `oxyd-cli`-Prozess;
//! der CEF-UI-Thread wartet niemals auf einen Download.
use super::pages;
use cef::*;
use serde_json::{Value, json};
use std::sync::Mutex;

#[derive(Default)]
struct State {
    running: Option<&'static str>,
    result: Option<Value>,
    error: Option<String>,
}

static STATE: Mutex<State> = Mutex::new(State {
    running: None,
    result: None,
    error: None,
});

fn installed() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|dir| dir.join("unins000.exe").is_file()))
        .unwrap_or(false)
}

pub(super) fn ui_state() -> Value {
    let state = STATE.lock().unwrap_or_else(|error| error.into_inner());
    json!({
        "current": env!("CARGO_PKG_VERSION"),
        "installed": installed(),
        "running": state.running,
        "result": state.result,
        "error": state.error,
    })
}

pub(super) fn start_check() -> Result<(), String> {
    begin("check")?;
    spawn("check", vec!["check".into()])
}

pub(super) fn start_install(version: &str) -> Result<(), String> {
    if !installed() {
        return Err("Portable Builds bitte manuell per ZIP aktualisieren".into());
    }
    {
        let state = STATE.lock().map_err(|error| error.to_string())?;
        let available = state.result.as_ref().and_then(|result| {
            (result["status"] == "available" && result["version"] == version).then_some(())
        });
        if available.is_none() {
            return Err("Bitte zuerst erfolgreich nach Updates suchen".into());
        }
    }
    begin("install")?;
    spawn(
        "install",
        vec!["install".into(), "--version".into(), version.into()],
    )
}

fn begin(action: &'static str) -> Result<(), String> {
    let mut state = STATE.lock().map_err(|error| error.to_string())?;
    if let Some(running) = state.running {
        return Err(format!("Update-Aktion '{running}' läuft bereits"));
    }
    state.running = Some(action);
    state.error = None;
    if action == "check" {
        state.result = None;
    }
    Ok(())
}

fn spawn(action: &'static str, args: Vec<String>) -> Result<(), String> {
    std::thread::Builder::new()
        .name(format!("oxyd-update-{action}"))
        .spawn(move || {
            let result = run_cli(args);
            let mut task = UpdateDone::new(result);
            if post_task(ThreadId::UI, Some(&mut task)) == 0 {
                let mut state = STATE.lock().unwrap_or_else(|error| error.into_inner());
                state.running = None;
                state.error = Some("Update-Ergebnis konnte nicht zur Oberfläche gelangen".into());
            }
        })
        .map_err(|error| {
            if let Ok(mut state) = STATE.lock() {
                state.running = None;
            }
            format!("Update-Thread konnte nicht gestartet werden: {error}")
        })?;
    Ok(())
}

fn run_cli(args: Vec<String>) -> Result<Value, String> {
    let executable = std::env::current_exe()
        .map_err(|error| format!("Eigener Programmpfad nicht bestimmbar: {error}"))?;
    let cli = executable
        .parent()
        .ok_or("Programmordner nicht bestimmbar")?
        .join("oxyd-cli.exe");
    if !cli.is_file() {
        return Err(format!("oxyd-cli.exe fehlt neben Oxyd: {}", cli.display()));
    }
    let mut command = super::super::command(cli);
    command.arg("update").args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command
        .output()
        .map_err(|error| format!("Update-Werkzeug konnte nicht gestartet werden: {error}"))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if message.is_empty() {
            "Update-Werkzeug ist fehlgeschlagen".into()
        } else {
            message
        });
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("Ungültige Antwort des Update-Werkzeugs: {error}"))
}

wrap_task! {
    struct UpdateDone {
        result: Result<Value, String>,
    }
    impl Task {
        fn execute(&self) {
            let mut state = STATE.lock().unwrap_or_else(|error| error.into_inner());
            state.running = None;
            match &self.result {
                Ok(result) => {
                    state.result = Some(result.clone());
                    state.error = None;
                }
                Err(error) => state.error = Some(error.clone()),
            }
            drop(state);
            pages::refresh_all();
        }
    }
}
