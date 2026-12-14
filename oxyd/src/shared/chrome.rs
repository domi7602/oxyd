//! One compact toolbar shared by all desktop tabs. CEF Views run on the UI thread.
mod bookmarks;
mod omnibox;
mod recovery;
use super::theme::{self, Mode};
use cef::*;
use std::cell::RefCell;
use std::path::PathBuf;

const NEW: i32 = 1;
const CLOSE: i32 = 2;
const NEXT: i32 = 3;
const ADDRESS: i32 = 4;
const EXTENSIONS: i32 = 5;
const SHOW_HOME: i32 = 6;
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
const FIRST_TAB: i32 = 100;

#[derive(Default, Clone, Copy)]
struct Preferences {
    hide_home: bool,
    blank: bool,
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
            hide_home: has("hide_home"),
            blank: has("blank"),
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
            (self.hide_home, "hide_home"),
            (self.blank, "blank"),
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

pub fn home_url() -> String {
    let prefs = PREFS.with_borrow(|p| *p);
    HOME.with(|base| {
        let mut url = base.clone();
        let flags = [
            (super::session::tor(), "tor"),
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
}

struct Ui {
    bookmarks: bookmarks::Bar,
    omnibox: omnibox::Omnibox,
    address: Textfield,
    home: LabelButton,
    reload: LabelButton,
    security: LabelButton,
    layout: BoxLayout,
    tabstrip: Panel,
    tabs: Vec<Tab>,
    current: usize,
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
    UI.with_borrow(|state| state.as_ref().map(|ui| ui.address.clone()))
}

fn display_url(url: &str) {
    update_security(url);
    bookmarks::refresh(url);
    if let Some(bar) = address() {
        bar.set_text(Some(&CefString::from(if is_home(url) { "" } else { url })));
    }
    omnibox::hide();
}

pub fn update_address(browser: &Browser, url: &str) {
    if let Some((i, _, _)) = tab_position(browser.identifier()) {
        let title = UI.with_borrow_mut(|ui| {
            let ui = ui.unwrap();
            ui.tabs[i].url = url.to_owned();
            ui.tabs[i].title.clone()
        });
        omnibox::record(url, &title);
        recovery::checkpoint();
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
    if UI.with_borrow_mut(|state| {
        std::mem::replace(&mut state.unwrap().tabs[index].loading, loading) == loading
    }) {
        return;
    }
    refresh_tabs();
    if index == current {
        set_reload_loading(loading);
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
                    && !is_home(&t.url)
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
    set_reload_loading(loading);
    if let Some(window) = view.window() {
        window.set_title(Some(&CefString::from(title.as_str())));
        window.layout();
    }
    display_url(&current_url(&view));
    view.request_focus();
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
        let text = CefString::from(&bar.text()).to_string();
        bar.request_focus();
        bar.select_all(0);
        omnibox::show_for_text(&text);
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
        NEXT => {
            let i = UI.with_borrow(|s| s.as_ref().map(|ui| (ui.current + 1) % ui.tabs.len()));
            if let Some(i) = i {
                switch(i);
            }
        }
        ADDRESS => focus_address(),
        BOOKMARK => bookmarks::toggle(),
        PRINT => {
            if let Some(host) = active().and_then(|v| v.browser()).and_then(|b| b.host()) {
                host.print();
            }
        }
        BLOCKER_SITE => {
            let Some(view) = active() else { return };
            let url = current_url(&view);
            let Some(host) = super::adblock::host_of(&url) else { return };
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
        _ => {
            let prefs = PREFS.with_borrow_mut(|p| {
                match id {
                    SHOW_HOME => p.hide_home = !p.hide_home,
                    SEARCH => p.blank = !p.blank,
                    COOL => p.cool = !p.cool,
                    KEEP_SESSION_COOKIES => p.keep_session_cookies = !p.keep_session_cookies,
                    GOOGLE | DUCK => p.google = id == GOOGLE,
                    _ => {}
                }
                *p
            });
            if let Err(e) = prefs.save() {
                eprintln!("Oxyd: Einstellungen: {e}");
            }
            if id == KEEP_SESSION_COOKIES {
                return;
            }
            bookmarks::sync_preferences();
            if let Some((home, views)) = UI.with_borrow(|s| {
                s.as_ref().map(|ui| {
                    (
                        ui.home.clone(),
                        ui.tabs.iter().map(|t| t.view.clone()).collect::<Vec<_>>(),
                    )
                })
            }) {
                home.set_visible((!prefs.hide_home) as i32);
                if let Some(w) = home.window() {
                    w.layout();
                }
                for view in views {
                    if is_home(&current_url(&view)) {
                        navigate(&view, &home_url());
                    }
                }
            }
        }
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

fn menu(button: &Button, tabs: bool) {
    let Some(window) = button.window() else {
        return;
    };
    let Some(mut model) = menu_model_create(Some(&mut MenuActions::new())) else {
        return;
    };
    if tabs {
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
            let status = if super::adblock::ready() {
                format!("Werbung: {} blockiert", super::adblock::blocked_count())
            } else {
                "Werbeblocker wird geladen …".to_string()
            };
            model.add_item(BLOCKER_INFO, Some(&CefString::from(status.as_str())));
            model.set_enabled(BLOCKER_INFO, 0);
            if let Some(host) = active()
                .map(|view| current_url(&view))
                .and_then(|url| super::adblock::host_of(&url))
            {
                let on = !super::adblock::site_allowed(&host);
                model.add_check_item(BLOCKER_SITE, Some(&CefString::from("Werbeblocker auf dieser Seite")));
                model.set_checked(BLOCKER_SITE, on as i32);
            }
        }
        for (i, text) in super::simple_handler::download_progress()
            .iter()
            .enumerate()
        {
            let item = 50 + i as i32;
            model.add_item(item, Some(&CefString::from(text.as_str())));
            model.set_enabled(item, 0);
        }
        model.add_item(PRINT, Some(&CefString::from("Drucken    Strg+P")));
        model.add_separator();
        for (id, label, on) in [
            (SHOW_HOME, "Startseiten-Button", !p.hide_home),
            (SEARCH, "Suchfeld auf der Startseite", !p.blank),
            (COOL, "Blaue Akzente", p.cool),
        ] {
            model.add_check_item(id, Some(&CefString::from(label)));
            model.set_checked(id, on as i32);
        }
        if super::session::profile().is_some() {
            model.add_check_item(
                KEEP_SESSION_COOKIES,
                Some(&CefString::from("Sitzungscookies behalten (ab nächstem Start)")),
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
    if let Some(browser) = browser_view.browser() {
        if let Some(frame) = browser.main_frame() {
            frame.load_url(Some(&CefString::from(url)));
        }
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
        return home_url.to_string();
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
    }

    impl Task {
        fn execute(&self) {
            // Nur, wenn der Fokus wirklich noch in der Adressleiste liegt.
            if self.textfield.has_focus() != 0 {
                self.textfield.select_all(0);
                let text = CefString::from(&self.textfield.text()).to_string();
                omnibox::show_for_text(&text);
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
    struct AddressBarDelegate {}

    impl ViewDelegate {
        fn on_focus(&self, view: Option<&mut View>) {
            // Der Klick setzt den Cursor NACH dem Focus-Event. Deshalb das
            // Selektieren kurz verzoegern, sonst kollabiert die Auswahl
            // wieder -- wie in einem echten Browser soll Tippen die alte
            // URL ersetzen.
            if let Some(textfield) = view.and_then(|v| v.as_textfield()) {
                let mut task = SelectAllAddress::new(textfield.clone());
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
                    let url = omnibox::selected_url()
                        .unwrap_or_else(|| resolve_input(&text, &home_url()));
                    omnibox::hide();
                    let Some(view) = active() else { return 0 };
                    navigate(&view, &url);
                    // Fokus zurueck in die Seite: beim naechsten Klick in die
                    // Adressleiste greift on_focus wieder und markiert alles.
                    view.request_focus();
                    return 1;
                }
                _ => {}
            }
            let mut task = UpdateSuggestions::new(textfield.clone());
            post_task(ThreadId::UI, Some(&mut task));
            0
        }

        fn on_after_user_action(&self, textfield: Option<&mut Textfield>) {
            if let Some(textfield) = textfield {
                let mut task = UpdateSuggestions::new(textfield.clone());
                post_task(ThreadId::UI, Some(&mut task));
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Back,
    Forward,
    Reload,
    Home,
    Bookmark,
    New,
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
                Action::Home => navigate(&view, &home_url()),
                Action::Bookmark => command(BOOKMARK),
                Action::New => command(NEW),
                Action::Tabs | Action::Menu => {
                    if let Some(button) = button { menu(button, matches!(self.action, Action::Tabs)); }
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
    button.set_horizontal_alignment(HorizontalAlignment::CENTER);
    button.set_minimum_size(Some(&theme::TOOLBAR_BUTTON));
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

// ---------------------------------------------------------------------------
// Tab-Leiste
// ---------------------------------------------------------------------------

wrap_button_delegate! {
    struct TabButton { id: i32, }
    impl ViewDelegate {}
    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {
            if let Some((index, _, _)) = tab_position(self.id) {
                switch(index);
            }
        }
    }
}

wrap_button_delegate! {
    struct TabClose { id: i32, }
    impl ViewDelegate {}
    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {
            handle_close(self.id);
        }
    }
}

wrap_button_delegate! {
    struct NewTabButton { _unused: u8, }
    impl ViewDelegate {}
    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {
            command(NEW);
        }
    }
}

// Rein anzeigende Buttons (Schloss, Werbeblocker-Zaehler) ohne Aktion.
wrap_button_delegate! {
    struct StatusButton { _unused: u8, }
    impl ViewDelegate {}
    impl ButtonDelegate {}
}

const SPINNER: [char; 4] = ['◐', '◓', '◑', '◒'];

wrap_task! {
    struct SpinTab { button: LabelButton, label: String, phase: usize, }
    impl Task {
        fn execute(&self) {
            // A state change rebuilds the strip, detaching the old button.
            if self.button.window().is_none() { return; }
            let text = format!("{}  {}", SPINNER[self.phase], self.label);
            self.button.set_text(Some(&CefString::from(text.as_str())));
            let next = (self.phase + 1) % SPINNER.len();
            let mut task = SpinTab::new(self.button.clone(), self.label.clone(), next);
            post_delayed_task(ThreadId::UI, Some(&mut task), 150);
        }
    }
}

fn tab_label(title: &str, sleeping: bool) -> String {
    // Das Branding (" — Oxyd") steht nur im Fenstertitel, nicht in der Leiste.
    let title = title.strip_suffix(" — Oxyd").unwrap_or(title);
    let base = if title.is_empty() { "Oxyd" } else { title };
    let mut label = base.chars().take(28).collect::<String>();
    if label.len() < base.len() {
        label.push('…');
    }
    if sleeping {
        format!("❄  {label}")
    } else {
        label
    }
}

/// Baut die Tab-Leiste aus den Tab-Daten neu auf.
///
/// Die Leiste wird bei jeder Aenderung (Tabwechsel, Titel, Ladezustand, Neues
/// oder Schliessen) neu gebaut. Das ist mit wenigen Dutzend Tabs guenstig
/// genug und vermeidet Darstellungsfehler durch veraltete Referenzen.
fn refresh_tabs() {
    let entries = UI.with_borrow(|state| {
        let ui = state?;
        Some(
            ui.tabs
                .iter()
                .map(|tab| {
                    (
                        tab.view.browser().map(|b| b.identifier()).unwrap_or(-1),
                        tab.title.clone(),
                        tab.loading,
                        tab.sleeping,
                    )
                })
                .collect::<Vec<_>>(),
        )
    });
    let Some(entries) = entries else {
        return;
    };
    let Some((strip, current)) =
        UI.with_borrow(|state| state.as_ref().map(|ui| (ui.tabstrip.clone(), ui.current)))
    else {
        return;
    };
    strip.remove_all_child_views();
    let palette = theme::palette();
    for (index, (id, title, loading, sleeping)) in entries.iter().enumerate() {
        let active = index == current;
        let Some(panel) = panel_create(None) else {
            return;
        };
        panel.set_background_color(if active {
            palette.surface
        } else {
            palette.inactive_tab
        });
        if panel
            .set_to_box_layout(Some(&BoxLayoutSettings {
                horizontal: 1,
                between_child_spacing: theme::SPACE_XS,
                inside_border_insets: Insets {
                    top: 2,
                    left: if theme::mode() == Mode::Light {
                        theme::SPACE_MD
                    } else {
                        theme::SPACE_SM
                    },
                    bottom: 2,
                    right: theme::SPACE_XS,
                },
                cross_axis_alignment: AxisAlignment::CENTER,
                ..Default::default()
            }))
            .is_none()
        {
            return;
        }

        let label = tab_label(title, *sleeping);
        let mut delegate = TabButton::new(*id);
        let Some(button) =
            label_button_create(Some(&mut delegate), Some(&CefString::from(label.as_str())))
        else {
            return;
        };
        button.set_enabled_text_colors(if active {
            palette.text
        } else {
            palette.text_muted
        });
        button.set_minimum_size(Some(&Size {
            width: 0,
            height: theme::TAB_HEIGHT - 6,
        }));
        button.set_maximum_size(Some(&Size {
            width: theme::TAB_MAX_WIDTH,
            height: theme::TAB_HEIGHT,
        }));
        button.set_tooltip_text(Some(&CefString::from(label.as_str())));
        if *loading && !sleeping {
            let mut task = SpinTab::new(button.clone(), label, 0);
            post_task(ThreadId::UI, Some(&mut task));
        }
        button.set_ink_drop_enabled(1);
        let mut child = View::from(&button);
        panel.add_child_view(Some(&mut child));

        let mut close = TabClose::new(*id);
        let Some(x) =
            label_button_create(Some(&mut close), Some(&CefString::from("×")))
        else {
            return;
        };
        x.set_enabled_text_colors(palette.text_muted);
        if theme::mode() == Mode::Light {
            button.set_text_color(ButtonState::HOVERED, palette.text);
            x.set_text_color(ButtonState::HOVERED, palette.danger);
            x.set_ink_drop_enabled(1);
        }
        x.set_minimum_size(Some(&Size {
            width: theme::TAB_CLOSE,
            height: theme::TAB_HEIGHT - 6,
        }));
        x.set_tooltip_text(Some(&CefString::from("Tab schliessen (Strg+W)")));
        let mut xview = View::from(&x);
        panel.add_child_view(Some(&mut xview));

        let mut pview = View::from(&panel);
        strip.add_child_view(Some(&mut pview));
    }

    // „+“ am rechten Rand der Leiste.
    let mut plus = NewTabButton::new(0);
    let Some(add) = label_button_create(Some(&mut plus), Some(&CefString::from("+"))) else {
        return;
    };
    add.set_enabled_text_colors(palette.text_muted);
    add.set_minimum_size(Some(&Size {
        width: theme::TAB_CLOSE,
        height: theme::TAB_HEIGHT - 4,
    }));
    add.set_tooltip_text(Some(&CefString::from("Neuer Tab (Strg+T)")));
    let mut aview = View::from(&add);
    strip.add_child_view(Some(&mut aview));

    strip.set_visible((entries.len() > 1) as i32);
    strip.invalidate_layout();
    if let Some(window) = strip.window() {
        window.layout();
    }
}

struct Toolbar {
    panel: Panel,
    address: Textfield,
    home: LabelButton,
    bookmark: LabelButton,
    reload: LabelButton,
    security: LabelButton,
}

fn toolbar() -> Option<Toolbar> {
    let panel = panel_create(None)?;
    panel.set_background_color(theme::palette().toolbar);
    let layout = panel.set_to_box_layout(Some(&BoxLayoutSettings {
        horizontal: 1,
        between_child_spacing: theme::SPACE_SM,
        inside_border_insets: if theme::mode() == Mode::Light {
            Insets {
                top: theme::SPACE_MD,
                left: theme::SPACE_LG,
                right: theme::SPACE_LG,
                ..theme::TOOLBAR_INSETS
            }
        } else {
            theme::TOOLBAR_INSETS
        },
        cross_axis_alignment: AxisAlignment::CENTER,
        ..Default::default()
    }))?;
    macro_rules! icon {
        ($action:ident,$label:literal,$func:ident) => {
            add_button(&panel, Action::$action, $label, super::icons::$func())?
        };
    }
    icon!(Back, "Zurück", back);
    icon!(Forward, "Vorwärts", forward);
    let reload = icon!(Reload, "Neu laden", reload);
    let home = icon!(Home, "Startseite", home);
    home.set_visible(PREFS.with_borrow(|p| (!p.hide_home) as i32));

    // Omnibox-Container: Sicherheitsicon und Adressfeld teilen sich eine
    // ruhige Flaeche. Der Text bleibt natives CEF-Text, weil cef-rs 158 die
    // Textfarbe auf Linux nicht verlaessig setzt.
    let omnibox_panel = panel_create(None)?;
    omnibox_panel.set_background_color(theme::palette().surface);
    let omnibox_layout = omnibox_panel.set_to_box_layout(Some(&BoxLayoutSettings {
        horizontal: 1,
        between_child_spacing: theme::SPACE_XS,
        inside_border_insets: Insets {
            top: 2,
            left: theme::SPACE_SM,
            bottom: 2,
            right: theme::SPACE_MD,
        },
        cross_axis_alignment: AxisAlignment::CENTER,
        ..Default::default()
    }))?;
    let security = label_button_create(
        Some(&mut StatusButton::new(0)),
        Some(&CefString::from("")),
    )?;
    security.set_minimum_size(Some(&Size {
        width: 28,
        height: 30,
    }));
    security.set_focusable(0);
    set_security_image(&security, "");
    omnibox_panel.add_child_view(Some(&mut View::from(&security)));

    let address = textfield_create(Some(&mut AddressBarDelegate::new()))?;
    address.set_background_color(theme::palette().surface);
    address.set_placeholder_text(Some(&CefString::from("Suche oder Adresse")));
    address.set_accessible_name(Some(&CefString::from("Adresse oder Suche")));
    let mut field = View::from(&address);
    omnibox_panel.add_child_view(Some(&mut field));
    omnibox_layout.set_flex_for_view(Some(&mut field), 1);
    let mut omnibox_view = View::from(&omnibox_panel);
    panel.add_child_view(Some(&mut omnibox_view));
    layout.set_flex_for_view(Some(&mut omnibox_view), 1);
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
    let bookmark = icon!(Bookmark, "Lesezeichen (Strg+D)", bookmark_outline);
    icon!(New, "Neuer Tab (Strg+T)", new_tab);
    icon!(Tabs, "Tabs (Strg+Tab)", tabs);
    icon!(Menu, "Anpassen und Erweiterungen", menu);

    // Dauerhaft sichtbarer Werbeblocker-Zaehler im Normalmodus. Der Button
    // gehoert ab hier dem Panel; der Timer haelt seine eigene Referenz.
    if !super::session::private() && super::adblock::enabled() {
        let badge = label_button_create(
            Some(&mut StatusButton::new(0)),
            Some(&CefString::from("Werbung: 0")),
        )?;
        badge.set_enabled_text_colors(theme::palette().text_muted);
        badge.set_focusable(0);
        badge.set_tooltip_text(Some(&CefString::from(
            "Blockierte Werbeanfragen. Details im Menü.",
        )));
        post_delayed_task(
            ThreadId::UI,
            Some(&mut UpdateBlockerBadge::new(badge.clone())),
            500,
        );
        panel.add_child_view(Some(&mut View::from(&badge)));
    }

    Some(Toolbar {
        panel,
        address,
        home,
        bookmark,
        reload,
        security,
    })
}

wrap_task! {
    struct UpdateBlockerBadge { button: LabelButton, }
    impl Task {
        fn execute(&self) {
            if self.button.is_valid() == 0 || self.button.is_attached() == 0 {
                return;
            }
            let text = if super::adblock::ready() {
                format!("Werbung: {}", super::adblock::blocked_count())
            } else {
                "Werbung: …".to_string()
            };
            if CefString::from(&self.button.text()).to_string() != text {
                self.button.set_text(Some(&CefString::from(text.as_str())));
                if let Some(window) = self.button.window() {
                    window.layout();
                }
            }
            post_delayed_task(
                ThreadId::UI,
                Some(&mut UpdateBlockerBadge::new(self.button.clone())),
                1000,
            );
        }
    }
}

/// Schloss-Symbol je nach Schema; andere Schemas bleiben unsichtbar.
fn set_security_image(button: &LabelButton, url: &str) {
    let secure = url.starts_with("https://");
    let insecure = url.starts_with("http://");
    let (bytes, tooltip) = if secure {
        (
            super::icons::security_secure(),
            "Verbindung verschlüsselt (HTTPS)",
        )
    } else {
        (
            super::icons::security_insecure(),
            "Unverschlüsselte Verbindung (HTTP)",
        )
    };
    button.set_visible((secure || insecure) as i32);
    button.set_tooltip_text(Some(&CefString::from(tooltip)));
    if let Some(mut image) = image_create() {
        image.add_png(2.0, Some(bytes));
        button.set_image(ButtonState::NORMAL, Some(&mut image));
    }
}

fn update_security(url: &str) {
    let button = UI.with_borrow(|state| state.as_ref().map(|ui| ui.security.clone()));
    if let Some(button) = button {
        set_security_image(&button, url);
    }
}

/// Zwischen Neu laden und Stopp wechseln, solange der aktive Tab laeuft.
fn set_reload_loading(loading: bool) {
    let button = UI.with_borrow(|state| state.as_ref().map(|ui| ui.reload.clone()));
    let Some(button) = button else {
        return;
    };
    let bytes = if loading {
        super::icons::stop()
    } else {
        super::icons::reload()
    };
    let tooltip = if loading { "Laden abbrechen" } else { "Neu laden" };
    button.set_tooltip_text(Some(&CefString::from(tooltip)));
    button.set_accessible_name(Some(&CefString::from(tooltip)));
    if let Some(mut image) = image_create() {
        image.add_png(2.0, Some(bytes));
        button.set_image(ButtonState::NORMAL, Some(&mut image));
    }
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
    let Some(omnibox) = omnibox::Omnibox::new(window, &toolbar.address) else {
        return;
    };

    // Tab-Leiste ueber der Adresszeile. Ausgeblendet, solange nur ein Tab
    // offen ist.
    let Some(tabstrip) = panel_create(None) else {
        return;
    };
    tabstrip.set_background_color(theme::palette().tab_strip);
    if tabstrip
        .set_to_box_layout(Some(&BoxLayoutSettings {
            horizontal: 1,
            between_child_spacing: theme::SPACE_XS,
            inside_border_insets: Insets {
                top: if theme::mode() == Mode::Light {
                    theme::SPACE_SM
                } else {
                    theme::SPACE_XS
                },
                left: theme::SPACE_MD,
                bottom: 0,
                right: theme::SPACE_MD,
            },
            cross_axis_alignment: AxisAlignment::STRETCH,
            ..Default::default()
        }))
        .is_none()
    {
        return;
    }

    let Some(bookmarks) = bookmarks::Bar::new(toolbar.bookmark.clone()) else {
        return;
    };
    let mut row = View::from(&bookmarks.panel);
    view.set_prefer_accelerators(1);
    let id = NEXT_ID.get();
    if id == 1 {
        recovery::load();
    }
    NEXT_ID.set(id + 1);
    window.set_id(id);
    window.set_background_color(theme::palette().window);
    activate(window);
    WINDOWS.with_borrow_mut(|all| {
        all.insert(
            id,
            Ui {
                bookmarks,
                omnibox,
                address: toolbar.address.clone(),
                home: toolbar.home.clone(),
                reload: toolbar.reload.clone(),
                security: toolbar.security.clone(),
                layout: layout.clone(),
                tabstrip: tabstrip.clone(),
                tabs: vec![Tab {
                    view: view.clone(),
                    title: "Oxyd".into(),
                    url: String::new(),
                    sleeping: false,
                    loading: false,
                }],
                current: 0,
                closed: Vec::new(),
            },
        )
    });
    display_url(start);
    let mut tabs = View::from(&tabstrip);
    window.add_child_view(Some(&mut tabs));
    window.add_child_view(Some(&mut View::from(&toolbar.panel)));
    window.add_child_view(Some(&mut row));
    if theme::mode() == Mode::Light {
        if let Some(line) = panel_create(None) {
            line.set_background_color(theme::palette().border);
            line.set_to_box_layout(Some(&BoxLayoutSettings {
                inside_border_insets: Insets {
                    top: 1,
                    ..Default::default()
                },
                ..Default::default()
            }));
            window.add_child_view(Some(&mut View::from(&line)));
        }
    }
    let mut content = View::from(view);
    window.add_child_view(Some(&mut content));
    layout.set_flex_for_view(Some(&mut content), 1);
    window.layout();
    refresh_tabs();
    if !super::session::private() {
        window.set_accelerator(WINDOW, b'N'.into(), 0, 1, 0, 1);
    }
    window.set_accelerator(REOPEN, b'T'.into(), 1, 1, 0, 1);
    window.set_accelerator(SLEEP, b'Y'.into(), 1, 1, 0, 1);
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
