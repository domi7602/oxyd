//! Profile-backed desktop pages. The HTML is static: no browsing data in
//! data: URLs, titles, the clipboard or Chromium's navigation history.
use super::{
    PREFS, Preferences, SearchEngine, TimeOfDay, UI, WINDOWS, active, bookmarks, current_url,
    editor, home_url, in_window, is_home, omnibox, recovery, switch, tabs, theme,
};
use crate::shared::{mods, session, simple_app};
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
        "shortcuts" => Some("shortcuts"),
        "tor-internals" => Some("tor-internals"),
        "mods" if persistent() => Some("mods"),
        "workspaces" if persistent() => Some("workspaces"),
        "research" if persistent() => Some("research"),
        "import" if persistent() => Some("import"),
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
        Some("shortcuts") => std::borrow::Cow::Borrowed("oxyd://shortcuts"),
        Some("tor-internals") => std::borrow::Cow::Borrowed("oxyd://tor-internals"),
        Some("mods") => std::borrow::Cow::Borrowed("oxyd://mods"),
        Some("workspaces") => std::borrow::Cow::Borrowed("oxyd://workspaces"),
        Some("research") => std::borrow::Cow::Borrowed("oxyd://research"),
        Some("import") => std::borrow::Cow::Borrowed("oxyd://import"),
        _ => std::borrow::Cow::Borrowed(url),
    }
}

fn manager_page(target: &str, is_persistent: bool) -> Option<&'static str> {
    match target {
        "settings" => Some("settings"),
        "shortcuts" => Some("shortcuts"),
        "tor-internals" | "tor" => Some("tor-internals"),
        "mods" if is_persistent => Some("mods"),
        "workspaces" if is_persistent => Some("workspaces"),
        "research" if is_persistent => Some("research"),
        "import" if is_persistent => Some("import"),
        _ => None,
    }
}

pub(super) fn resolve(address: &str) -> Option<String> {
    let page = address.strip_prefix("oxyd://")?.trim_end_matches('/');
    if page == "home" {
        return Some(home_url());
    }
    manager_page(page, persistent()).map(manager_url)
}

fn manager_url(page: &str) -> String {
    MANAGER.with(|html| format!("{html}#{page}"))
}

pub(super) fn open(page: &str) {
    let Some(page) = manager_page(page, persistent()) else {
        return;
    };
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

fn validate_workspace_name(raw: &str) -> io::Result<&str> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err(io::Error::other(
            "Bitte einen Namen mit 1–64 Zeichen wählen.",
        ));
    }
    Ok(name)
}

fn validate_workspace_mutation(op: &str, exists: bool) -> io::Result<()> {
    match op {
        "save" if exists => Err(io::Error::other("Dieser Name ist bereits vergeben.")),
        "save" => Ok(()),
        "update" | "delete" if !exists => {
            Err(io::Error::other("Arbeitsbereich nicht mehr vorhanden."))
        }
        "update" | "delete" => Ok(()),
        _ => Err(io::Error::other("Aktion nicht verfügbar.")),
    }
}

fn open_workspace(name: &str) -> io::Result<()> {
    let name = validate_workspace_name(name)?;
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

fn search_engines_json() -> Vec<Value> {
    SearchEngine::ALL
        .into_iter()
        .map(|engine| {
            json!({
                "id": engine.as_str(),
                "label": engine.label(),
                "base": engine.base(),
            })
        })
        .collect()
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
    let search_engines = search_engines_json();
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
        }
    } else {
        state["notice"] =
            json!(UI.with_borrow_mut(|ui| ui.map(|ui| std::mem::take(&mut ui.notice))));
        if page == "settings" {
            state["update"] = super::update_dialog::ui_state();
        } else if page == "mods" {
            state["mods"] = mods::ui_state(mode);
        } else if page == "import" {
            state["import"] = super::import_dialog::ui_state();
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
    let name = validate_workspace_name(name)?;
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
            } else if let Some(target) = manager_page(target, persistent()) {
                if matches!(page, "home" | "editor") {
                    open(target);
                } else if let Some(view) = active() {
                    super::navigate(&view, &manager_url(target));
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
            let window_id = super::CURRENT.get();
            super::dialogs::open_file(
                "BetterDiscord-Theme (.theme.css) importieren",
                "",
                &[".css"],
                move |picked| {
                    let Some(path) = picked else {
                        return;
                    };
                    in_window(window_id, || {
                        match mods::import_betterdiscord_theme(&path) {
                            Ok(res) => {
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
                            Err(error) => notice(error.to_string()),
                        }
                        refresh_all();
                    });
                },
            );
            return Ok(());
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
        ("import", "run") if persistent() => {
            super::import_dialog::start(
                get("browser"),
                get("bookmarks") == "true",
                get("history") == "true",
                get("cookies") == "true",
                get("extensions") == "true",
            )
            .map_err(io::Error::other)?;
        }
        ("import", "cookies_file") if persistent() => {
            super::import_dialog::prompt_cookie_file();
        }
        ("import", "poll") if persistent() => {}
        ("tor-internals", "open_tor") => {
            session::open(true, None);
            notice("Tor-Fenster wird gestartet…".into());
        }
        ("tor-internals", "newnym") => {
            session::tor_newnym()?;
            notice("Neue Tor-Identität angefordert (SIGNAL NEWNYM).".into());
        }
        ("settings", "update_check") => {
            super::update_dialog::start_check().map_err(io::Error::other)?;
        }
        ("settings", "update_install") => {
            super::update_dialog::start_install(get("version")).map_err(io::Error::other)?;
        }
        ("settings", "update_poll") => {}
        ("home", "search") => {
            let mut prefs = PREFS.with_borrow(|p| *p);
            prefs.search = SearchEngine::parse(get("value"))
                .ok_or_else(|| io::Error::other("Unbekannte Suchmaschine"))?;
            return save_preferences(prefs);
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
        ("workspaces", "save" | "update" | "delete") if persistent() => {
            let mut library = Library::load()?;
            let name = validate_workspace_name(get("name"))?;
            validate_workspace_mutation(op, library.workspaces.contains_key(name))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_mutation_validation_handles_save_update_and_delete() {
        assert!(validate_workspace_mutation("save", false).is_ok());
        assert!(
            validate_workspace_mutation("save", true)
                .unwrap_err()
                .to_string()
                .contains("bereits vergeben")
        );
        assert!(
            validate_workspace_mutation("update", false)
                .unwrap_err()
                .to_string()
                .contains("nicht mehr vorhanden")
        );
        assert!(validate_workspace_mutation("update", true).is_ok());
        assert!(
            validate_workspace_mutation("delete", false)
                .unwrap_err()
                .to_string()
                .contains("nicht mehr vorhanden")
        );
        assert!(validate_workspace_mutation("delete", true).is_ok());
        assert!(validate_workspace_mutation("open", true).is_err());
    }

    #[test]
    fn workspace_name_validation_trims_and_rejects_invalid_names() {
        assert_eq!(
            validate_workspace_name("  Recherche  ").unwrap(),
            "Recherche"
        );
        assert!(validate_workspace_name("").is_err());
        assert!(validate_workspace_name("   ").is_err());
        let max_len = "a".repeat(64);
        assert_eq!(validate_workspace_name(&max_len).unwrap(), max_len.as_str());
        assert!(validate_workspace_name(&"a".repeat(65)).is_err());
        assert!(validate_workspace_name("foo\nbar").is_err());
    }

    #[test]
    fn search_engines_json_includes_id_label_and_base_for_all_engines() {
        let entries = search_engines_json();
        assert_eq!(entries.len(), SearchEngine::ALL.len());
        for (entry, expected) in entries.iter().zip(SearchEngine::ALL) {
            let id = entry["id"].as_str().expect("engine id");
            let label = entry["label"].as_str().expect("engine label");
            let base = entry["base"].as_str().expect("engine base");
            assert_eq!(id, expected.as_str());
            assert_eq!(label, expected.label());
            assert_eq!(base, expected.base());
            assert!(base.starts_with("https://"));
            assert_eq!(SearchEngine::parse(id), Some(expected));
        }
    }

    #[test]
    fn manager_page_routing_respects_persistence_and_aliases() {
        assert_eq!(manager_page("settings", true), Some("settings"));
        assert_eq!(manager_page("settings", false), Some("settings"));
        assert_eq!(manager_page("shortcuts", true), Some("shortcuts"));
        assert_eq!(manager_page("shortcuts", false), Some("shortcuts"));
        assert_eq!(manager_page("tor-internals", true), Some("tor-internals"));
        assert_eq!(manager_page("tor-internals", false), Some("tor-internals"));
        assert_eq!(manager_page("tor", true), Some("tor-internals"));
        assert_eq!(manager_page("tor", false), Some("tor-internals"));

        assert_eq!(manager_page("mods", true), Some("mods"));
        assert_eq!(manager_page("workspaces", true), Some("workspaces"));
        assert_eq!(manager_page("research", true), Some("research"));
        assert_eq!(manager_page("mods", false), None);
        assert_eq!(manager_page("workspaces", false), None);
        assert_eq!(manager_page("research", false), None);
        assert_eq!(manager_page("home", true), None);
        assert_eq!(manager_page("unknown", true), None);
    }
}
