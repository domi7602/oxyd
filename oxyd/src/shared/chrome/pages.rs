//! Profile-backed desktop pages. The HTML is static: no browsing data in
//! data: URLs, titles, the clipboard or Chromium's navigation history.
use super::{
    PREFS, Preferences, SearchEngine, TimeOfDay, UI, WINDOWS, active, bookmarks, current_url,
    editor, home_url, in_window, is_home, omnibox, recovery, switch, tabs, theme,
};
use crate::shared::{dialog, mods, session, simple_app};
use cef::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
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
    if editor::identify(url).is_some() {
        return Some("editor");
    }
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
        "tor-internals" => Some("tor-internals"),
        "mods" if persistent() => Some("mods"),
        "workspaces" if persistent() => Some("workspaces"),
        "research" if persistent() => Some("research"),
        _ => None,
    }
}

pub(super) fn address(url: &str) -> std::borrow::Cow<'_, str> {
    if let Some(path) = editor::address(url) {
        return std::borrow::Cow::Owned(path);
    }
    match identify(url) {
        Some("home") => std::borrow::Cow::Borrowed(""),
        Some("settings") => std::borrow::Cow::Borrowed("oxyd://settings"),
        Some("tor-internals") => std::borrow::Cow::Borrowed("oxyd://tor-internals"),
        Some("mods") => std::borrow::Cow::Borrowed("oxyd://mods"),
        Some("workspaces") => std::borrow::Cow::Borrowed("oxyd://workspaces"),
        Some("research") => std::borrow::Cow::Borrowed("oxyd://research"),
        _ => std::borrow::Cow::Borrowed(url),
    }
}

pub(super) fn resolve(address: &str) -> Option<String> {
    let page = address.strip_prefix("oxyd://")?.trim_end_matches('/');
    match page {
        "home" => Some(home_url()),
        "settings" | "tor-internals" => Some(manager_url(page)),
        "tor" => Some(manager_url("tor-internals")),
        "mods" | "workspaces" | "research" if persistent() => Some(manager_url(page)),
        _ => None,
    }
}

fn manager_url(page: &str) -> String {
    MANAGER.with(|html| format!("{html}#{page}"))
}

pub(super) fn open(page: &str) {
    if !matches!(page, "settings" | "tor-internals") && !persistent() {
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
        let path = Self::path()?;
        match crate::shared::read_bounded(&path, 16 * 1024 * 1024) {
            Some(data) => Ok(serde_json::from_slice(&data)?),
            None if !path.exists() => Ok(Self::default()),
            None => Err(io::Error::other(
                "Bibliotheksdatei ist zu gross oder nicht lesbar",
            )),
        }
    }

    // Window actions are serialized by the CEF UI thread for this profile.
    fn save(&self) -> io::Result<()> {
        let path = Self::path()?;
        let data = serde_json::to_vec_pretty(self)?;
        crate::shared::atomic_write(&path, &data)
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

fn open_workspace(name: &str) -> io::Result<()> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err(io::Error::other(
            "Bitte einen Namen mit 1–64 Zeichen wählen.",
        ));
    }
    let library = Library::load()?;
    let Some((selected, urls)) = library.workspaces.get(name) else {
        return Err(io::Error::other("Arbeitsbereich nicht mehr vorhanden."));
    };
    restore(*selected, urls.clone())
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

fn home_recent() -> Value {
    let mut seen = HashSet::new();
    let recent = omnibox::recent()
        .filter(|(_, url)| {
            if !recovery::safe(url) || !seen.insert(url.clone()) {
                return false;
            }
            url::Url::parse(url).is_ok_and(|parsed| {
                !HIDDEN.with_borrow(|hidden| hidden.contains(&parsed.origin()))
            })
        })
        .take(5)
        .map(|(title, url)| {
            json!({
                "title": title.trim_end_matches(" — Oxyd").chars().take(100).collect::<String>(),
                "url": url,
                "icon": tabs::cached_icon(&url),
            })
        })
        .collect::<Vec<_>>();
    Value::Array(recent)
}

fn home_workspaces(library: &Library) -> Value {
    Value::Array(
        library
            .workspaces
            .iter()
            .take(3)
            .map(|(name, (_, urls))| json!({"name": name, "count": urls.len()}))
            .collect(),
    )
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
    if page == "editor" {
        editor::refresh_active();
        return;
    }
    let prefs = PREFS.with_borrow(|p| *p);
    let mode = theme::mode();
    let search_engines: Vec<Value> = SearchEngine::ALL
        .into_iter()
        .map(|engine| json!({"id": engine.as_str(), "label": engine.label()}))
        .collect();
    let mut state = json!({
        "page": page, "key": ACTION_KEY.with(Clone::clone),
        "persistent": persistent(),
        "theme": mode.class(), "cool": prefs.cool,
        "search": prefs.search.as_str(), "search_base": prefs.search.base(),
        "search_engines": search_engines,
        "blank": prefs.blank, "hide_links": prefs.hide_links,
        "keep_session_cookies": prefs.keep_session_cookies,
        "tod": prefs.tod.as_str(),
    });
    if let Some(mod_theme) = mods::active_theme_colors(mode) {
        state["mod_theme"] = json!({
            "accent": mod_theme.accent,
            "bright": mod_theme.bright,
            "on_accent": mod_theme.on_accent,
            "secondary_base": mod_theme.secondary_base,
        });
    }
    if page == "home" {
        if !prefs.blank && let Some(wp) = mods::active_wallpaper(mode) {
            state["mod_wallpaper"] = json!({
                "color": wp.color,
                "gradient": wp.gradient,
                "image": wp.image_data_url,
                "text_color": wp.text_color,
                "text_shadow": wp.text_shadow,
            });
        }
        if persistent() && !prefs.blank && !prefs.hide_links {
            state["links"] = home_links();
            state["recent"] = home_recent();
        }
        if persistent()
            && !prefs.blank
            && let Ok(library) = Library::load()
        {
            state["workspaces"] = home_workspaces(&library);
            state["workspace_total"] = json!(library.workspaces.len());
        }
    } else {
        state["notice"] =
            json!(UI.with_borrow_mut(|ui| ui.map(|ui| std::mem::take(&mut ui.notice))));
        if page == "mods" {
            state["mods"] = mods::ui_state(mode);
        } else if page == "tor-internals" {
            let active = session::tor();
            let info: Option<Value> = if active {
                session::tor_info()
                    .ok()
                    .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            } else {
                None
            };
            state["tor"] = json!({
                "active": active,
                "status": session::status(),
                "info": info,
                "logs": if active { session::tor_log() } else { String::new() },
            });
        } else if page == "workspaces" || page == "research" {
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
    if frame.is_main() == 0 {
        return;
    }
    let url = CefString::from(&frame.url()).to_string();
    if editor::identify(&url).is_some() {
        super::for_browser(browser.identifier(), || editor::loaded(browser));
        return;
    }
    if identify(&url).is_some() {
        super::for_browser(browser.identifier(), || {
            if active()
                .and_then(|v| v.browser())
                .is_some_and(|b| b.identifier() == browser.identifier())
            {
                refresh();
            }
        });
        return;
    }
    if matches!(url.split_once(':'), Some(("http" | "https", _)))
        && let Some(css) = mods::page_styles_css_for(&url)
    {
        let script = format!(
            "(()=>{{const id='oxyd-mod-styles';let s=document.getElementById(id);if(!s){{s=document.createElement('style');s.id=id;(document.head||document.documentElement).appendChild(s);}}s.textContent={};}})();",
            json!(css)
        );
        frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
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
            } else if matches!(
                target,
                "settings" | "tor-internals" | "mods" | "workspaces" | "research"
            ) {
                if matches!(page, "home" | "editor") {
                    open(target);
                } else if let Some(url) = resolve(&format!("oxyd://{target}"))
                    && let Some(view) = active()
                {
                    super::navigate(&view, &url);
                }
            }
            return Ok(());
        }
        ("mods", "refresh") if persistent() => {}
        ("mods", "scaffold") if persistent() => {
            let dir = mods::create_starter_mod()?;
            notice(format!("Beispiel-Mod angelegt: {}", dir.display()));
        }
        ("mods", "import_bd") if persistent() => {
            if let Some(path) =
                dialog::pick_open_theme_file("BetterDiscord-Theme (.theme.css) importieren")
            {
                let res = mods::import_betterdiscord_theme(&path)?;
                let mut msg = format!(
                    "„{}“ importiert und aktiviert (Akzent {}, Hintergrund {}).",
                    res.name, res.accent, res.background
                );
                if res.skipped_imports > 0 {
                    msg.push_str(&format!(
                        " {} externe(r) @import aus Datenschutzgründen übersprungen.",
                        res.skipped_imports
                    ));
                }
                notice(msg);
            }
        }
        ("mods", "activate") if persistent() => {
            let id = get("id");
            mods::set_active(Some(id))?;
            notice(format!("Mod „{id}“ aktiviert."));
        }
        ("mods", "deactivate") if persistent() => {
            mods::set_active(None)?;
            notice("Mod deaktiviert.".into());
        }
        ("mods", "toggle") if persistent() => {
            let on = get("value") == "true";
            mods::set_toggle(get("key"), on)?;
        }
        ("mods", "bg") if persistent() => {
            let mode = get("mode");
            let value = params.get("value").map(String::as_str);
            mods::set_background(mode, value)?;
        }
        ("tor-internals", "refresh") => {}
        ("tor-internals", "open_tor") => {
            session::open(true, None);
            notice("Tor-Fenster wird gestartet…".into());
        }
        ("tor-internals", "newnym") => {
            session::tor_newnym()?;
            notice("Neue Tor-Identität angefordert (SIGNAL NEWNYM).".into());
        }
        ("home", "downloads") => {
            super::command(super::DOWNLOADS);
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
                "search" => {
                    prefs.search = SearchEngine::parse(get("value"))
                        .ok_or_else(|| io::Error::other("Unbekannte Suchmaschine"))?;
                }
                "google" => {
                    prefs.search = if on {
                        SearchEngine::Google
                    } else {
                        SearchEngine::DuckDuckGo
                    }
                }
                "hide_links" if persistent() => prefs.hide_links = on,
                "keep_session_cookies" if persistent() => prefs.keep_session_cookies = on,
                "tod" => {
                    prefs.tod = TimeOfDay::parse(get("value"))
                        .ok_or_else(|| io::Error::other("Unbekannte Tageszeit"))?;
                }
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
        ("workspaces", "open") if persistent() => return open_workspace(get("name")),
        ("home", "workspaces/open") if persistent() => return open_workspace(get("name")),
        ("workspaces", "save" | "update" | "delete") if persistent() => {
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
            if existing.is_none() {
                return Err(io::Error::other("Arbeitsbereich nicht mehr vorhanden."));
            }
            if op == "delete" {
                library.workspaces.remove(name);
            } else {
                let snapshot = workspace()
                    .ok_or_else(|| io::Error::other("Keine Web-Tabs in diesem Fenster."))?;
                library.workspaces.insert(name.to_owned(), snapshot);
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
