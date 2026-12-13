//! Icon-Auswahl je nach Thema.
//!
//! Die Line-Icons liegen zweimal vor: helle Linien fuer den Dark-Mode und
//! dunkle Linien fuer den Light-Mode (`resources/icons/light/`). Die
//! gefuellten Zustaende (`saved`, `blue`) behalten ihre Farbe und gibt es nur
//! einmal. Neue Varianten erzeugt `scripts/make-icons.py`.

use super::theme::{self, Mode};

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
    home => "home.png";
    menu => "menu.png";
    new_tab => "new.png";
    reload => "reload.png";
    stop => "stop.png";
    tabs => "tabs.png";
}

/// Farbige Statussymbole; unabhaengig vom Thema.
pub fn security_secure() -> &'static [u8] {
    include_bytes!("../../resources/icons/lock.png")
}

pub fn security_insecure() -> &'static [u8] {
    include_bytes!("../../resources/icons/lock_off.png")
}

/// Gefuellter Stern fuer gespeicherte Lesezeichen (Akzent oder Cool-Blau).
pub fn bookmark_saved(cool: bool) -> &'static [u8] {
    if cool {
        include_bytes!("../../resources/icons/blue.png")
    } else {
        include_bytes!("../../resources/icons/saved.png")
    }
}
