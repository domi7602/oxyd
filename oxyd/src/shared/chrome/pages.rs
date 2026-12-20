//! Profile-backed desktop pages. The HTML is static: no browsing data in
//! data: URLs, titles, the clipboard or Chromium's navigation history.
use super::{
    PREFS, Preferences, UI, WINDOWS, active, bookmarks, current_url, home_url, in_window, is_home,
    omnibox, recovery, switch, tabs, theme,
};
use crate::shared::{session, simple_app};
use cef::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::io;

thread_local! {
    static MANAGER: String = crate::shared::html_data_url(include_str!("../../../resources/library.html"));
    // Never accept action URLs supplied by a website, including navigations
    // targeting another window. Only our own top-level pages get this value.
    static ACTION_KEY: String = format!("{:016x}", RandomState::new().hash_one("oxyd-ui"));
    static HIDDEN: RefCell<HashSet<url::Origin>> = RefCell::new(HashSet::new());
}

pub(crate) fn persistent() -> bool {
    !session::private() && session::profile().is_some() && !crate::shared::headless_active()
}

pub(super) fn identify(url: &str) -> Option<&'static str> {
    if !url.starts_with("data:") {
        return None;
    }
    if is_home(url) {
        return Some("home");
    }
    let (base, page) = url.split_once('#')?;
    if !MANAGER.with(|html| html == base) {
        return None;
    }
    match page {
        "settings" => Some("settings"),
        "workspaces" if persistent() => Some("workspaces"),
        "research" if persistent() => Some("research"),
        _ => None,
    }
}

pub(super) fn address(url: &str) -> &str {
    match identify(url) {
        Some("home") => "",
        Some("settings") => "oxyd://settings",
        Some("workspaces") => "oxyd://workspaces",
        Some("research") => "oxyd://research",
        _ => url,
    }
}

pub(super) fn resolve(address: &str) -> Option<String> {
    let page = address.strip_prefix("oxyd://")?.trim_end_matches('/');
    match page {
        "home" => Some(home_url()),
        "settings" => Some(manager_url(page)),
        "workspaces" | "research" if persistent() => Some(manager_url(page)),
        _ => None,
    }
}

fn manager_url(page: &str) -> String {
    MANAGER.with(|html| format!("{html}#{page}"))
}

pub(super) fn open(page: &str) {
    if page != "settings" && !persistent() {
        return;
    }
    let target = UI.with_borrow(|ui| {
        ui?.tabs
            .iter()
            .position(|tab| identify(&tab.url) == Some(page))
    });
    if let Some(index) = target {
        switch(index);
    } else {
        super::new_tab(&manager_url(page));
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Library {
    workspaces: BTreeMap<String, (usize, Vec<String>)>,
    sources: Vec<Value>,
}

impl Library {
    fn path() -> io::Result<std::path::PathBuf> {
        if persistent()
            && let Some(path) = Preferences::path()
        {
            return Ok(path.with_extension("library.json"));
        }
        Err(io::Error::other("Kein dauerhaftes Desktop-Profil"))
    }

    fn load() -> io::Result<Self> {
        match fs::read(Self::path()?) {
            Ok(data) => Ok(serde_json::from_slice(&data)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    // Window actions are serialized by the CEF UI thread for this profile.
    fn save(&self) -> io::Result<()> {
        let path = Self::path()?;
        fs::create_dir_all(path.parent().unwrap())?;
        let tmp = path.with_extension("tmp");
        let mut options = fs::OpenOptions::new();
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.create(true).write(true).truncate(true).open(&tmp)?;
        serde_json::to_writer_pretty(&mut file, self)?;
        file.sync_all()?;
        fs::rename(tmp, path)
    }
}

fn workspace() -> Option<(usize, Vec<String>)> {
    UI.with_borrow(|ui| {
        let ui = ui?;
        let selected = ui
            .tabs
            .iter()
            .position(|tab| {
                tab.view
                    .browser()
                    .is_some_and(|b| Some(b.identifier()) == ui.last_web)
            })
            .unwrap_or(ui.current);
        recovery::sanitize(selected, ui.tabs.iter().map(|t| t.url.clone()).collect())
    })
}

fn restore(selected: usize, urls: Vec<String>) -> io::Result<()> {
    let (current, mut urls) = recovery::sanitize(selected, urls)
        .ok_or_else(|| io::Error::other("Keine gültigen Webadressen"))?;
    let host = active()
        .and_then(|v| v.browser())
        .and_then(|b| b.host())
        .ok_or_else(|| io::Error::other("Fenster nicht verfügbar"))?;
    let first = urls.remove(0);
    let window = simple_app::window_with_tabs(&host, first, urls)
        .ok_or_else(|| io::Error::other("Fenster konnte nicht geöffnet werden"))?;
    in_window(window.id(), || switch(current));
    Ok(())
}

pub(super) fn save_source(source: Value) -> io::Result<()> {
    let mut library = Library::load()?;
    library.sources.insert(0, source);
    library.save()?;
    refresh_all();
    Ok(())
}

pub(super) fn notice(message: String) {
    UI.with_borrow_mut(|ui| {
        if let Some(ui) = ui {
            ui.notice = message;
        }
    });
}

fn home_links() -> Value {
    let mut seen = HashSet::new();
    let mut quick = Vec::new();
    for (title, url) in bookmarks::entries().into_iter().chain(omnibox::recent()) {
        if !recovery::safe(&url) {
            continue;
        }
        let Ok(parsed) = url::Url::parse(&url) else {
            continue;
        };
        let origin = parsed.origin();
        if HIDDEN.with_borrow(|hidden| hidden.contains(&origin)) || !seen.insert(origin) {
            continue;
        }
        quick.push(json!({
            "title": title.trim_end_matches(" — Oxyd").chars().take(100).collect::<String>(),
            "url": url, "icon": tabs::cached_icon(&url),
        }));
        if quick.len() == 6 {
            break;
        }
    }
    let closed = UI.with_borrow(|ui| {
        ui.map(|ui| {
            ui.closed
                .iter()
                .rev()
                .filter(|url| recovery::safe(url))
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
    });
    json!({"quick": quick, "closed": closed})
}

pub(super) fn refresh() {
    let Some(frame) = active()
        .and_then(|v| v.browser())
        .and_then(|b| b.main_frame())
    else {
        return;
    };
    let url = CefString::from(&frame.url()).to_string();
    let Some(page) = identify(&url) else { return };
    let prefs = PREFS.with_borrow(|p| *p);
    let mut state = json!({
        "page": page, "key": ACTION_KEY.with(Clone::clone),
        "persistent": persistent(),
        "theme": theme::mode().class(), "cool": prefs.cool,
        "google": prefs.google, "blank": prefs.blank, "hide_links": prefs.hide_links,
        "keep_session_cookies": prefs.keep_session_cookies,
    });
    if page == "home" {
        if persistent() && !prefs.blank && !prefs.hide_links {
            state["links"] = home_links();
        }
    } else {
        state["notice"] =
            json!(UI.with_borrow_mut(|ui| ui.map(|ui| std::mem::take(&mut ui.notice))));
        if page == "workspaces" || page == "research" {
            match Library::load() {
                Ok(library) if page == "workspaces" => {
                    state["count"] = json!(workspace().map_or(0, |(_, urls)| urls.len()));
                    state["spaces"] = json!(
                        library
                            .workspaces
                            .into_iter()
                            .map(|(name, (_, urls))| (name, urls))
                            .collect::<Vec<_>>()
                    );
                }
                Ok(library) => state["sources"] = Value::Array(library.sources),
                Err(error) => state["notice"] = json!(format!("Lesen fehlgeschlagen: {error}")),
            }
        }
    }
    // A navigation can commit between the UI-thread check and JS execution.
    let script = format!(
        "if (location.href === {}) window.renderOxyd?.({state});",
        json!(url)
    );
    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
}

pub(crate) fn loaded(browser: &Browser, frame: &Frame) {
    if frame.is_main() != 0 && identify(&CefString::from(&frame.url()).to_string()).is_some() {
        super::for_browser(browser.identifier(), || {
            if active()
                .and_then(|v| v.browser())
                .is_some_and(|b| b.identifier() == browser.identifier())
            {
                refresh();
            }
        });
    }
}

fn window_ids() -> Vec<i32> {
    WINDOWS.with_borrow(|windows| windows.keys().copied().collect())
}

pub(super) fn save_workspace(name: &str) -> io::Result<()> {
    if !persistent() {
        return Err(io::Error::other(
            "Arbeitsbereiche sind in privaten Sitzungen deaktiviert.",
        ));
    }
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err(io::Error::other(
            "Bitte einen Namen mit 1–64 Zeichen wählen.",
        ));
    }
    let mut library = Library::load()?;
    let snapshot =
        workspace().ok_or_else(|| io::Error::other("Keine Web-Tabs in diesem Fenster."))?;
    library.workspaces.insert(name.to_owned(), snapshot);
    library.save()?;
    refresh_all();
    Ok(())
}

pub(super) fn refresh_all() {
    for id in window_ids() {
        in_window(id, refresh);
    }
}

pub(super) fn save_preferences(prefs: Preferences) -> io::Result<()> {
    prefs.save()?;
    let old = PREFS.replace(prefs);
    for id in window_ids() {
        in_window(id, || {
            if old.cool != prefs.cool {
                if let Some(window) = active().and_then(|view| view.window()) {
                    super::apply_theme(&window);
                    window.theme_changed();
                }
                tabs::refresh_tabs();
                if let Some(bar) = UI.with_borrow(|ui| Some(ui?.bookmarks.clone())) {
                    bar.rebuild();
                }
            }
            bookmarks::sync_preferences();
        });
    }
    refresh_all();
    Ok(())
}

fn handle(page: &str, action: &str) -> io::Result<()> {
    let (op, params) = action.split_once('?').unwrap_or((action, ""));
    let params: BTreeMap<_, _> = url::form_urlencoded::parse(params.as_bytes())
        .into_owned()
        .collect();
    let get = |key| params.get(key).map(String::as_str).unwrap_or_default();
    match (page, op) {
        (_, "go") => {
            let target = get("page");
            if target == "home" {
                super::command(super::GO_HOME);
            } else if matches!(target, "settings" | "workspaces" | "research") {
                open(target);
            }
            return Ok(());
        }
        ("home", "hide") if persistent() => {
            let site = url::Url::parse(get("site"))
                .ok()
                .filter(|url| recovery::safe(url.as_str()))
                .ok_or_else(|| io::Error::other("Ungültige Website"))?;
            HIDDEN.with_borrow_mut(|hidden| hidden.insert(site.origin()));
        }
        ("settings", "set") => {
            let mut prefs = PREFS.with_borrow(|p| *p);
            let on = get("value") == "true";
            match get("key") {
                "blank" => prefs.blank = on,
                "cool" => prefs.cool = on,
                "google" => prefs.google = on,
                "hide_links" if persistent() => prefs.hide_links = on,
                "keep_session_cookies" if persistent() => prefs.keep_session_cookies = on,
                _ => return Err(io::Error::other("Unbekannte Einstellung")),
            }
            return save_preferences(prefs);
        }
        ("settings", "clear") if persistent() => {
            omnibox::clear_history()?;
            notice("Verlauf der Adressleiste gelöscht.".into());
        }
        ("settings", "history") if persistent() => {
            super::command(super::HISTORY);
            return Ok(());
        }
        ("workspaces", "save" | "update" | "delete" | "open") if persistent() => {
            let mut library = Library::load()?;
            let name = get("name").trim();
            if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
                return Err(io::Error::other(
                    "Bitte einen Namen mit 1–64 Zeichen wählen.",
                ));
            }
            let existing = library.workspaces.get(name);
            if op == "save" && existing.is_some() {
                return Err(io::Error::other("Dieser Name ist bereits vergeben."));
            }
            if op != "save" && existing.is_none() {
                return Err(io::Error::other("Arbeitsbereich nicht mehr vorhanden."));
            }
            match op {
                "open" => {
                    let (selected, urls) = existing.unwrap();
                    return restore(*selected, urls.clone());
                }
                "delete" => {
                    library.workspaces.remove(name);
                }
                _ => {
                    let snapshot = workspace()
                        .ok_or_else(|| io::Error::other("Keine Web-Tabs in diesem Fenster."))?;
                    library.workspaces.insert(name.to_owned(), snapshot);
                }
            }
            library.save()?;
            notice(
                if op == "delete" {
                    "Arbeitsbereich entfernt."
                } else {
                    "Arbeitsbereich gespeichert."
                }
                .into(),
            );
        }
        ("research", "delete") if persistent() => {
            let mut library = Library::load()?;
            let index = library
                .sources
                .iter()
                .position(|s| {
                    s["retrieved_at"] == get("time") && s["content_sha256"] == get("hash")
                })
                .ok_or_else(|| io::Error::other("Quelle nicht mehr vorhanden."))?;
            library.sources.remove(index);
            library.save()?;
            notice("Quelle entfernt.".into());
        }
        _ => return Err(io::Error::other("Aktion nicht verfügbar.")),
    }
    refresh_all();
    Ok(())
}

pub(crate) fn request(browser: &Browser, frame: &Frame, raw: &str) {
    if frame.is_main() == 0 || raw.len() > 2048 {
        return;
    }
    let Some((key, action)) = raw.split_once('/') else {
        return;
    };
    if !ACTION_KEY.with(|expected| key == expected) {
        return;
    }
    let Some(page) = identify(&CefString::from(&frame.url()).to_string()) else {
        return;
    };
    post_task(
        ThreadId::UI,
        Some(&mut PageAction::new(
            browser.identifier(),
            page,
            action.to_owned(),
        )),
    );
}

wrap_task! {
    struct PageAction { id: i32, page: &'static str, action: String, }
    impl Task {
        fn execute(&self) {
            super::for_browser(self.id, || {
                let Some(view) = active() else { return };
                if view.browser().is_none_or(|b| b.identifier() != self.id)
                    || identify(&current_url(&view)) != Some(self.page) { return; }
                if let Err(error) = handle(self.page, &self.action) {
                    notice(error.to_string());
                    refresh();
                }
            });
        }
    }
}
