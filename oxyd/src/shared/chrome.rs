//! One compact toolbar shared by all desktop tabs. CEF Views run on the UI thread.
mod bookmarks;
mod omnibox;
pub(crate) mod pages;
mod recovery;
pub(crate) mod research;
pub(crate) mod tabs;
use super::theme::{self, Mode};
use cef::*;
use std::cell::RefCell;
use std::path::PathBuf;
use tabs::refresh_tabs;

const NEW: i32 = 1;
const CLOSE: i32 = 2;
const NEXT: i32 = 3;
const ADDRESS: i32 = 4;
const EXTENSIONS: i32 = 5;
const GO_HOME: i32 = 6;
const SEARCH: i32 = 7;
const COOL: i32 = 8;
const GOOGLE: i32 = 9;
const DUCK: i32 = 10;
const BOOKMARK: i32 = 11;
const WINDOW: i32 = 13;
const PRIVATE: i32 = 14;
const TOR: i32 = 15;
const MODE: i32 = 16;
const REOPEN: i32 = 17;
const HISTORY: i32 = 18;
const DOWNLOADS: i32 = 19;
const PRINT: i32 = 20;
const PASSWORDS: i32 = 21;
const AUTOFILL: i32 = 22;
const SLEEP: i32 = 23;
const DIAGNOSE: i32 = 24;
const PERFORMANCE: i32 = 25;
const RESTORE: i32 = 26;
const BLOCKER_INFO: i32 = 27;
const BLOCKER_SITE: i32 = 28;
const KEEP_SESSION_COOKIES: i32 = 29;
const MOVE_LEFT: i32 = 30;
const MOVE_RIGHT: i32 = 31;
const SETTINGS: i32 = 32;
const WORKSPACES: i32 = 33;
const RESEARCH: i32 = 34;
const FIRST_TAB: i32 = 100;
const EVENTFLAG_CONTROL_DOWN: u32 = 1 << 2;

#[derive(Default, Clone, Copy)]
struct Preferences {
    blank: bool,
    hide_links: bool,
    cool: bool,
    google: bool,
    keep_session_cookies: bool,
}

impl Preferences {
    fn path() -> Option<PathBuf> {
        if let Some(dir) = super::session::root() {
            return Some(dir.join("private.conf"));
        }
        let home = std::env::var_os("HOME")?;
        let profile = super::session::profile()?;
        Some(
            PathBuf::from(home)
                .join(".config/oxyd")
                .join(format!("{profile}.conf")),
        )
    }

    fn load() -> Self {
        let data = Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .unwrap_or_default();
        let has = |key| data.lines().any(|line| line == key);
        Self {
            blank: has("blank"),
            hide_links: has("hide_links"),
            cool: has("cool"),
            google: has("google"),
            keep_session_cookies: has("keep_session_cookies"),
        }
    }

    fn save(self) -> std::io::Result<()> {
        let Some(path) = Self::path() else {
            return Ok(());
        };
        std::fs::create_dir_all(path.parent().unwrap())?;
        let data = [
            (self.blank, "blank"),
            (self.hide_links, "hide_links"),
            (self.cool, "cool"),
            (self.google, "google"),
            (self.keep_session_cookies, "keep_session_cookies"),
        ]
        .into_iter()
        .filter_map(|(on, key)| on.then_some(key))
        .collect::<Vec<_>>()
        .join("\n");
        std::fs::write(path, data)
    }
}

thread_local! {
    static PREFS: RefCell<Preferences> = RefCell::new(Preferences::load());
    static HOME: String = super::html_data_url(include_str!("../../resources/home.html"));
    static WINDOW_CLOSE: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
    static WINDOWS: RefCell<std::collections::BTreeMap<i32, Ui>> = const { RefCell::new(std::collections::BTreeMap::new()) };
    static CURRENT: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
    static NEXT_ID: std::cell::Cell<i32> = const { std::cell::Cell::new(1) };
}

// UI commands follow focus, but asynchronous CEF callbacks must be routed
// to their originating window, even while another window is in front.
struct WindowState;
static UI: WindowState = WindowState;

impl WindowState {
    fn with_borrow<R>(&self, f: impl FnOnce(Option<&Ui>) -> R) -> R {
        WINDOWS.with_borrow(|all| f(all.get(&CURRENT.get())))
    }
    fn with_borrow_mut<R>(&self, f: impl FnOnce(Option<&mut Ui>) -> R) -> R {
        WINDOWS.with_borrow_mut(|all| f(all.get_mut(&CURRENT.get())))
    }
}

pub fn activate(window: &Window) {
    CURRENT.set(window.id());
    let bar = WINDOWS.with_borrow_mut(|all| {
        let ui = all.get_mut(&window.id())?;
        ui.bookmarks.take_dirty().then(|| ui.bookmarks.clone())
    });
    if let Some(bar) = bar {
        bar.rebuild();
    }
}

pub fn in_window<R>(id: i32, f: impl FnOnce() -> R) -> R {
    let old = CURRENT.replace(id);
    let result = f();
    CURRENT.set(old);
    result
}

pub fn for_browser<R>(id: i32, f: impl FnOnce() -> R) -> R {
    let key = WINDOWS.with_borrow(|all| {
        all.iter().find_map(|(&key, ui)| {
            ui.tabs
                .iter()
                .any(|t| t.view.browser().is_some_and(|b| b.identifier() == id))
                .then_some(key)
        })
    });
    in_window(key.unwrap_or(0), f)
}

pub fn persist_session_cookies() -> bool {
    PREFS.with_borrow(|p| p.keep_session_cookies)
}

pub fn apply_theme(window: &Window) {
    theme::apply_field_colors(window, PREFS.with_borrow(|p| p.cool));
}

pub fn home_url() -> String {
    let prefs = PREFS.with_borrow(|p| *p);
    HOME.with(|base| {
        let mut url = base.clone();
        let flags = [
            (super::session::tor(), "tor"),
            (super::session::private(), "private"),
            (prefs.blank, "blank"),
            (prefs.cool, "cool"),
            (prefs.google, "google"),
            // Hell nur markieren; Dunkel ist der Default ohne Flag.
            (theme::mode() == Mode::Light, "light"),
        ];
        for (on, key) in flags {
            if on {
                url.push(if url.len() == base.len() { '#' } else { '&' });
                url.push_str(key);
            }
        }
        url
    })
}

fn is_home(url: &str) -> bool {
    HOME.with(|base| url.split('#').next() == Some(base.as_str()))
}

struct Tab {
    view: BrowserView,
    title: String,
    url: String,
    sleeping: bool,
    loading: bool,
    progress: u8,
    favicon: Option<String>,
    icon_request: u64,
}

struct Ui {
    bookmarks: bookmarks::Bar,
    omnibox: omnibox::Omnibox,
    toolbar: Toolbar,
    layout: BoxLayout,
    tabstrip: BrowserView,
    recovery_bar: Panel,
    recovery_button: LabelButton,
    tabs: Vec<Tab>,
    current: usize,
    last_web: Option<i32>,
    notice: String,
    closed: Vec<String>,
}

fn active() -> Option<BrowserView> {
    UI.with_borrow(|state| {
        let ui = state?;
        Some(ui.tabs.get(ui.current)?.view.clone())
    })
}

fn current_url(view: &BrowserView) -> String {
    view.browser()
        .and_then(|b| b.main_frame())
        .map(|f| CefString::from(&f.url()).to_string())
        .unwrap_or_default()
}

fn address() -> Option<Textfield> {
    UI.with_borrow(|ui| Some(ui?.toolbar.address.clone()))
}

fn display_url(url: &str) {
    if let Some(browser) = active().and_then(|view| view.browser()) {
        update_navigation(&browser);
    }
    update_security(url);
    if let Some(badge) = UI.with_borrow(|ui| ui?.toolbar.shield.clone()) {
        update_shield(&badge);
    }
    bookmarks::refresh(url);
    if let Some(bar) = address() {
        bar.set_text(Some(&CefString::from(pages::address(url))));
    }
    omnibox::hide();
}

fn update_navigation(browser: &Browser) {
    UI.with_borrow(|ui| {
        if let Some(ui) = ui {
            ui.toolbar.back.set_enabled(browser.can_go_back());
            ui.toolbar.forward.set_enabled(browser.can_go_forward());
        }
    });
}

pub fn update_address(browser: &Browser, url: &str) {
    if let Some((i, _, _)) = tab_position(browser.identifier()) {
        let (title, same_document) = UI.with_borrow_mut(|ui| {
            let ui = ui.unwrap();
            let old = &ui.tabs[i].url;
            let same_document = url.starts_with("data:")
                && old != url
                && old.split('#').next() == url.split('#').next();
            ui.tabs[i].url = url.to_owned();
            (ui.tabs[i].title.clone(), same_document)
        });
        omnibox::record(url, &title);
        recovery::checkpoint();
        if same_document && let Some(frame) = browser.main_frame() {
            pages::loaded(browser, &frame);
        }
    }
    if active()
        .and_then(|v| v.browser())
        .is_some_and(|b| b.identifier() == browser.identifier())
    {
        display_url(url);
    }
}

// Return false for a background tab so it cannot change the window title.
pub fn update_title(browser: &Browser, title: &str) -> bool {
    let (active, recorded) = UI.with_borrow_mut(|state| {
        let Some(ui) = state else {
            return (true, None);
        };
        for (i, tab) in ui.tabs.iter_mut().enumerate() {
            if tab
                .view
                .browser()
                .is_some_and(|b| b.identifier() == browser.identifier())
            {
                tab.title = title.to_string();
                return (i == ui.current, Some((tab.url.clone(), title.to_string())));
            }
        }
        (true, None)
    });
    refresh_tabs();
    if let Some((url, title)) = recorded {
        omnibox::record(&url, &title);
    }
    active
}

/// Ladezustand eines Tabs aktualisieren (fuer das Symbol in der Tab-Leiste).
pub fn set_loading(browser: &Browser, loading: bool) {
    let Some((index, current, _)) = tab_position(browser.identifier()) else {
        return;
    };
    if index == current {
        update_navigation(browser);
    }
    if UI.with_borrow_mut(|state| {
        let tab = &mut state.unwrap().tabs[index];
        if !loading {
            tab.progress = 0;
        }
        std::mem::replace(&mut tab.loading, loading) == loading
    }) {
        return;
    }
    refresh_tabs();
    if index == current {
        set_reload_loading(loading);
        bookmarks::refresh_progress();
    }
}

pub fn set_progress(browser: &Browser, progress: f64) {
    let Some((index, current, _)) = tab_position(browser.identifier()) else {
        return;
    };
    let percent = (progress.clamp(0., 1.) * 100.) as u8;
    let changed = UI.with_borrow_mut(|ui| {
        let tab = &mut ui.unwrap().tabs[index];
        tab.loading && std::mem::replace(&mut tab.progress, percent) != percent
    });
    if changed && index == current {
        bookmarks::refresh_progress();
    }
}

fn lifecycle(view: &BrowserView, state: &str) -> bool {
    let Some(host) = view.browser().and_then(|b| b.host()) else {
        return false;
    };
    let Some(mut params) = dictionary_value_create() else {
        return false;
    };
    params.set_string(
        Some(&CefString::from("state")),
        Some(&CefString::from(state)),
    );
    host.execute_dev_tools_method(
        0,
        Some(&CefString::from("Page.setWebLifecycleState")),
        Some(&mut params),
    ) != 0
}

fn sleep_background() {
    let views = UI.with_borrow(|ui| {
        let Some(ui) = ui else { return vec![] };
        ui.tabs
            .iter()
            .enumerate()
            .filter(|(i, t)| {
                *i != ui.current
                    && !t.sleeping
                    && pages::identify(&t.url).is_none()
                    && t.view.browser().is_some_and(|b| b.is_loading() == 0)
            })
            .map(|(i, t)| (i, t.view.clone()))
            .collect::<Vec<_>>()
    });
    for (i, view) in views {
        if lifecycle(&view, "frozen") {
            UI.with_borrow_mut(|ui| ui.unwrap().tabs[i].sleeping = true);
        }
    }
    refresh_tabs();
}

fn switch(index: usize) {
    let Some((old, view, title, loading)) = UI.with_borrow_mut(|state| {
        let ui = state?;
        let tab = ui.tabs.get(index)?;
        let old = ui.tabs[ui.current].view.clone();
        if recovery::safe(&ui.tabs[ui.current].url) {
            ui.last_web = old.browser().map(|b| b.identifier());
        }
        ui.current = index;
        Some((old, tab.view.clone(), tab.title.clone(), tab.loading))
    }) else {
        return;
    };
    if UI.with_borrow_mut(|ui| std::mem::take(&mut ui.unwrap().tabs[index].sleeping)) {
        lifecycle(&view, "active");
    }
    old.set_visible(0);
    view.set_visible(1);
    view.invalidate_layout();
    set_reload_loading(loading);
    bookmarks::refresh_progress();
    if let Some(window) = view.window() {
        window.set_title(Some(&CefString::from(title.as_str())));
        window.layout();
    }
    display_url(&current_url(&view));
    view.request_focus();
    pages::refresh();
    refresh_tabs();
    recovery::checkpoint();
}

pub fn new_tab(url: &str) {
    try_new_tab(url);
}

fn try_new_tab(url: &str) -> bool {
    let Some(host) = active().and_then(|v| v.browser()).and_then(|b| b.host()) else {
        return false;
    };
    let mut delegate = super::simple_app::SimpleBrowserViewDelegate::new(RuntimeStyle::ALLOY);
    let Some(view) = browser_view_create(
        host.client().as_mut(),
        Some(&CefString::from(url)),
        Some(&BrowserSettings::default()),
        None,
        host.request_context().as_mut(),
        Some(&mut delegate),
    ) else {
        return false;
    };
    let attached = attach_tab(&view);
    if attached && is_home(url) {
        focus_address();
    }
    attached
}

// Keep the original BrowserView: OAuth popups rely on their opener and session.
pub fn attach_tab(view: &BrowserView) -> bool {
    let Some(window) = active().and_then(|v| v.window()) else {
        return false;
    };
    let Some(layout) = UI.with_borrow(|state| state.as_ref().map(|ui| ui.layout.clone())) else {
        return false;
    };
    view.set_prefer_accelerators(1);
    let index = UI.with_borrow_mut(|state| {
        let ui = state.unwrap();
        ui.tabs.push(Tab {
            view: view.clone(),
            title: "Oxyd".into(),
            url: String::new(),
            sleeping: false,
            loading: view.browser().is_some_and(|b| b.is_loading() != 0),
            progress: 0,
            favicon: None,
            icon_request: 0,
        });
        ui.tabs.len() - 1
    });
    let mut child = View::from(view);
    window.add_child_view(Some(&mut child));
    layout.set_flex_for_view(Some(&mut child), 1);
    switch(index);
    true
}

fn close_tab() {
    if let Some(host) = active()
        .and_then(|view| view.browser())
        .and_then(|b| b.host())
    {
        host.close_browser(0);
    }
}

// CEF's default close action destroys the top-level window. Defer removing
// just this view until DoClose has returned and the handler lock is released.
wrap_task! {
    struct RemoveTab { id: i32, }
    impl Task {
        fn execute(&self) {
            for_browser(self.id, || remove_tab(self.id));
        }
    }
}

fn tab_position(id: i32) -> Option<(usize, usize, usize)> {
    UI.with_borrow(|state| {
        let ui = state?;
        let index = ui
            .tabs
            .iter()
            .position(|tab| tab.view.browser().is_some_and(|b| b.identifier() == id))?;
        Some((index, ui.current, ui.tabs.len()))
    })
}

pub fn handle_close(id: i32) -> bool {
    if WINDOW_CLOSE.with(|pending| pending.get() == Some(id)) {
        WINDOW_CLOSE.with(|pending| pending.set(None));
        return false;
    }
    if !tab_position(id).is_some_and(|(_, _, len)| len > 1) {
        return false;
    }
    post_task(ThreadId::UI, Some(&mut RemoveTab::new(id))) != 0
}

fn remove_tab(id: i32) {
    let Some((index, current, len)) = tab_position(id) else {
        return;
    };
    if len == 1 {
        if let Some(window) = active().and_then(|v| v.window()) {
            window.close();
        }
        return;
    }
    if current == index {
        switch(if index + 1 < len {
            index + 1
        } else {
            index - 1
        });
    }
    let view = UI.with_borrow_mut(|state| {
        let ui = state.unwrap();
        let tab = ui.tabs.remove(index);
        if matches!(
            tab.url.split_once(':'),
            Some(("http" | "https" | "file", _))
        ) {
            if ui.closed.len() == 25 {
                ui.closed.remove(0);
            }
            ui.closed.push(tab.url);
        }
        if ui.current > index {
            ui.current -= 1;
        }
        tab.view
    });
    recovery::checkpoint();
    if let Some(window) = view.window() {
        window.remove_child_view(Some(&mut View::from(&view)));
        window.layout();
    }
    refresh_tabs();
    pages::refresh();
}

pub fn can_close() -> i32 {
    let views = UI.with_borrow(|state| {
        state
            .as_ref()
            .map(|ui| ui.tabs.iter().map(|t| t.view.clone()).collect::<Vec<_>>())
            .unwrap_or_default()
    });
    for view in views {
        let Some(browser) = view.browser() else {
            continue;
        };
        if let Some(host) = browser.host() {
            WINDOW_CLOSE.with(|pending| pending.set(Some(browser.identifier())));
            if host.try_close_browser() == 0 {
                return 0;
            }
            WINDOW_CLOSE.with(|pending| pending.set(None));
        }
    }
    1
}

pub fn clear(id: i32) {
    let old = WINDOWS.with_borrow_mut(|all| all.remove(&id));
    drop(old);
    recovery::checkpoint();
}

fn focus_address() {
    if let Some(bar) = address() {
        bar.request_focus();
        bar.select_all(0);
        // Keep the new-tab shortcuts and bookmark drop targets visible until
        // the user types or opens suggestions with an arrow key.
        omnibox::hide();
    }
}

pub fn command(id: i32) {
    match id {
        WINDOW => {
            if let Some(host) = active().and_then(|v| v.browser()).and_then(|b| b.host()) {
                let _ = super::simple_app::new_window(&host);
            }
        }
        PRIVATE => super::session::open(false, None),
        TOR => super::session::open(true, None),
        SETTINGS => pages::open("settings"),
        WORKSPACES => pages::open("workspaces"),
        RESEARCH => pages::open("research"),
        NEW => new_tab(&home_url()),
        CLOSE => close_tab(),
        REOPEN => {
            if let Some(url) = UI.with_borrow_mut(|ui| ui?.closed.pop()) {
                new_tab(&url);
            } else if recovery::count() > 0 {
                recovery::restore();
            }
        }
        RESTORE => recovery::restore(),
        SLEEP => sleep_background(),
        MOVE_LEFT | MOVE_RIGHT => tabs::move_current(id == MOVE_RIGHT),
        NEXT => {
            let i = UI.with_borrow(|s| s.as_ref().map(|ui| (ui.current + 1) % ui.tabs.len()));
            if let Some(i) = i {
                switch(i);
            }
        }
        ADDRESS => focus_address(),
        GO_HOME => {
            if let Some(view) = active() {
                navigate(&view, &home_url());
                view.request_focus();
            }
        }
        BOOKMARK => bookmarks::toggle(),
        PRINT => {
            if let Some(host) = active().and_then(|v| v.browser()).and_then(|b| b.host()) {
                host.print();
            }
        }
        BLOCKER_SITE => {
            let Some(view) = active() else { return };
            let url = current_url(&view);
            let Some(host) = super::adblock::host_of(&url) else {
                return;
            };
            super::adblock::toggle_site(&host);
            // Network rules only apply to requests made after the change.
            navigate(&view, &url);
        }
        DIAGNOSE if super::session::tor() => new_tab("https://check.torproject.org/"),
        EXTENSIONS | HISTORY | DOWNLOADS | PASSWORDS | AUTOFILL | PERFORMANCE => {
            if super::session::private() {
                return;
            }
            if let Some(host) = active().and_then(|v| v.browser()).and_then(|b| b.host()) {
                let url = match id {
                    HISTORY => "chrome://history/",
                    DOWNLOADS => "chrome://downloads/",
                    PASSWORDS => "chrome://password-manager/passwords",
                    AUTOFILL => "chrome://settings/autofill",
                    PERFORMANCE => "chrome://settings/performance",
                    _ => "chrome://extensions/",
                };
                super::simple_app::manager(&host, url);
            }
        }
        FIRST_TAB.. => switch((id - FIRST_TAB) as usize),
        SEARCH | COOL | KEEP_SESSION_COOKIES | GOOGLE | DUCK => {
            let mut prefs = PREFS.with_borrow(|p| *p);
            match id {
                SEARCH => prefs.blank = !prefs.blank,
                COOL => prefs.cool = !prefs.cool,
                KEEP_SESSION_COOKIES => prefs.keep_session_cookies = !prefs.keep_session_cookies,
                _ => prefs.google = id == GOOGLE,
            }
            if let Err(e) = pages::save_preferences(prefs) {
                eprintln!("Oxyd: Einstellungen: {e}");
            }
        }
        _ => {}
    }
}

wrap_menu_model_delegate! {
    struct MenuActions;
    impl MenuModelDelegate {
        fn execute_command(&self, _model: Option<&mut MenuModel>, id: i32, _flags: EventFlags) {
            command(id);
        }
    }
}

fn shield_items(model: &MenuModel, details: bool) {
    use super::adblock;
    let Some(view) = active() else { return };
    let Some(browser) = view.browser() else {
        return;
    };
    let page = adblock::page_blocks(browser.identifier());
    let host = adblock::host_of(&current_url(&view));
    let info = |id, text: &str| {
        model.add_item(id, Some(&CefString::from(text)));
        model.set_enabled(id, 0);
    };
    if details {
        info(60, host.as_deref().unwrap_or("Oxyd Shield"));
    }
    if adblock::ready() {
        info(
            BLOCKER_INFO,
            &format!("Auf dieser Seite: {} blockiert", page.total),
        );
    } else {
        info(BLOCKER_INFO, "Werbeblocker wird geladen …");
    }
    if let Some(host) = host {
        model.add_check_item(
            BLOCKER_SITE,
            Some(&CefString::from("Werbeblocker auf dieser Seite")),
        );
        model.set_checked(BLOCKER_SITE, (!adblock::site_allowed(&host)) as i32);
    }
    if details {
        model.add_separator();
        let mut domains: Vec<_> = page.domains.into_iter().collect();
        domains.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        let mut other = page.total;
        for (i, (host, count)) in domains.iter().take(10).enumerate() {
            info(61 + i as i32, &format!("{count} ×   {host}"));
            other -= count;
        }
        if other > 0 {
            info(71, &format!("{other} weitere Anfragen"));
        }
        info(
            72,
            &format!("Gesamte Sitzung: {} blockiert", adblock::blocked_count()),
        );
    }
}

fn menu(button: &Button, action: Action) {
    let Some(window) = button.window() else {
        return;
    };
    let Some(mut model) = menu_model_create(Some(&mut MenuActions::new())) else {
        return;
    };
    if matches!(action, Action::Shield) {
        shield_items(&model, true);
    } else if matches!(action, Action::Tabs) {
        UI.with_borrow(|s| {
            if let Some(ui) = s {
                for (i, tab) in ui.tabs.iter().enumerate() {
                    let id = FIRST_TAB + i as i32;
                    let title = tab
                        .title
                        .chars()
                        .take(50)
                        .collect::<String>()
                        .replace('&', "&&");
                    let title = if tab.sleeping {
                        format!("❄  {title}")
                    } else {
                        title
                    };
                    model.add_radio_item(id, Some(&CefString::from(title.as_str())), 1);
                    model.set_checked(id, (i == ui.current) as i32);
                }
            }
        });
        model.add_separator();
        model.add_item(NEW, Some(&CefString::from("Neuer Tab    Strg+T")));
        model.add_item(CLOSE, Some(&CefString::from("Tab schließen    Strg+W")));
        model.add_item(
            REOPEN,
            Some(&CefString::from("Tab wieder öffnen    Strg+Umschalt+T")),
        );
        model.set_enabled(
            REOPEN,
            (UI.with_borrow(|ui| ui.is_some_and(|u| !u.closed.is_empty())) || recovery::count() > 0)
                as i32,
        );
        model.add_item(
            SLEEP,
            Some(&CefString::from(
                "Hintergrundtabs pausieren    Strg+Umschalt+Y",
            )),
        );
        model.set_enabled(
            SLEEP,
            UI.with_borrow(|ui| ui.is_some_and(|u| u.tabs.len() > 1)) as i32,
        );
    } else {
        let p = PREFS.with_borrow(|p| *p);
        if super::session::private() {
            model.add_item(
                MODE,
                Some(&CefString::from(super::session::status().as_str())),
            );
            model.set_enabled(MODE, 0);
        } else {
            if recovery::count() > 0 {
                model.add_item(
                    RESTORE,
                    Some(&CefString::from(
                        format!("Sitzung wiederherstellen ({} Tabs)", recovery::count()).as_str(),
                    )),
                );
            }
            model.add_item(WINDOW, Some(&CefString::from("Neues Fenster    Strg+N")));
        }
        model.add_item(
            PRIVATE,
            Some(&CefString::from("Privates Fenster    Strg+Umschalt+N")),
        );
        model.add_item(
            TOR,
            Some(&CefString::from(if super::session::tor() {
                "Neue Tor-Identität in neuem Fenster"
            } else {
                "Privat mit Tor (Beta)    Alt+Umschalt+N"
            })),
        );
        if !super::session::private() {
            model.add_separator();
            if pages::persistent() {
                model.add_item(WORKSPACES, Some(&CefString::from("Arbeitsbereiche")));
                model.add_item(RESEARCH, Some(&CefString::from("Recherche · Quellen")));
            }
            for (id, label) in [
                (HISTORY, "Verlauf    Strg+H"),
                (DOWNLOADS, "Downloads    Strg+J"),
                (PASSWORDS, "Passwörter"),
                (AUTOFILL, "Adressen und Autofill"),
                (PERFORMANCE, "Leistung"),
                (EXTENSIONS, "Erweiterungen"),
            ] {
                model.add_item(id, Some(&CefString::from(label)));
            }
        } else if super::session::tor() {
            model.add_item(DIAGNOSE, Some(&CefString::from("Tor-Verbindung prüfen")));
        }
        if super::adblock::enabled() {
            shield_items(&model, false);
        }
        for (i, text) in super::simple_handler::download_progress()
            .iter()
            .enumerate()
        {
            let item = 50 + i as i32;
            model.add_item(item, Some(&CefString::from(text.as_str())));
            model.set_enabled(item, 0);
        }
        model.add_item(GO_HOME, Some(&CefString::from("Startseite")));
        model.add_item(PRINT, Some(&CefString::from("Drucken    Strg+P")));
        model.add_separator();
        model.add_item(SETTINGS, Some(&CefString::from("Einstellungen")));
        for (id, label, on) in [
            (SEARCH, "Suchfeld auf der Startseite", !p.blank),
            (COOL, "Blaue Akzente", p.cool),
        ] {
            model.add_check_item(id, Some(&CefString::from(label)));
            model.set_checked(id, on as i32);
        }
        if super::session::profile().is_some() {
            model.add_check_item(
                KEEP_SESSION_COOKIES,
                Some(&CefString::from(
                    "Sitzungscookies behalten (ab nächstem Start)",
                )),
            );
            model.set_checked(KEEP_SESSION_COOKIES, p.keep_session_cookies as i32);
        }
        model.add_separator();
        for (id, label, on) in [
            (DUCK, "Suche: DuckDuckGo", !p.google),
            (GOOGLE, "Suche: Google", p.google),
        ] {
            model.add_radio_item(id, Some(&CefString::from(label)), 1);
            model.set_checked(id, on as i32);
        }
    }
    for (kind, color) in theme::menu_colors() {
        model.set_color_at(-1, kind, color);
    }
    let r = button.bounds_in_screen();
    window.show_menu(
        Some(&mut model),
        Some(&Point {
            x: r.x + r.width,
            y: r.y + r.height + 4,
        }),
        MenuAnchorPosition::TOPRIGHT,
    );
}
fn navigate(browser_view: &BrowserView, url: &str) {
    if !super::session::tor() && super::session::onion(url) {
        super::session::open(true, Some(url));
        return;
    }
    if let Some(frame) = browser_view.browser().and_then(|b| b.main_frame()) {
        frame.load_url(Some(&CefString::from(url)));
    }
}

fn resolve_input(input: &str, home_url: &str) -> String {
    let value = input.trim();
    if value.is_empty()
        || value.eq_ignore_ascii_case("home")
        || value.eq_ignore_ascii_case("oxyd://home")
        || value.eq_ignore_ascii_case("oxyd:home")
    {
        return home_url.to_string();
    }

    let lower = value.to_ascii_lowercase();
    if lower.starts_with("oxyd:") {
        return pages::resolve(&lower).unwrap_or_else(|| home_url.to_string());
    }
    let has_scheme = [
        "http://",
        "https://",
        "file://",
        "about:",
        "data:",
        "chrome:",
        "view-source:",
        "devtools:",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix));
    if has_scheme {
        return value.to_string();
    }

    let local = lower.starts_with("localhost")
        || lower.starts_with("127.0.0.1")
        || lower.starts_with("[::1]");
    if local {
        return format!("http://{value}");
    }

    if lower.contains(".onion") && !value.contains("://") {
        return format!("http://{value}");
    }
    if !value.contains(' ') && (value.contains('.') || value.contains(':')) {
        return format!("https://{value}");
    }

    format!(
        "{}{}",
        PREFS.with_borrow(|p| if p.google {
            "https://www.google.com/search?q="
        } else {
            "https://duckduckgo.com/?q="
        }),
        percent_encode(value)
    )
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

wrap_task! {
    struct SelectAllAddress {
        textfield: Textfield,
        initial: String,
    }

    impl Task {
        fn execute(&self) {
            // Nur, wenn der Fokus wirklich noch in der Adressleiste liegt und
            // nicht bereits getippt wurde. Sonst löscht die verzögerte Auswahl
            // bei schneller Eingabe den ersten Buchstaben.
            if self.textfield.has_focus() != 0
                && CefString::from(&self.textfield.text()).to_string() == self.initial
            {
                self.textfield.select_all(0);
                omnibox::hide();
            }
        }
    }
}

wrap_task! {
    struct UpdateSuggestions {
        textfield: Textfield,
    }

    impl Task {
        fn execute(&self) {
            if self.textfield.has_focus() != 0 {
                let text = CefString::from(&self.textfield.text()).to_string();
                omnibox::show_for_text(&text);
            }
        }
    }
}

wrap_task! {
    struct HideSuggestions;

    impl Task {
        fn execute(&self) {
            if address().is_none_or(|field| field.has_focus() == 0) {
                omnibox::hide();
            }
        }
    }
}

wrap_textfield_delegate! {
    struct AddressBarDelegate { last_text: RefCell<String> }

    impl ViewDelegate {
        fn on_focus(&self, view: Option<&mut View>) {
            // Der Klick setzt den Cursor NACH dem Focus-Event. Deshalb das
            // Selektieren kurz verzoegern, sonst kollabiert die Auswahl
            // wieder -- wie in einem echten Browser soll Tippen die alte
            // URL ersetzen.
            if let Some(textfield) = view.and_then(|v| v.as_textfield()) {
                let initial = CefString::from(&textfield.text()).to_string();
                self.last_text.replace(initial.clone());
                let mut task = SelectAllAddress::new(textfield.clone(), initial);
                post_delayed_task(ThreadId::UI, Some(&mut task), 10);
            }
        }

        fn on_blur(&self, _view: Option<&mut View>) {
            // Ein Klick auf einen Vorschlag darf das Menue nicht vor dem
            // Button-Event schliessen.
            let mut task = HideSuggestions::new();
            post_delayed_task(ThreadId::UI, Some(&mut task), 120);
        }
    }

    impl TextfieldDelegate {
        fn on_key_event(
            &self,
            textfield: Option<&mut Textfield>,
            event: Option<&KeyEvent>,
        ) -> i32 {
            let (Some(textfield), Some(event)) = (textfield, event) else {
                return 0;
            };
            let is_down = event.type_ == KeyEventType::RAWKEYDOWN
                || event.type_ == KeyEventType::KEYDOWN;
            if !is_down {
                return 0;
            }
            if event.windows_key_code == b'A' as i32
                && event.modifiers & EVENTFLAG_CONTROL_DOWN != 0
            {
                // Auswahl nur markieren; on_after_user_action schliesst die
                // Vorschlagsliste fuer Drag-and-drop.
                return 0;
            }
            let text = CefString::from(&textfield.text()).to_string();
            match event.windows_key_code {
                27 if omnibox::is_visible() => {
                    omnibox::hide();
                    return 1;
                }
                40 | 38 => {
                    if !omnibox::is_visible() {
                        omnibox::show_for_text(&text);
                    }
                    omnibox::move_selection(if event.windows_key_code == 40 { 1 } else { -1 });
                    return 1;
                }
                13 => {
                    omnibox::submit(&text);
                    return 1;
                }
                _ => {}
            }
            0
        }

        fn on_after_user_action(&self, textfield: Option<&mut Textfield>) {
            if let Some(textfield) = textfield {
                let text = CefString::from(&textfield.text()).to_string();
                let changed = *self.last_text.borrow() != text;
                self.last_text.replace(text);
                if !changed {
                    // Nur Auswahl/Cursor bewegt: Vorschlaege schliessen,
                    // damit Drag-and-drop aus der Adressleiste freie Bahn hat.
                    omnibox::hide();
                } else {
                    let mut task = UpdateSuggestions::new(textfield.clone());
                    post_task(ThreadId::UI, Some(&mut task));
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum PanelKind {
    Toolbar,
    Surface,
    Border,
}

impl PanelKind {
    fn color(self) -> u32 {
        let palette = theme::palette();
        match self {
            Self::Toolbar => palette.toolbar,
            Self::Surface => palette.surface,
            Self::Border => palette.border,
        }
    }
}

wrap_panel_delegate! {
    struct ThemePanel { kind: PanelKind, }
    impl ViewDelegate {
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(self.kind.color());
            }
        }
    }
    impl PanelDelegate {}
}

fn themed_panel(kind: PanelKind) -> Option<Panel> {
    let panel = panel_create(Some(&mut ThemePanel::new(kind)))?;
    panel.set_background_color(kind.color());
    Some(panel)
}

#[derive(Clone, Copy)]
enum Action {
    Back,
    Forward,
    Reload,
    Bookmark,
    Shield,
    Tabs,
    Menu,
}

wrap_button_delegate! {
    struct ToolbarButton { action: Action, }
    impl ViewDelegate {
        // Flaeche aus den Design-Tokens, damit die Icons in beiden Themen
        // lesbar bleiben.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(theme::palette().toolbar);
            }
        }
    }
    impl ButtonDelegate {
        fn on_button_pressed(&self, button: Option<&mut Button>) {
            let Some(view) = active() else { return };
            let Some(browser) = view.browser() else { return };
            match self.action {
                Action::Back => browser.go_back(),
                Action::Forward => browser.go_forward(),
                Action::Reload => {
                    if browser.is_loading() != 0 {
                        browser.stop_load();
                    } else {
                        browser.reload();
                    }
                }
                Action::Bookmark => command(BOOKMARK),
                Action::Tabs | Action::Menu | Action::Shield => {
                    if let Some(button) = button { menu(button, self.action); }
                }
            }
        }
    }
}

fn add_button(panel: &Panel, action: Action, tooltip: &str, bytes: &[u8]) -> Option<LabelButton> {
    let mut delegate = ToolbarButton::new(action);
    let button = label_button_create(Some(&mut delegate), Some(&CefString::from("")))?;
    let mut image = image_create()?;
    image.add_png(2.0, Some(bytes));
    button.set_image(ButtonState::NORMAL, Some(&mut image));
    if matches!(action, Action::Back | Action::Forward)
        && let Some(mut disabled) = super::icons::dimmed(&image)
    {
        button.set_image(ButtonState::DISABLED, Some(&mut disabled));
    }
    button.set_horizontal_alignment(HorizontalAlignment::CENTER);
    button.set_tooltip_text(Some(&CefString::from(tooltip)));
    button.set_accessible_name(Some(&CefString::from(tooltip)));
    button.set_ink_drop_enabled(1);
    panel.add_child_view(Some(&mut View::from(&button)));
    Some(button)
}

wrap_task! {
    struct UpdateTorBadge { button: LabelButton, }
    impl Task {
        fn execute(&self) {
            if self.button.is_valid() == 0 || self.button.is_attached() == 0 { return; }
            let status = super::session::status();
            let label = if status.contains("gesperrt") {
                "Tor · offline".to_string()
            } else if status.contains("100%") {
                "Tor".to_string()
            } else {
                let progress = status.split_whitespace().last().filter(|s| s.ends_with('%')).unwrap_or("…");
                format!("Tor {progress}")
            };
            if CefString::from(&self.button.text()).to_string() != label {
                self.button.set_text(Some(&CefString::from(label.as_str())));
                if let Some(window) = self.button.window() { window.layout(); }
            }
            self.button.set_tooltip_text(Some(&CefString::from(status.as_str())));
            post_delayed_task(ThreadId::UI, Some(&mut UpdateTorBadge::new(self.button.clone())), 1000);
        }
    }
}

// Rein anzeigende Buttons ohne Aktion.
wrap_button_delegate! {
    struct StatusButton { bg: PanelKind, }
    impl ViewDelegate {
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(self.bg.color());
            }
        }
    }
    impl ButtonDelegate {}
}

#[derive(Clone, Copy)]
enum RecoveryAction {
    Restore,
    Dismiss,
}

fn run_recovery(action: RecoveryAction) {
    match action {
        RecoveryAction::Restore => recovery::restore(),
        RecoveryAction::Dismiss => recovery::discard(),
    }
}

wrap_task! {
    struct RecoveryTask { action: RecoveryAction, }
    impl Task {
        fn execute(&self) {
            run_recovery(self.action);
        }
    }
}

wrap_task! {
    struct SyncOverlays { window_id: i32, }
    impl Task {
        fn execute(&self) {
            in_window(self.window_id, sync_overlays);
        }
    }
}

wrap_button_delegate! {
    struct RecoveryButton { action: RecoveryAction, }
    impl ViewDelegate {
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(theme::palette().surface);
            }
        }
    }
    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {
            // Restore/dismiss may rebuild the window; defer until the click
            // callback has returned.
            if post_task(ThreadId::UI, Some(&mut RecoveryTask::new(self.action))) == 0 {
                run_recovery(self.action);
            }
        }
    }
}

fn recovery_restore_label(count: usize) -> String {
    format!("Sitzung wiederherstellen ({count} Tabs)")
}

fn recovery_bar() -> Option<(Panel, LabelButton)> {
    let bar = themed_panel(PanelKind::Surface)?;
    let layout = bar.set_to_box_layout(Some(&BoxLayoutSettings {
        horizontal: 1,
        between_child_spacing: theme::SPACE_SM,
        inside_border_insets: Insets {
            top: 6,
            left: theme::SPACE_MD,
            bottom: 6,
            right: theme::SPACE_MD,
        },
        cross_axis_alignment: AxisAlignment::CENTER,
        ..Default::default()
    }))?;
    let mut note_delegate = StatusButton::new(PanelKind::Surface);
    let note = label_button_create(
        Some(&mut note_delegate),
        Some(&CefString::from("Oxyd wurde nicht sauber beendet.")),
    )?;
    View::from(&note).set_background_color(theme::palette().surface);
    note.set_enabled_text_colors(theme::palette().text);
    note.set_horizontal_alignment(HorizontalAlignment::LEFT);
    note.set_focusable(0);
    note.set_minimum_size(Some(&Size {
        width: 0,
        height: 26,
    }));
    let mut note_view = View::from(&note);
    bar.add_child_view(Some(&mut note_view));
    layout.set_flex_for_view(Some(&mut note_view), 1);

    let count = recovery::count();
    let mut restore_delegate = RecoveryButton::new(RecoveryAction::Restore);
    let restore = label_button_create(
        Some(&mut restore_delegate),
        Some(&CefString::from(recovery_restore_label(count).as_str())),
    )?;
    View::from(&restore).set_background_color(theme::palette().surface);
    restore.set_enabled_text_colors(theme::palette().accent);
    restore.set_minimum_size(Some(&Size {
        width: 0,
        height: 26,
    }));
    let mut restore_view = View::from(&restore);
    bar.add_child_view(Some(&mut restore_view));

    let mut dismiss_delegate = RecoveryButton::new(RecoveryAction::Dismiss);
    let dismiss = label_button_create(
        Some(&mut dismiss_delegate),
        Some(&CefString::from("Verwerfen")),
    )?;
    View::from(&dismiss).set_background_color(theme::palette().surface);
    dismiss.set_enabled_text_colors(theme::palette().text_muted);
    dismiss.set_minimum_size(Some(&Size {
        width: 0,
        height: 26,
    }));
    let mut dismiss_view = View::from(&dismiss);
    bar.add_child_view(Some(&mut dismiss_view));

    bar.set_visible((count > 0) as i32);
    Some((bar, restore))
}

pub(super) fn refresh_recovery_bars() {
    let count = recovery::count();
    let mut windows = Vec::new();
    WINDOWS.with_borrow(|all| {
        for ui in all.values() {
            ui.recovery_bar.set_visible((count > 0) as i32);
            if count > 0 {
                ui.recovery_button.set_text(Some(&CefString::from(
                    recovery_restore_label(count).as_str(),
                )));
            }
            if let Some(window) = ui.tabs.first().and_then(|tab| tab.view.window()) {
                windows.push(window);
            }
        }
    });
    for window in windows {
        window.layout();
    }
}

struct Toolbar {
    panel: Panel,
    address: Textfield,
    back: LabelButton,
    forward: LabelButton,
    bookmark: LabelButton,
    reload: LabelButton,
    tabs: LabelButton,
    menu: LabelButton,
    security: LabelButton,
    shield: Option<LabelButton>,
    compact: bool,
}

impl Toolbar {
    fn set_layout(&mut self, compact: bool) -> Option<()> {
        let layout = self.panel.set_to_box_layout(Some(&BoxLayoutSettings {
            horizontal: 1,
            between_child_spacing: if compact { 0 } else { theme::SPACE_SM },
            inside_border_insets: theme::TOOLBAR_INSETS,
            cross_axis_alignment: AxisAlignment::CENTER,
            ..Default::default()
        }))?;
        layout.set_flex_for_view(Some(&mut View::from(&self.address)), 1);
        self.address
            .set_placeholder_text(Some(&CefString::from(if compact {
                "Suche"
            } else {
                "Suchen oder Adresse eingeben"
            })));
        let size = if compact {
            theme::COMPACT_BUTTON
        } else {
            theme::TOOLBAR_BUTTON
        };
        for button in [
            &self.back,
            &self.forward,
            &self.reload,
            &self.bookmark,
            &self.tabs,
            &self.menu,
        ] {
            button.set_minimum_size(Some(&size));
            button.set_maximum_size(Some(&size));
        }
        self.compact = compact;
        Some(())
    }
}

pub fn fit_toolbar(width: i32) {
    let compact = width < theme::COMPACT_WIDTH;
    UI.with_borrow_mut(|ui| {
        if let Some(ui) = ui
            && compact != ui.toolbar.compact
            && ui.toolbar.set_layout(compact).is_none()
        {
            eprintln!("Oxyd: Werkzeugleiste konnte nicht angepasst werden");
        }
    });
}

fn toolbar() -> Option<Toolbar> {
    let panel = themed_panel(PanelKind::Toolbar)?;
    macro_rules! icon {
        ($action:ident,$label:literal,$func:ident) => {
            add_button(&panel, Action::$action, $label, super::icons::$func())?
        };
    }
    let back = icon!(Back, "Zurück", back);
    let forward = icon!(Forward, "Vorwärts", forward);
    let reload = icon!(Reload, "Neu laden", reload);
    let bookmark = icon!(Bookmark, "Lesezeichen (Strg+D)", bookmark_outline);

    let security = label_button_create(
        Some(&mut StatusButton::new(PanelKind::Toolbar)),
        Some(&CefString::from("")),
    )?;
    View::from(&security).set_background_color(theme::palette().toolbar);
    security.set_horizontal_alignment(HorizontalAlignment::CENTER);
    security.set_minimum_size(Some(&Size {
        width: 28,
        height: 30,
    }));
    security.set_focusable(0);
    set_security_image(&security, "");
    panel.add_child_view(Some(&mut View::from(&security)));

    let address = textfield_create(Some(&mut AddressBarDelegate::new(RefCell::new(
        String::new(),
    ))))?;
    address.set_accessible_name(Some(&CefString::from("Adresse oder Suche")));
    panel.add_child_view(Some(&mut View::from(&address)));

    if super::session::private() {
        let label = if super::session::tor() {
            "Tor"
        } else {
            "Privat"
        };
        let mut delegate = ToolbarButton::new(Action::Menu);
        let badge = label_button_create(Some(&mut delegate), Some(&CefString::from(label)))?;
        let palette = theme::palette();
        badge.set_enabled_text_colors(if super::session::tor() {
            palette.tor
        } else {
            palette.private
        });
        if super::session::tor() {
            post_delayed_task(
                ThreadId::UI,
                Some(&mut UpdateTorBadge::new(badge.clone())),
                300,
            );
        }
        badge.set_focusable(0);
        panel.add_child_view(Some(&mut View::from(&badge)));
    }

    // Brave-artiges Shield rechts der Adressleiste. Die Zahl bleibt kompakt,
    // die ausfuehrliche Beschreibung liefert der Tooltip.
    let shield = if super::adblock::enabled() {
        let badge = label_button_create(
            Some(&mut ToolbarButton::new(Action::Shield)),
            Some(&CefString::from("0")),
        )?;
        View::from(&badge).set_background_color(theme::palette().toolbar);
        if let Some(mut image) = image_create() {
            image.add_png(2.0, Some(super::icons::shield()));
            badge.set_image(ButtonState::NORMAL, Some(&mut image));
        }
        badge.set_enabled_text_colors(theme::palette().text_muted);
        badge.set_horizontal_alignment(HorizontalAlignment::CENTER);
        badge.set_minimum_size(Some(&Size {
            width: 46,
            height: theme::TOOLBAR_BUTTON.height,
        }));
        badge.set_accessible_name(Some(&CefString::from("Blockierte Anfragen dieser Seite")));
        post_delayed_task(
            ThreadId::UI,
            Some(&mut UpdateBlockerBadge::new(badge.clone())),
            500,
        );
        panel.add_child_view(Some(&mut View::from(&badge)));
        Some(badge)
    } else {
        None
    };

    let tabs = icon!(Tabs, "Tabs (Strg+Tab)", tabs);
    let menu = icon!(Menu, "Anpassen und Erweiterungen", menu);

    let mut toolbar = Toolbar {
        panel,
        address,
        back,
        forward,
        bookmark,
        reload,
        tabs,
        menu,
        security,
        shield,
        compact: false,
    };
    toolbar.set_layout(false)?;
    Some(toolbar)
}

fn update_shield(button: &LabelButton) {
    let Some(view) = active() else { return };
    let Some(browser) = view.browser() else {
        return;
    };
    let disabled = super::adblock::host_of(&current_url(&view))
        .is_some_and(|host| super::adblock::site_allowed(&host));
    let p = theme::palette();
    let (text, tooltip, color) = if disabled {
        (
            "Aus".to_owned(),
            "Werbeblocker auf dieser Seite ausgeschaltet".to_owned(),
            p.warning,
        )
    } else if super::adblock::ready() {
        let n = super::adblock::page_count(browser.identifier());
        (
            n.to_string(),
            format!("Auf dieser Seite: {n} blockiert. Details anzeigen"),
            if n > 0 { p.success } else { p.text_muted },
        )
    } else {
        (
            "…".to_owned(),
            "Werbeblocker wird geladen …".to_owned(),
            p.text_muted,
        )
    };
    if CefString::from(&button.text()).to_string() != text {
        button.set_enabled_text_colors(color);
        button.set_text(Some(&CefString::from(text.as_str())));
        if let Some(window) = button.window() {
            window.layout();
        }
    }
    button.set_tooltip_text(Some(&CefString::from(tooltip.as_str())));
}

wrap_task! {
    struct UpdateBlockerBadge { button: LabelButton, }
    impl Task {
        fn execute(&self) {
            if self.button.is_valid() == 0 || self.button.is_attached() == 0 {
                return;
            }
            let Some(window) = self.button.window() else { return };
            in_window(window.id(), || update_shield(&self.button));
            post_delayed_task(
                ThreadId::UI,
                Some(&mut UpdateBlockerBadge::new(self.button.clone())),
                1000,
            );
        }
    }
}

/// Schloss-Symbol für Webadressen, sonst eine Lupe am selben Platz.
fn set_security_image(button: &LabelButton, url: &str) {
    let (bytes, tooltip) = if url.starts_with("https://") {
        (
            super::icons::security_secure(),
            "Verbindung verschlüsselt (HTTPS)",
        )
    } else if url.starts_with("http://") {
        (
            super::icons::security_insecure(),
            "Unverschlüsselte Verbindung (HTTP)",
        )
    } else {
        (super::icons::search(), "Suche oder Adresse")
    };
    button.set_tooltip_text(Some(&CefString::from(tooltip)));
    if let Some(mut image) = image_create() {
        image.add_png(2.0, Some(bytes));
        button.set_image(ButtonState::NORMAL, Some(&mut image));
    }
}

fn update_security(url: &str) {
    let button = UI.with_borrow(|ui| Some(ui?.toolbar.security.clone()));
    if let Some(button) = button {
        set_security_image(&button, url);
    }
}

/// Zwischen Neu laden und Stopp wechseln, solange der aktive Tab laeuft.
fn set_reload_loading(loading: bool) {
    let button = UI.with_borrow(|ui| Some(ui?.toolbar.reload.clone()));
    let Some(button) = button else {
        return;
    };
    let bytes = if loading {
        super::icons::stop()
    } else {
        super::icons::reload()
    };
    let tooltip = if loading {
        "Laden abbrechen"
    } else {
        "Neu laden"
    };
    button.set_tooltip_text(Some(&CefString::from(tooltip)));
    button.set_accessible_name(Some(&CefString::from(tooltip)));
    if let Some(mut image) = image_create() {
        image.add_png(2.0, Some(bytes));
        button.set_image(ButtonState::NORMAL, Some(&mut image));
    }
}

pub fn sync_overlays() {
    UI.with_borrow_mut(|state| {
        let Some(ui) = state else { return };
        ui.bookmarks.sync_overlay();
        if ui.omnibox.is_visible()
            && let Some(window) = ui.toolbar.address.window()
        {
            ui.omnibox.position(&window, &ui.toolbar.address);
        }
    });
}

pub fn build_ui(window: &mut Window, view: &BrowserView, start: &str) {
    let Some(layout) = window.set_to_box_layout(Some(&BoxLayoutSettings {
        horizontal: 0,
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    })) else {
        return;
    };
    let Some(toolbar) = toolbar() else {
        return;
    };
    let Some(omnibox) = omnibox::Omnibox::new(window) else {
        return;
    };

    let id = NEXT_ID.get();
    if id == 1 {
        recovery::load();
    }
    NEXT_ID.set(id + 1);
    window.set_id(id);

    let Some(tabstrip) = tabs::create(id) else {
        return;
    };
    let Some(bookmarks) = bookmarks::Bar::new(toolbar.bookmark.clone(), window) else {
        return;
    };
    let Some((recovery_bar, recovery_button)) = recovery_bar() else {
        return;
    };
    let mut row = View::from(&bookmarks.panel);
    let mut controls = View::from(&toolbar.panel);
    view.set_prefer_accelerators(1);
    window.set_background_color(theme::palette().window);
    activate(window);
    WINDOWS.with_borrow_mut(|all| {
        all.insert(
            id,
            Ui {
                bookmarks,
                omnibox,
                toolbar,
                layout: layout.clone(),
                tabstrip: tabstrip.clone(),
                recovery_bar: recovery_bar.clone(),
                recovery_button,
                tabs: vec![Tab {
                    view: view.clone(),
                    title: "Oxyd".into(),
                    url: String::new(),
                    sleeping: false,
                    loading: false,
                    progress: 0,
                    favicon: None,
                    icon_request: 0,
                }],
                current: 0,
                last_web: None,
                notice: String::new(),
                closed: Vec::new(),
            },
        )
    });
    display_url(start);
    let mut tabs = View::from(&tabstrip);
    window.add_child_view(Some(&mut tabs));
    window.add_child_view(Some(&mut controls));
    window.add_child_view(Some(&mut row));
    window.add_child_view(Some(&mut View::from(&recovery_bar)));
    let mut content = View::from(view);
    window.add_child_view(Some(&mut content));
    layout.set_flex_for_view(Some(&mut content), 1);
    UI.with_borrow_mut(|state| {
        if let Some(ui) = state {
            ui.bookmarks.attach_star_overlay(window);
        }
    });
    window.layout();
    UI.with_borrow(|state| {
        if let Some(ui) = state {
            ui.bookmarks.sync_overlay();
        }
    });
    refresh_tabs();
    refresh_recovery_bars();
    // Layout and button bounds settle after the first UI turn; sync the
    // internal overlays once more.
    post_delayed_task(ThreadId::UI, Some(&mut SyncOverlays::new(id)), 80);
    if !super::session::private() {
        window.set_accelerator(WINDOW, b'N'.into(), 0, 1, 0, 1);
    }
    window.set_accelerator(REOPEN, b'T'.into(), 1, 1, 0, 1);
    window.set_accelerator(SLEEP, b'Y'.into(), 1, 1, 0, 1);
    window.set_accelerator(MOVE_LEFT, 0x21, 1, 1, 0, 1);
    window.set_accelerator(MOVE_RIGHT, 0x22, 1, 1, 0, 1);
    window.set_accelerator(PRIVATE, b'N'.into(), 1, 1, 0, 1);
    window.set_accelerator(TOR, b'N'.into(), 1, 0, 1, 1);
    for (id, key) in [
        (PRINT, b'P'),
        (HISTORY, b'H'),
        (DOWNLOADS, b'J'),
        (BOOKMARK, b'D'),
        (NEW, b'T'),
        (CLOSE, b'W'),
        (NEXT, 9),
        (ADDRESS, b'L'),
    ] {
        window.set_accelerator(id, key.into(), 0, 1, 0, 1);
    }
}
