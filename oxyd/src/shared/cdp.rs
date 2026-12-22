//! Agent-Steuerung (CDP) unter Windows.
//!
//! Ist `OXYD_AGENT_PORT` oder `--agent-port=<port>` explizit gesetzt, lauscht
//! CEFs DevTools-Server auf Loopback-TCP `127.0.0.1:<port>`. Standardmaessig
//! ist die Agent-Steuerung aus. Port 0 wird nicht unterstuetzt.

use cef::*;

pub fn configure(cl: &mut CommandLine) {
    let port = std::env::var("OXYD_AGENT_PORT")
        .ok()
        .filter(|value| value.parse::<u16>().is_ok())
        .or_else(|| {
            let value =
                CefString::from(&cl.switch_value(Some(&CefString::from("agent-port")))).to_string();
            value.parse::<u16>().is_ok().then_some(value)
        });
    if let Some(port) = port {
        if port.parse::<u16>().unwrap_or(0) == 0 {
            eprintln!("Oxyd: Agent-Port 0 ist nicht unterstützt; bitte einen festen Port wählen.");
            return;
        }
        cl.append_switch_with_value(
            Some(&CefString::from("remote-debugging-port")),
            Some(&CefString::from(port.as_str())),
        );
        println!("agent steering active: CDP on 127.0.0.1:{port}");
    }
}

// CEF liefert unter Windows `/json/list` selbst; oxyd-cli filtert interne
// Overlays clientseitig. Die Browser-Liste des alten Unix-Proxys gibt es nicht.
pub fn register_browser(_browser: &Browser) {}

pub fn unregister_browser(_browser: &Browser) {}

pub fn update_url(_browser: &Browser, _url: &str) {}

pub fn update_title(_browser: &Browser, _title: &str) {}
