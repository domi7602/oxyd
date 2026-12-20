//! Kleiner lokaler Steuerkanal der CLI zum laufenden Browserprozess.
//!
//! CEFs `/json/new` legt im Headless-Modus Ziele ohne unseren
//! Windowless-RenderHandler an (0x0-Viewport, keine regelmässigen Frames).
//! Neue Tabs werden deshalb über diesen Unix-Socket als echte
//! OSR-Browser mit demselben Client wie beim Start erzeugt.

use cef::*;
#[cfg(unix)]
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::os::unix::net::UnixListener;
#[cfg(unix)]
use std::time::Duration;

#[cfg(not(unix))]
pub fn start(_client: Client) {}

#[cfg(unix)]
pub fn start(client: Client) {
    let Ok(path) = std::env::var("OXYD_CONTROL_SOCKET") else {
        return;
    };
    if path.is_empty() {
        return;
    }
    let path = std::path::PathBuf::from(path);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!(
                "Oxyd: Steuer-Socket {} nicht verfügbar: {error}",
                path.display()
            );
            return;
        }
    };
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    let result = std::thread::Builder::new()
        .name("oxyd-control".into())
        .spawn(move || {
            let mut client = client;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 64];
                let Ok(n) = stream.read(&mut buf) else {
                    let _ = stream.write_all(b"err read\n");
                    continue;
                };
                let request = String::from_utf8_lossy(&buf[..n]);
                let reply = if request.trim() == "new-tab" {
                    let window_info = WindowInfo {
                        windowless_rendering_enabled: 1,
                        runtime_style: RuntimeStyle::ALLOY,
                        ..Default::default()
                    };
                    let settings = BrowserSettings {
                        windowless_frame_rate: 30,
                        background_color: 0xffff_ffff,
                        ..Default::default()
                    };
                    let url = CefString::from("about:blank");
                    if browser_host_create_browser(
                        Some(&window_info),
                        Some(&mut client),
                        Some(&url),
                        Some(&settings),
                        None,
                        None,
                    ) != 0
                    {
                        b"ok\n".as_slice()
                    } else {
                        b"err create\n".as_slice()
                    }
                } else {
                    b"err command\n".as_slice()
                };
                let _ = stream.write_all(reply);
                let _ = stream.flush();
            }
        });
    if let Err(error) = result {
        eprintln!("Oxyd: Steuer-Thread konnte nicht starten: {error}");
    }
}
