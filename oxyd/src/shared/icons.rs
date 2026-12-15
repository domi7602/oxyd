//! Icon-Auswahl je nach Thema.
//!
//! Die Line-Icons liegen zweimal vor: helle Linien fuer den Dark-Mode und
//! dunkle Linien fuer den Light-Mode (`resources/icons/light/`). Die
//! gefuellten Zustaende (`saved`, `blue`) behalten ihre Farbe und gibt es nur
//! einmal. Neue Varianten erzeugt `scripts/make-icons.py`.

use super::theme::{self, Mode};
use cef::{ImplImage, ImplWindow, Window, image_create};

pub fn set_window_icons(window: &Window) {
    if let Some(mut icon) = image_create() {
        icon.add_png(2.0, Some(include_bytes!("../../resources/icons/oxyd.png")));
        window.set_window_icon(Some(&mut icon));
    }
    if let Some(mut app) = image_create() {
        app.add_png(
            1.0,
            Some(include_bytes!("../../resources/icons/oxyd-app.png")),
        );
        window.set_window_app_icon(Some(&mut app));
    }
}

macro_rules! themed {
    ($($name:ident => $file:literal;)*) => {
        $(
            pub fn $name() -> &'static [u8] {
                if theme::mode() == Mode::Light {
                    include_bytes!(concat!("../../resources/icons/light/", $file))
                } else {
                    include_bytes!(concat!("../../resources/icons/", $file))
                }
            }
        )*
    };
}

themed! {
    back => "back.png";
    bookmark_outline => "star.png";
    forward => "forward.png";
    menu => "menu.png";
    reload => "reload.png";
    search => "search.png";
    shield => "shield.png";
    stop => "stop.png";
    tabs => "tabs.png";
    security_secure => "lock.png";
    security_insecure => "lock_off.png";
}

/// Gefuellter Stern fuer gespeicherte Lesezeichen (Akzent oder Cool-Blau).
pub fn bookmark_saved(cool: bool) -> &'static [u8] {
    if cool {
        include_bytes!("../../resources/icons/blue.png")
    } else {
        include_bytes!("../../resources/icons/saved.png")
    }
}
