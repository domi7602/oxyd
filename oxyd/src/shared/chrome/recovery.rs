//! One journal per persistent desktop profile. A crash leaves the last snapshot
//! behind; a clean exit deletes it. Restore only on an explicit user action.
use super::{Preferences, UI, WINDOWS, current_url, switch};
use cef::{ImplBrowser, ImplBrowserView};
use std::{cell::RefCell, fs, io, path::PathBuf};

type Snapshot = Vec<(usize, Vec<String>)>;

thread_local! {
    static PENDING: RefCell<Snapshot> = const {RefCell::new(Vec::new())};
    static RESTORING: std::cell::Cell<bool> = const {std::cell::Cell::new(false)};
}

fn path() -> Option<PathBuf> {
    crate::shared::session::profile()?;
    Some(Preferences::path()?.with_extension("session.json"))
}

pub(super) fn safe(url: &str) -> bool {
    url.len() <= 8192
        && url::Url::parse(url).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.username().is_empty()
                && u.password().is_none()
                && !crate::shared::session::onion(url)
        })
}

pub(super) fn sanitize(selected: usize, urls: Vec<String>) -> Option<(usize, Vec<String>)> {
    let mut kept = Vec::new();
    let mut index = 0;
    for (i, url) in urls.into_iter().enumerate() {
        if safe(&url) {
            if i <= selected {
                index = kept.len();
            }
            kept.push(url);
        }
    }
    (!kept.is_empty()).then_some((index, kept))
}

#[test]
fn restore_selection_tracks_filtered_tabs() {
    let urls = || {
        vec![
            "file:///tmp/x".into(),
            "https://a.test/".into(),
            "https://u:p@b.test/".into(),
            "https://c.test/".into(),
        ]
    };
    assert_eq!(sanitize(3, urls()).unwrap().0, 1);
    assert_eq!(sanitize(2, urls()).unwrap().0, 0);
    assert_eq!(sanitize(usize::MAX, urls()).unwrap().0, 1);
    assert!(sanitize(1, vec!["about:blank".into()]).is_none());
}

pub(super) fn load() {
    let Some(file) = path() else { return };
    let Ok(data) = fs::read(file) else { return };
    if let Ok(windows) = serde_json::from_slice::<Snapshot>(&data) {
        PENDING.replace(
            windows
                .into_iter()
                .filter_map(|(i, urls)| sanitize(i, urls))
                .collect(),
        );
    }
}

pub(super) fn count() -> usize {
    PENDING.with_borrow(|windows| windows.iter().map(|(_, urls)| urls.len()).sum())
}

pub(super) fn discard() {
    PENDING.replace(Vec::new());
    checkpoint();
    super::refresh_recovery_bars();
}

pub(super) fn checkpoint() {
    if RESTORING.get() {
        return;
    }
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
                if i <= ui.current {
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
    out.sync_all()?;
    fs::rename(tmp, file)
}

pub(super) fn restore() {
    let Some(host) = super::active()
        .and_then(|v| v.browser())
        .and_then(|b| b.host())
    else {
        return;
    };
    // switch() checkpoints synchronously, before CEF reports the new URLs.
    RESTORING.set(true);
    let pending = PENDING.take();
    for (i, (selected, urls)) in pending.into_iter().enumerate() {
        if i != 0 && crate::shared::simple_app::new_window(&host).is_none() {
            PENDING.with_borrow_mut(|p| p.push((selected, urls)));
            continue;
        }
        let replace = i != 0 || super::active().is_some_and(|v| super::is_home(&current_url(&v)));
        let mut target = None;
        let mut failed = Vec::new();
        for (n, url) in urls.iter().enumerate() {
            if n == 0 && replace {
                if let Some(view) = super::active() {
                    super::navigate(&view, url);
                }
            } else if !super::try_new_tab(url) {
                failed.push(url.clone());
                continue;
            }
            let index = UI.with_borrow_mut(|ui| {
                let ui = ui?;
                ui.tabs[ui.current].url.clone_from(url);
                Some(ui.current)
            });
            if n <= selected || target.is_none() {
                target = index;
            }
        }
        if let Some(index) = target {
            switch(index);
        }
        if !failed.is_empty() {
            PENDING.with_borrow_mut(|p| p.push((0, failed)));
        }
    }
    RESTORING.set(false);
    checkpoint();
    super::refresh_recovery_bars();
}
