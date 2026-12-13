//! One journal per persistent desktop profile. A crash leaves the last snapshot
//! behind; a clean exit deletes it. Restore only on an explicit user action.
use super::{Preferences, UI, WINDOWS, current_url, new_tab, switch};
use cef::{ImplBrowser, ImplBrowserView};
use std::{cell::RefCell, fs, io, path::PathBuf};

type Snapshot = Vec<(usize, Vec<String>)>;

thread_local! {
    static PENDING: RefCell<Snapshot> = const {RefCell::new(Vec::new())};
}

fn path() -> Option<PathBuf> {
    if crate::shared::session::private() || std::env::var_os("OXYD_PROFILE").is_none() {
        return None;
    }
    Some(Preferences::path()?.with_extension("session.json"))
}

fn safe(url: &str) -> bool {
    url.len() <= 8192
        && url::Url::parse(url).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.username().is_empty()
                && u.password().is_none()
                && !crate::shared::session::onion(url)
        })
}

pub(super) fn load() {
    let Some(file) = path() else { return };
    let Ok(data) = fs::read(file) else { return };
    if let Ok(mut windows) = serde_json::from_slice::<Snapshot>(&data) {
        for (_, urls) in &mut windows {
            urls.retain(|url| safe(url));
        }
        windows.retain(|(_, urls)| !urls.is_empty());
        PENDING.replace(windows);
    }
}

pub(super) fn count() -> usize {
    PENDING.with_borrow(|windows| windows.iter().map(|(_, urls)| urls.len()).sum())
}

pub(super) fn checkpoint() {
    let Some(file) = path() else { return };
    let mut snapshot = PENDING.with_borrow(Clone::clone);
    WINDOWS.with_borrow(|windows| {
        for ui in windows.values() {
            let mut urls = Vec::new();
            let mut selected = 0;
            for (i, tab) in ui.tabs.iter().enumerate() {
                if !safe(&tab.url) {
                    continue;
                }
                if i == ui.current {
                    selected = urls.len();
                }
                urls.push(tab.url.clone());
            }
            if !urls.is_empty() {
                snapshot.push((selected, urls));
            }
        }
        if windows.is_empty() {
            snapshot.clear();
        }
    });
    if let Err(e) = save(&file, &snapshot) {
        eprintln!("Oxyd: Sitzungsdatei: {e}");
    }
}

fn save(file: &std::path::Path, snapshot: &Snapshot) -> io::Result<()> {
    if snapshot.is_empty() {
        return match fs::remove_file(file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
    }
    fs::create_dir_all(file.parent().unwrap())?;
    let tmp = file.with_extension("tmp-session");
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut out = options.write(true).create(true).truncate(true).open(&tmp)?;
    serde_json::to_writer(&mut out, snapshot)?;
    fs::rename(tmp, file)
}

pub(super) fn restore() {
    let Some(host) = super::active()
        .and_then(|v| v.browser())
        .and_then(|b| b.host())
    else {
        return;
    };
    let pending = PENDING.take();
    for (i, (selected, urls)) in pending.into_iter().enumerate() {
        if i != 0 {
            crate::shared::simple_app::new_window(&host);
        }
        let start = UI.with_borrow(|ui| ui.map(|u| u.tabs.len()).unwrap_or_default());
        let replace = super::active().is_some_and(|v| super::is_home(&current_url(&v)));
        let index = UI.with_borrow(|ui| ui.map(|u| u.current).unwrap_or_default());
        for (n, url) in urls.iter().enumerate() {
            if n == 0 && replace {
                if let Some(view) = super::active() {
                    super::navigate(&view, url);
                }
            } else {
                new_tab(url);
            }
        }
        switch(if replace && selected == 0 {
            index
        } else {
            start + selected.saturating_sub(replace as usize)
        });
    }
}
