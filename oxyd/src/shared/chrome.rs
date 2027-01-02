//! One compact toolbar shared by all desktop tabs. CEF Views run on the UI thread.
mod bookmarks;
pub(crate) mod dialogs;
pub(crate) mod editor;
mod import_dialog;
mod omnibox;
pub(crate) mod pages;
mod recovery;
pub(crate) mod research;
pub(crate) mod tabs;
mod tabs_menu;
mod update_dialog;
use super::theme::{self, Mode};
use cef::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use tabs::refresh_tabs;

const NEW: i32 = 1;
const CLOSE: i32 = 2;
const NEXT: i32 = 3;
const ADDRESS: i32 = 4;
const EXTENSIONS: i32 = 5;
const GO_HOME: i32 = 6;
const BLANK_HOME: i32 = 7;
const COOL: i32 = 8;
const SEARCH_ENGINE_MENU: i32 = 9;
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
const FIND: i32 = 35;
const FIND_NEXT: i32 = 36;
const FIND_PREV: i32 = 37;
const ZOOM_IN: i32 = 38;
const ZOOM_OUT: i32 = 39;
const ZOOM_RESET: i32 = 40;
const MUTE_TAB: i32 = 41;
const DUPLICATE_TAB: i32 = 42;
const TAB_SEARCH: i32 = 43;
const CLEAR_DOWNLOADS: i32 = 44;
const IMPORT_BOOKMARKS: i32 = 45;
const EXPORT_BOOKMARKS: i32 = 46;
// 47..=53 belegt (OPEN_EXTERNAL sowie bis zu vier dynamische Download-
// Anzeigeeinträge ab 50); 54..=79 frei, ab 80 Tab-/Download-Bereiche.
const IMPORT_BROWSER: i32 = 54;
const OPEN_EXTERNAL: i32 = 47;
const PREV: i32 = 48;
const SHORTCUTS: i32 = 49;
const FIRST_DOWNLOAD: i32 = 80;
const FIRST_TAB: i32 = 100;
// Freie Menü-IDs zwischen Download-Fortschritt (50–53), Shield (60–72) und Downloads (80+).
const SEARCH_ENGINE_COMMANDS: [i32; 9] = [54, 55, 56, 57, 58, 59, 73, 74, 75];
const EVENTFLAG_CONTROL_DOWN: u32 = 1 << 2;

/// Tageszeit fuer das Panorama der Startseite. `Auto` folgt der lokalen Uhrzeit.
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum TimeOfDay {
    #[default]
    Auto,
    Dawn,
    Day,
    Dusk,
    Night,
}

impl TimeOfDay {
    pub(super) fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "dawn" | "morgengrauen" => Some(Self::Dawn),
            "day" | "tag" => Some(Self::Day),
            "dusk" | "abendrot" => Some(Self::Dusk),
            "night" | "nacht" => Some(Self::Night),
            _ => None,
        }
    }

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Dawn => "dawn",
            Self::Day => "day",
            Self::Dusk => "dusk",
            Self::Night => "night",
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SearchEngine {
    #[default]
    DuckDuckGo,
    Google,
    Brave,
    Startpage,
    Bing,
    Ecosia,
    Qwant,
    Yandex,
    Mojeek,
}

impl SearchEngine {
    pub(super) const ALL: [Self; 9] = [
        Self::DuckDuckGo,
        Self::Google,
        Self::Brave,
        Self::Startpage,
        Self::Bing,
        Self::Ecosia,
        Self::Qwant,
        Self::Yandex,
        Self::Mojeek,
    ];

    pub(super) fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "duckduckgo" | "ddg" => Some(Self::DuckDuckGo),
            "google" => Some(Self::Google),
            "brave" => Some(Self::Brave),
            "startpage" => Some(Self::Startpage),
            "bing" => Some(Self::Bing),
            "ecosia" => Some(Self::Ecosia),
            "qwant" => Some(Self::Qwant),
            "yandex" => Some(Self::Yandex),
            "mojeek" => Some(Self::Mojeek),
            _ => None,
        }
    }

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::DuckDuckGo => "duckduckgo",
            Self::Google => "google",
            Self::Brave => "brave",
            Self::Startpage => "startpage",
            Self::Bing => "bing",
            Self::Ecosia => "ecosia",
            Self::Qwant => "qwant",
            Self::Yandex => "yandex",
            Self::Mojeek => "mojeek",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Google => "Google",
            Self::Brave => "Brave Search",
            Self::Startpage => "Startpage",
            Self::Bing => "Bing",
            Self::Ecosia => "Ecosia",
            Self::Qwant => "Qwant",
            Self::Yandex => "Yandex",
            Self::Mojeek => "Mojeek",
        }
    }

    pub(super) fn base(self) -> &'static str {
        match self {
            Self::DuckDuckGo => "https://duckduckgo.com/?q=",
            Self::Google => "https://www.google.com/search?q=",
            Self::Brave => "https://search.brave.com/search?q=",
            Self::Startpage => "https://www.startpage.com/sp/search?query=",
            Self::Bing => "https://www.bing.com/search?q=",
            Self::Ecosia => "https://www.ecosia.org/search?q=",
            Self::Qwant => "https://www.qwant.com/?q=",
            Self::Yandex => "https://yandex.com/search/?text=",
            Self::Mojeek => "https://www.mojeek.com/search?q=",
        }
    }

    pub(super) fn search_url(self, query: &str) -> String {
        format!("{}{}", self.base(), percent_encode(query))
    }
}

fn search_engine_command(id: i32) -> Option<SearchEngine> {
    SearchEngine::ALL
        .into_iter()
        .zip(SEARCH_ENGINE_COMMANDS)
        .find_map(|(engine, command)| (command == id).then_some(engine))
}

#[derive(Default, Clone, Copy)]
struct Preferences {
    blank: bool,
    hide_links: bool,
    cool: bool,
    search: SearchEngine,
    keep_session_cookies: bool,
    tod: TimeOfDay,
}

impl Preferences {
    fn path() -> Option<PathBuf> {
        if let Some(dir) = super::session::root() {
            return Some(dir.join("private.conf"));
        }
        let dir = super::config_dir()?;
        let profile = super::session::profile()?;
        Some(dir.join(format!("{profile}.conf")))
    }

    fn from_conf(data: &str) -> Self {
        let has = |key| data.lines().any(|line| line == key);
        let tod = data
            .lines()
            .find_map(|line| line.strip_prefix("tod="))
            .and_then(TimeOfDay::parse)
            .unwrap_or_default();
        let search = data
            .lines()
            .find_map(|line| line.strip_prefix("search="))
            .and_then(SearchEngine::parse)
            .unwrap_or_else(|| {
                if has("google") {
                    SearchEngine::Google
                } else {
                    SearchEngine::DuckDuckGo
                }
            });
        Self {
            blank: has("blank"),
            hide_links: has("hide_links"),
            cool: has("cool"),
            search,
            keep_session_cookies: has("keep_session_cookies"),
            tod,
        }
    }

    fn load() -> Self {
        let data = Self::path()
            .and_then(|path| crate::shared::read_bounded(&path, 64 * 1024))
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .unwrap_or_default();
        Self::from_conf(&data)
    }

    fn to_conf(self) -> String {
        let mut lines: Vec<String> = [
            (self.blank, "blank"),
            (self.hide_links, "hide_links"),
            (self.cool, "cool"),
            (self.keep_session_cookies, "keep_session_cookies"),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, key)| key.to_owned())
        .collect();
        lines.push(format!("search={}", self.search.as_str()));
        if self.tod != TimeOfDay::Auto {
            lines.push(format!("tod={}", self.tod.as_str()));
        }
        lines.join("\n")
    }

    fn save(self) -> std::io::Result<()> {
        let Some(path) = Self::path() else {
            return Ok(());
        };
        super::atomic_write(&path, self.to_conf().as_bytes())
    }
}

thread_local! {
    static PREFS: RefCell<Preferences> = RefCell::new(Preferences::load());
    static HOME: String = super::html_data_url(include_str!("../../resources/home.html"));
    static WINDOW_CLOSE: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
    static CAN_CLOSE_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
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

pub fn handle_relaunch(urls: Vec<String>) {
    let Some(window) = WINDOWS.with_borrow(|all| {
        let ui = all.get(&CURRENT.get()).or_else(|| all.values().next())?;
        ui.tabs
            .get(ui.current)
            .or_else(|| ui.tabs.first())?
            .view
            .window()
    }) else {
        return;
    };
    if window.is_minimized() != 0 {
        window.restore();
    }
    window.show();
    activate(&window);
    window.activate();
    for url in urls {
        new_tab(&url);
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

pub(super) fn for_browser_view(id: i32) -> Option<BrowserView> {
    WINDOWS.with_borrow(|all| {
        all.values().find_map(|ui| {
            ui.tabs
                .iter()
                .find(|tab| {
                    tab.view
                        .browser()
                        .is_some_and(|browser| browser.identifier() == id)
                })
                .map(|tab| tab.view.clone())
        })
    })
}

pub(super) fn active_window() -> Option<Window> {
    UI.with_borrow(|ui| {
        let ui = ui?;
        ui.tabs
            .get(ui.current)
            .or_else(|| ui.tabs.first())
            .and_then(|tab| tab.view.window())
            .or_else(|| ui.toolbar.panel.window())
    })
    .or_else(|| {
        WINDOWS.with_borrow(|all| {
            all.values().find_map(|ui| {
                ui.tabs
                    .get(ui.current)
                    .or_else(|| ui.tabs.first())
                    .and_then(|tab| tab.view.window())
                    .or_else(|| ui.toolbar.panel.window())
            })
        })
    })
}

pub(super) fn window_by_id(window_id: i32) -> Option<Window> {
    WINDOWS.with_borrow(|all| {
        let ui = all.get(&window_id)?;
        ui.tabs
            .get(ui.current)
            .or_else(|| ui.tabs.first())
            .and_then(|tab| tab.view.window())
            .or_else(|| ui.toolbar.panel.window())
    })
}

pub(super) fn active_browser_id(window_id: i32) -> Option<i32> {
    WINDOWS.with_borrow(|all| {
        let ui = all.get(&window_id)?;
        ui.tabs
            .get(ui.current)?
            .view
            .browser()
            .map(|browser| browser.identifier())
    })
}

pub(super) fn active_browser_host() -> Option<BrowserHost> {
    active()
        .and_then(|view| view.browser())
        .and_then(|browser| browser.host())
        .or_else(|| {
            WINDOWS.with_borrow(|all| {
                all.values().find_map(|ui| {
                    ui.tabs
                        .get(ui.current)
                        .or_else(|| ui.tabs.first())
                        .and_then(|tab| tab.view.browser())
                        .and_then(|browser| browser.host())
                })
            })
        })
}

pub(super) fn permission_anchor(window_id: i32) -> Option<Rect> {
    WINDOWS.with_borrow(|all| {
        let ui = all.get(&window_id)?;
        let sec = ui.toolbar.security.bounds_in_screen();
        if sec.width > 0 && sec.height > 0 {
            Some(sec)
        } else {
            Some(ui.toolbar.address.bounds_in_screen())
        }
    })
}

pub(super) fn bookmark_anchor(window_id: i32) -> Option<Rect> {
    WINDOWS.with_borrow(|all| {
        let ui = all.get(&window_id)?;
        Some(ui.toolbar.bookmark.bounds_in_screen())
    })
}

pub(super) fn tabstrip_anchor(window_id: i32) -> Option<Rect> {
    WINDOWS.with_borrow(|all| {
        let ui = all.get(&window_id)?;
        let tabs = ui.toolbar.tabs.bounds_in_screen();
        if tabs.width > 0 && tabs.height > 0 {
            Some(tabs)
        } else {
            Some(ui.tabstrip.bounds_in_screen())
        }
    })
}

pub(super) fn toast_anchor(window_id: i32) -> Option<Rect> {
    WINDOWS.with_borrow(|all| {
        let ui = all.get(&window_id)?;
        if ui.toolbar.downloads.is_visible() != 0 {
            let dl = ui.toolbar.downloads.bounds_in_screen();
            if dl.width > 0 && dl.height > 0 {
                return Some(dl);
            }
        }
        Some(ui.toolbar.menu.bounds_in_screen())
    })
}

pub fn persist_session_cookies() -> bool {
    PREFS.with_borrow(|p| p.keep_session_cookies)
}

pub fn apply_theme(window: &Window) {
    theme::apply_field_colors(window, PREFS.with_borrow(|p| p.cool));
    dialogs::refresh_theme();
    omnibox::schedule_refresh_selection_colors(window.id());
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
            // Hell nur markieren; Dunkel ist der Default ohne Flag.
            (theme::mode() == Mode::Light, "light"),
        ];
        for (on, key) in flags {
            if on {
                url.push(if url.len() == base.len() { '#' } else { '&' });
                url.push_str(key);
            }
        }
        if prefs.tod != TimeOfDay::Auto {
            url.push(if url.len() == base.len() { '#' } else { '&' });
            url.push_str("tod=");
            url.push_str(prefs.tod.as_str());
        }
        for (key, value) in [
            ("search", prefs.search.as_str()),
            ("search_base", prefs.search.base()),
        ] {
            url.push(if url.len() == base.len() { '#' } else { '&' });
            url.push_str(key);
            url.push('=');
            url.push_str(&percent_encode(value));
        }
        url
    })
}

pub(super) fn is_home(url: &str) -> bool {
    HOME.with(|base| url.split('#').next() == Some(base.as_str()))
}

struct Tab {
    view: BrowserView,
    title: String,
    url: String,
    sleeping: bool,
    loading: bool,
    progress: u8,
    pinned: bool,
    favicon: Option<String>,
    favicon_png: Option<Vec<u8>>,
    icon_request: u64,
    last_active: std::time::Instant,
    media_active: bool,
}

struct FindBar {
    panel: Panel,
    input: Textfield,
    count: LabelButton,
    query: String,
}

struct TabSearchBar {
    panel: Panel,
    input: Textfield,
    rows: Vec<(LabelButton, i32)>,
    active: bool,
}

/// Chrome-artige Statusblase unten links: zeigt das Ziel eines Links an,
/// waehrend der Zeiger darueber schwebt. Panel und Label sind deaktiviert,
/// damit Mausereignisse an die Seite darunter durchgereicht werden und kein
/// Flackern entsteht, wenn die Blase den Link selbst verdeckt.
struct StatusBubble {
    controller: OverlayController,
    panel: Panel,
    label: LabelButton,
}

impl StatusBubble {
    fn show(&mut self, window: &Window, text: &str) {
        let palette = theme::palette();
        self.label.set_text(Some(&CefString::from(text)));
        self.label
            .set_enabled_text_colors(palette.text_muted);
        self.label
            .set_text_color(ButtonState::DISABLED, palette.text_muted);
        // Ueberbreite Ziele abschneiden: erst grob nach Breite kuerzen, dann
        // erneut messen, damit die Ellipse sicher in die Blase passt.
        let client = window.client_area_bounds_in_screen();
        let max_width = (client.width / 2).clamp(120, 700) - theme::SPACE_LG;
        let mut shown = text.to_owned();
        let mut preferred = View::from(&self.panel).preferred_size();
        if preferred.width > max_width {
            let ratio = max_width as f64 / preferred.width.max(1) as f64;
            let keep = ((shown.chars().count() as f64) * ratio * 0.92) as usize;
            shown = shown.chars().take(keep.saturating_sub(1)).collect::<String>();
            shown.push('…');
            self.label.set_text(Some(&CefString::from(shown.as_str())));
            preferred = View::from(&self.panel).preferred_size();
        }
        let height = preferred.height.clamp(18, 34);
        self.controller.set_bounds(Some(&Rect {
            x: theme::SPACE_MD,
            y: client.height - height - theme::SPACE_SM,
            width: preferred.width.clamp(24, max_width),
            height,
        }));
        self.panel.layout();
        self.controller.set_visible(1);
    }

    fn hide(&mut self) {
        self.controller.set_visible(0);
    }
}

fn status_bubble(window: &Window) -> Option<StatusBubble> {
    let panel = themed_panel(PanelKind::Surface)?;
    panel.set_to_box_layout(Some(&BoxLayoutSettings {
        horizontal: 1,
        between_child_spacing: 0,
        inside_border_insets: Insets {
            top: 4,
            left: theme::SPACE_LG,
            bottom: 4,
            right: theme::SPACE_LG,
        },
        cross_axis_alignment: AxisAlignment::CENTER,
        ..Default::default()
    }))?;
    let label = label_button_create(Some(&mut StatusLabel::new()), Some(&CefString::from("")))?;
    label.set_horizontal_alignment(HorizontalAlignment::LEFT);
    label.set_minimum_size(Some(&Size {
        width: 0,
        height: 18,
    }));
    label.set_maximum_size(Some(&Size {
        width: i32::MAX,
        height: 24,
    }));
    label.set_focusable(0);
    label.set_ink_drop_enabled(0);
    // Deaktiviert: kein eigener Maus-Fokus, Textfarbe explizit gesetzt.
    label.set_enabled(0);
    label.set_accessible_name(Some(&CefString::from("Link-Ziel")));
    let mut label_view = View::from(&label);
    label_view.set_background_color(theme::palette().surface);
    label_view.set_enabled(0);
    panel.add_child_view(Some(&mut label_view));
    let mut view = View::from(&panel);
    view.set_enabled(0);
    let controller = window.add_overlay_view(Some(&mut view), DockingMode::CUSTOM, 0)?;
    controller.set_visible(0);
    Some(StatusBubble {
        controller,
        panel,
        label,
    })
}

wrap_button_delegate! {
    struct StatusLabel {}
    impl ViewDelegate {
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(theme::palette().surface);
            }
        }
    }
    impl ButtonDelegate {}
}

/// Kuerzt ueberlange Statusmeldungen fuer die Blase (Zeichen-Ebene).
fn status_text(raw: &str) -> String {
    let raw = raw.trim();
    if raw.chars().count() > 400 {
        let cut: String = raw.chars().take(397).collect();
        format!("{cut}…")
    } else {
        raw.to_owned()
    }
}

/// Zeigt das Link-Ziel des schwebenden Zeigers in der Statusblase des
/// Fensters. CEF meldet den Status je Browser; sichtbar ist er nur fuer den
/// aktiven Tab dieses Fensters. Leerertext versteckt die Blase.
pub fn update_status(browser_id: i32, raw: &str) {
    UI.with_borrow_mut(|ui| {
        let Some(ui) = ui else {
            return;
        };
        let is_active = ui
            .tabs
            .get(ui.current)
            .and_then(|tab| tab.view.browser())
            .is_some_and(|b| b.identifier() == browser_id);
        if !is_active {
            return;
        }
        let text = status_text(raw);
        if text.is_empty() {
            ui.status.hide();
        } else if let Some(window) = ui.tabs.first().and_then(|tab| tab.view.window()) {
            ui.status.show(&window, &text);
        }
    });
}

fn hide_status() {
    UI.with_borrow_mut(|ui| {
        if let Some(ui) = ui {
            ui.status.hide();
        }
    });
}

fn tab_search_bar() -> Option<TabSearchBar> {
    let panel = themed_panel(PanelKind::Surface)?;
    let _layout = panel.set_to_box_layout(Some(&BoxLayoutSettings {
        horizontal: 0,
        between_child_spacing: 2,
        inside_border_insets: Insets {
            top: 4,
            left: 10,
            bottom: 6,
            right: 10,
        },
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    }))?;
    let input = textfield_create(Some(&mut TabSearchInputDelegate::new()))?;
    input.set_placeholder_text(Some(&CefString::from(
        "Offene Tabs filtern… (Enter zum Wechseln, Esc zum Schließen)",
    )));
    input.set_accessible_name(Some(&CefString::from("Tabs durchsuchen")));
    panel.add_child_view(Some(&mut View::from(&input)));
    panel.set_visible(0);
    Some(TabSearchBar {
        panel,
        input,
        rows: Vec::new(),
        active: false,
    })
}

fn open_tab_search() {
    let Some((panel, input)) = UI.with_borrow_mut(|state| {
        let ui = state?;
        ui.tab_search.active = true;
        Some((ui.tab_search.panel.clone(), ui.tab_search.input.clone()))
    }) else {
        return;
    };
    input.set_text(Some(&CefString::from("")));
    panel.set_visible(1);
    update_tab_search("");
    if let Some(window) = panel.window() {
        window.layout();
        sync_overlays();
    }
    input.request_focus();
}

fn close_tab_search() {
    let Some(panel) = UI.with_borrow_mut(|state| {
        let ui = state?;
        if !ui.tab_search.active {
            return None;
        }
        ui.tab_search.active = false;
        Some(ui.tab_search.panel.clone())
    }) else {
        return;
    };
    panel.set_visible(0);
    if let Some(window) = panel.window() {
        window.layout();
        sync_overlays();
    }
    if let Some(view) = active() {
        view.request_focus();
    }
}

fn update_tab_search(query: &str) {
    let needle = query.trim().to_lowercase();
    let palette = theme::palette();
    let matches: Vec<(i32, String, bool)> = UI.with_borrow(|state| {
        let Some(ui) = state else { return Vec::new() };
        ui.tabs
            .iter()
            .enumerate()
            .filter_map(|(i, tab)| {
                let id = tab.view.browser()?.identifier();
                let title = if is_home(&tab.url) {
                    "Neuer Tab"
                } else {
                    tab.title.strip_suffix(" — Oxyd").unwrap_or(&tab.title)
                };
                let host = super::adblock::host_of(&tab.url).unwrap_or_default();
                if !needle.is_empty()
                    && !title.to_lowercase().contains(&needle)
                    && !host.to_lowercase().contains(&needle)
                    && !tab.url.to_lowercase().contains(&needle)
                {
                    return None;
                }
                let mut prefix = String::new();
                if tab.pinned {
                    prefix.push_str("📌 ");
                }
                if tab.sleeping {
                    prefix.push_str("❄ ");
                }
                if tab
                    .view
                    .browser()
                    .and_then(|b| b.host())
                    .is_some_and(|h| h.is_audio_muted() != 0)
                {
                    prefix.push_str("🔇 ");
                }
                let short: String = title.chars().take(60).collect();
                let label = if host.is_empty() {
                    format!("{prefix}{short}")
                } else {
                    format!("{prefix}{short}  ·  {host}")
                };
                Some((id, label, i == ui.current))
            })
            .take(8)
            .collect()
    });
    let panel = UI.with_borrow_mut(|state| {
        let ui = state?;
        for (btn, _) in ui.tab_search.rows.drain(..) {
            ui.tab_search
                .panel
                .remove_child_view(Some(&mut View::from(&btn)));
        }
        for (id, label, is_current) in matches {
            let mut delegate = TabSearchRowButton::new(id);
            let Some(btn) =
                label_button_create(Some(&mut delegate), Some(&CefString::from(label.as_str())))
            else {
                continue;
            };
            btn.set_horizontal_alignment(HorizontalAlignment::LEFT);
            btn.set_enabled_text_colors(if is_current {
                palette.accent
            } else {
                palette.text
            });
            View::from(&btn).set_background_color(palette.surface);
            ui.tab_search
                .panel
                .add_child_view(Some(&mut View::from(&btn)));
            ui.tab_search.rows.push((btn, id));
        }
        Some(ui.tab_search.panel.clone())
    });
    if let Some(window) = panel.and_then(|p| p.window()) {
        window.layout();
        sync_overlays();
    }
}

wrap_button_delegate! {
    struct TabSearchRowButton { browser_id: i32, }
    impl ViewDelegate {}
    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {
            close_tab_search();
            if let Some((index, _, _)) = tab_position(self.browser_id) {
                switch(index);
            }
        }
    }
}

wrap_textfield_delegate! {
    struct TabSearchInputDelegate {}
    impl ViewDelegate {}
    impl TextfieldDelegate {
        fn on_after_user_action(&self, textfield: Option<&mut Textfield>) {
            let Some(field) = textfield else { return };
            let query = CefString::from(&field.text()).to_string();
            update_tab_search(&query);
        }
        fn on_key_event(&self, _textfield: Option<&mut Textfield>, event: Option<&KeyEvent>) -> i32 {
            let Some(event) = event else { return 0 };
            if event.type_ != KeyEventType::RAWKEYDOWN && event.type_ != KeyEventType::KEYDOWN {
                return 0;
            }
            if event.windows_key_code == 27 {
                close_tab_search();
                return 1;
            }
            if event.windows_key_code == 13 {
                let first = UI.with_borrow(|ui| ui?.tab_search.rows.first().map(|(_, id)| *id));
                close_tab_search();
                if let Some(id) = first
                    && let Some((index, _, _)) = tab_position(id)
                {
                    switch(index);
                }
                return 1;
            }
            0
        }
    }
}

fn find_bar() -> Option<FindBar> {
    let p = theme::palette();
    let panel = panel_create(Some(&mut FindPanelDelegate::new()))?;
    panel.set_background_color(p.surface);
    panel.set_visible(0);
    let layout = panel.set_to_box_layout(Some(&BoxLayoutSettings {
        horizontal: 1,
        between_child_spacing: 6,
        inside_border_insets: Insets {
            top: 4,
            bottom: 4,
            left: 10,
            right: 10,
        },
        cross_axis_alignment: AxisAlignment::CENTER,
        ..Default::default()
    }))?;
    let input = textfield_create(Some(&mut FindInputDelegate::new()))?;
    input.set_placeholder_text(Some(&CefString::from("Auf Seite suchen …")));
    input.set_background_color(p.field);
    input.set_accessible_name(Some(&CefString::from("Auf Seite suchen")));
    let mut input_view = View::from(&input);
    panel.add_child_view(Some(&mut input_view));
    layout.set_flex_for_view(Some(&mut input_view), 1);

    let count = label_button_create(
        Some(&mut FindButtonDelegate::new(0)),
        Some(&CefString::from("")),
    )?;
    count.set_enabled(0);
    count.set_focusable(0);
    count.set_enabled_text_colors(p.text_muted);
    count.set_text_color(ButtonState::DISABLED, p.text_muted);
    panel.add_child_view(Some(&mut View::from(&count)));

    for (action, label, tip) in [
        (FIND_PREV, "‹", "Vorheriger Treffer (Umschalt+F3)"),
        (FIND_NEXT, "›", "Nächster Treffer (F3)"),
        (FIND, "✕", "Suche schließen (Esc)"),
    ] {
        let btn = label_button_create(
            Some(&mut FindButtonDelegate::new(action)),
            Some(&CefString::from(label)),
        )?;
        btn.set_tooltip_text(Some(&CefString::from(tip)));
        btn.set_accessible_name(Some(&CefString::from(tip)));
        btn.set_enabled_text_colors(p.text);
        panel.add_child_view(Some(&mut View::from(&btn)));
    }
    Some(FindBar {
        panel,
        input,
        count,
        query: String::new(),
    })
}

wrap_panel_delegate! {
    struct FindPanelDelegate {}
    impl ViewDelegate {
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(theme::palette().surface);
            }
        }
    }
    impl PanelDelegate {}
}

wrap_button_delegate! {
    struct FindButtonDelegate {
        action: i32,
    }
    impl ViewDelegate {}
    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {
            match self.action {
                FIND_NEXT => find_step(true),
                FIND_PREV => find_step(false),
                FIND => close_find(),
                _ => {}
            }
        }
    }
}

wrap_textfield_delegate! {
    struct FindInputDelegate {}
    impl ViewDelegate {}
    impl TextfieldDelegate {
        fn on_after_user_action(&self, textfield: Option<&mut Textfield>) {
            let Some(tf) = textfield else { return };
            let query = CefString::from(&tf.text()).to_string();
            run_find(query, true, false);
        }

        fn on_key_event(&self, _textfield: Option<&mut Textfield>, event: Option<&KeyEvent>) -> i32 {
            let Some(event) = event else { return 0 };
            if event.type_ != KeyEventType::RAWKEYDOWN && event.type_ != KeyEventType::KEYDOWN {
                return 0;
            }
            match event.windows_key_code {
                27 => {
                    close_find();
                    1
                }
                13 => {
                    let shift = (event.modifiers & (1 << 1)) != 0;
                    find_step(!shift);
                    1
                }
                _ => 0,
            }
        }
    }
}

fn open_find() {
    let input = UI.with_borrow_mut(|state| {
        let ui = state?;
        ui.find.panel.set_visible(1);
        Some(ui.find.input.clone())
    });
    if let Some(window) = active().and_then(|v| v.window()) {
        window.layout();
    }
    if let Some(input) = input {
        input.request_focus();
        input.select_all(0);
    }
}

fn close_find() {
    let view = active();
    if let Some(host) = view
        .as_ref()
        .and_then(|v| v.browser())
        .and_then(|b| b.host())
    {
        host.stop_finding(1);
    }
    UI.with_borrow_mut(|state| {
        if let Some(ui) = state {
            ui.find.panel.set_visible(0);
            ui.find.count.set_text(Some(&CefString::from("")));
        }
    });
    if let Some(window) = view.as_ref().and_then(|v| v.window()) {
        window.layout();
    }
    if let Some(view) = view {
        view.request_focus();
    }
}

fn run_find(query: String, forward: bool, find_next: bool) {
    UI.with_borrow_mut(|state| {
        if let Some(ui) = state {
            ui.find.query.clone_from(&query);
            if query.is_empty() {
                ui.find.count.set_text(Some(&CefString::from("")));
            }
        }
    });
    let Some(host) = active().and_then(|v| v.browser()).and_then(|b| b.host()) else {
        return;
    };
    if query.is_empty() {
        host.stop_finding(1);
        return;
    }
    host.find(
        Some(&CefString::from(query.as_str())),
        forward as i32,
        0,
        find_next as i32,
    );
}

fn find_step(forward: bool) {
    let query = UI.with_borrow(|state| {
        let ui = state.as_ref()?;
        (!ui.find.query.is_empty()).then(|| ui.find.query.clone())
    });
    if let Some(query) = query {
        run_find(query, forward, true);
    } else {
        open_find();
    }
}

pub fn update_find_result(active_ordinal: i32, count: i32) {
    UI.with_borrow(|state| {
        let Some(ui) = state.as_ref() else { return };
        if ui.find.query.is_empty() {
            return;
        }
        let text = if count <= 0 {
            "0 / 0".to_owned()
        } else {
            format!("{active_ordinal} / {count}")
        };
        ui.find
            .count
            .set_text(Some(&CefString::from(text.as_str())));
    });
}

// ---------------------------------------------------------------------------
// Persistent per-profile window size & per-host zoom levels
// ---------------------------------------------------------------------------

const DEFAULT_WINDOW_SIZE: (i32, i32) = (1200, 800);
const MIN_WINDOW_SIZE: (i32, i32) = (640, 480);
const MAX_WINDOW_SIZE: (i32, i32) = (7680, 4320);

fn window_size_path() -> Option<PathBuf> {
    pages::persistent()
        .then(Preferences::path)
        .flatten()
        .map(|p| p.with_extension("window.json"))
}

fn clamp_window_size(width: i32, height: i32) -> (i32, i32) {
    (
        width.clamp(MIN_WINDOW_SIZE.0, MAX_WINDOW_SIZE.0),
        height.clamp(MIN_WINDOW_SIZE.1, MAX_WINDOW_SIZE.1),
    )
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WindowBounds {
    pub width: i32,
    pub height: i32,
    #[serde(default)]
    pub x: Option<i32>,
    #[serde(default)]
    pub y: Option<i32>,
    #[serde(default)]
    pub maximized: bool,
}

impl Default for WindowBounds {
    fn default() -> Self {
        Self {
            width: DEFAULT_WINDOW_SIZE.0,
            height: DEFAULT_WINDOW_SIZE.1,
            x: None,
            y: None,
            maximized: false,
        }
    }
}

pub fn load_window_state() -> WindowBounds {
    let Some(path) = window_size_path() else {
        return WindowBounds::default();
    };
    let Some(bytes) = super::read_bounded(&path, 64 * 1024) else {
        return WindowBounds::default();
    };
    if let Ok(mut state) = serde_json::from_slice::<WindowBounds>(&bytes) {
        let (w, h) = clamp_window_size(state.width, state.height);
        state.width = w;
        state.height = h;
        return state;
    }
    // Abwaertskompatibilitaet fuer altes [width, height]-Format.
    serde_json::from_slice::<(i32, i32)>(&bytes)
        .map(|(w, h)| {
            let (width, height) = clamp_window_size(w, h);
            WindowBounds {
                width,
                height,
                ..Default::default()
            }
        })
        .unwrap_or_default()
}

pub fn load_window_size() -> (i32, i32) {
    let state = load_window_state();
    (state.width, state.height)
}

pub fn save_window_state(bounds: &Rect, maximized: bool) {
    let Some(path) = window_size_path() else {
        return;
    };
    thread_local! {
        static LAST_SAVED: std::cell::Cell<Option<WindowBounds>> = const { std::cell::Cell::new(None) };
    }
    let mut state = LAST_SAVED.get().unwrap_or_else(load_window_state);
    if maximized {
        state.maximized = true;
    } else {
        if bounds.width < MIN_WINDOW_SIZE.0 || bounds.height < MIN_WINDOW_SIZE.1 {
            return;
        }
        let (width, height) = clamp_window_size(bounds.width, bounds.height);
        state.width = width;
        state.height = height;
        state.x = Some(bounds.x);
        state.y = Some(bounds.y);
        state.maximized = false;
    }
    if LAST_SAVED.get() == Some(state) {
        return;
    }
    LAST_SAVED.set(Some(state));
    if let Ok(data) = serde_json::to_vec(&state) {
        let _ = super::atomic_write(&path, &data);
    }
}

const ZOOM_STEP: f64 = 0.5;
const ZOOM_MIN: f64 = -5.0;
const ZOOM_MAX: f64 = 5.0;
const MAX_ZOOM_HOSTS: usize = 256;

fn zoom_path() -> Option<PathBuf> {
    pages::persistent()
        .then(Preferences::path)
        .flatten()
        .map(|p| p.with_extension("zoom.json"))
}

fn zoom_percent(level: f64) -> i32 {
    (100.0 * 1.2_f64.powf(level)).round() as i32
}

thread_local! {
    static ZOOM_LEVELS: RefCell<Option<HashMap<String, f64>>> = const { RefCell::new(None) };
}

fn with_zoom_map<R>(f: impl FnOnce(&mut HashMap<String, f64>) -> R) -> R {
    ZOOM_LEVELS.with_borrow_mut(|slot| {
        let map = slot.get_or_insert_with(|| {
            zoom_path()
                .and_then(|p| super::read_bounded(&p, 256 * 1024))
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default()
        });
        f(map)
    })
}

fn save_zoom_map(map: &HashMap<String, f64>) {
    let Some(path) = zoom_path() else { return };
    if let Ok(data) = serde_json::to_vec(map) {
        let _ = super::atomic_write(&path, &data);
    }
}

fn store_zoom_level(map: &mut HashMap<String, f64>, host: String, level: f64) -> bool {
    if level.abs() < 0.01 {
        return map.remove(&host).is_some();
    }
    if map
        .get(&host)
        .is_some_and(|old| (*old - level).abs() <= 0.001)
    {
        return false;
    }
    if map.len() >= MAX_ZOOM_HOSTS
        && !map.contains_key(&host)
        && let Some(first) = map.keys().next().cloned()
    {
        map.remove(&first);
    }
    map.insert(host, level);
    true
}

fn persist_zoom_for_url(url: &str, level: f64) {
    let Some(host) = super::adblock::host_of(url) else {
        return;
    };
    with_zoom_map(|map| {
        if store_zoom_level(map, host, level) {
            save_zoom_map(map);
        }
    });
}

fn persist_browser_zoom(browser: &Browser) {
    if browser.is_loading() != 0 {
        return;
    }
    let Some((url, level)) = UI.with_borrow(|ui| {
        let ui = ui?;
        let tab = ui.tabs.iter().find(|tab| {
            tab.view
                .browser()
                .is_some_and(|b| b.identifier() == browser.identifier())
        })?;
        let level = browser.host()?.zoom_level();
        Some((tab.url.clone(), level))
    }) else {
        return;
    };
    persist_zoom_for_url(&url, level);
}

fn apply_zoom_for_url(browser: &Browser, url: &str) {
    let level = super::adblock::host_of(url)
        .map(|host| with_zoom_map(|map| map.get(&host).copied().unwrap_or(0.0)))
        .unwrap_or(0.0);
    if let Some(bhost) = browser.host() {
        if (bhost.zoom_level() - level).abs() > 0.01 {
            bhost.set_zoom_level(level);
        }
        let is_active = active()
            .and_then(|v| v.browser())
            .is_some_and(|b| b.identifier() == browser.identifier());
        if is_active {
            update_zoom_badge(level);
            remember_zoom(browser.identifier(), url, level);
        }
    }
}

fn update_zoom_badge(level: f64) {
    let Some(button) = UI.with_borrow(|ui| Some(ui?.toolbar.zoom.clone())) else {
        return;
    };
    let pct = zoom_percent(level);
    let visible = (pct - 100).abs() >= 1;
    let was_visible = button.is_visible() != 0;
    if visible {
        let text = format!("{pct}%");
        if CefString::from(&button.text()).to_string() != text {
            button.set_text(Some(&CefString::from(text.as_str())));
        }
        button.set_tooltip_text(Some(&CefString::from(
            format!("Zoom: {pct} % (Klick zum Zurücksetzen auf 100 %)").as_str(),
        )));
    }
    if visible != was_visible {
        button.set_visible(visible as i32);
        if let Some(window) = button.window() {
            window.layout();
            sync_overlays();
        }
    }
}

fn refresh_zoom_badge() {
    let level = active()
        .and_then(|v| v.browser())
        .and_then(|b| b.host())
        .map(|h| h.zoom_level())
        .unwrap_or(0.0);
    update_zoom_badge(level);
}

#[derive(Debug)]
struct ZoomObservation {
    browser_id: i32,
    host: Option<String>,
    level: f64,
}

thread_local! {
    static LAST_ZOOM: RefCell<Option<ZoomObservation>> = const { RefCell::new(None) };
}

fn remember_zoom(browser_id: i32, url: &str, level: f64) {
    LAST_ZOOM.with_borrow_mut(|last| {
        *last = Some(ZoomObservation {
            browser_id,
            host: super::adblock::host_of(url),
            level,
        });
    });
}

fn active_zoom_context() -> Option<(i32, String, f64)> {
    UI.with_borrow(|ui| {
        let ui = ui?;
        let tab = ui.tabs.get(ui.current)?;
        let browser = tab.view.browser()?;
        let level = browser.host()?.zoom_level();
        Some((browser.identifier(), tab.url.clone(), level))
    })
}

fn observe_active_zoom() {
    let Some((browser_id, url, level)) = active_zoom_context() else {
        return;
    };
    let host = super::adblock::host_of(&url);
    let (same_browser, old_level, same_context) = LAST_ZOOM.with_borrow(|last| {
        last.as_ref().map_or((false, f64::NAN, false), |old| {
            (
                old.browser_id == browser_id,
                old.level,
                old.browser_id == browser_id && old.host == host,
            )
        })
    });
    if same_context && (old_level - level).abs() > 0.001 {
        persist_zoom_for_url(&url, level);
    }
    if !same_browser || (old_level - level).abs() > 0.001 {
        update_zoom_badge(level);
    }
    remember_zoom(browser_id, &url, level);
}

/// CEF 158 hat keinen Zoom-Change-Callback. Chromium behandelt Strg+Mausrad
/// selbst; ein kurzer UI-Poll haelt den Zoom-Badge auch fuer diese Aenderungen
/// aktuell und speichert sie pro Host. Beim Tab-Wechsel wird der Zoom des
/// neuen Tabs angezeigt.
pub(crate) fn start_zoom_poll() {
    post_delayed_task(ThreadId::UI, Some(&mut ZoomPoll::new()), 200);
}

wrap_task! {
    struct ZoomPoll;
    impl Task {
        fn execute(&self) {
            observe_active_zoom();
            post_delayed_task(ThreadId::UI, Some(&mut ZoomPoll::new()), 200);
        }
    }
}

fn change_zoom(delta: Option<f64>) {
    let Some(view) = active() else { return };
    let url = current_url(&view);
    let Some(browser) = view.browser() else {
        return;
    };
    let Some(host_obj) = browser.host() else {
        return;
    };
    let next = match delta {
        Some(step) => (host_obj.zoom_level() + step).clamp(ZOOM_MIN, ZOOM_MAX),
        None => 0.0,
    };
    host_obj.set_zoom_level(next);
    update_zoom_badge(next);
    persist_zoom_for_url(&url, next);
    remember_zoom(browser.identifier(), &url, next);
}

fn toggle_mute_active_tab() {
    let Some(index) = UI.with_borrow(|ui| Some(ui?.current)) else {
        return;
    };
    toggle_mute_tab(index);
}

pub(super) fn toggle_mute_tab(index: usize) {
    let Some(host) =
        UI.with_borrow(|ui| ui?.tabs.get(index)?.view.browser().and_then(|b| b.host()))
    else {
        return;
    };
    let muted = host.is_audio_muted() != 0;
    host.set_audio_muted((!muted) as i32);
    refresh_tabs();
}

pub(super) fn toggle_pin_tab(index: usize) {
    UI.with_borrow_mut(|state| {
        let Some(ui) = state else { return };
        if index >= ui.tabs.len() {
            return;
        }
        let next = !ui.tabs[index].pinned;
        ui.tabs[index].pinned = next;
        // Angepinnte Tabs immer buendig links halten.
        let pinned_before = ui.tabs.iter().filter(|t| t.pinned).count();
        let target = if next {
            pinned_before.saturating_sub(1)
        } else {
            pinned_before
        };
        if index != target && target < ui.tabs.len() {
            let tab = ui.tabs.remove(index);
            ui.tabs.insert(target, tab);
            ui.current = if ui.current == index {
                target
            } else if index < ui.current && ui.current <= target {
                ui.current - 1
            } else if target <= ui.current && ui.current < index {
                ui.current + 1
            } else {
                ui.current
            };
        }
    });
    refresh_tabs();
    recovery::checkpoint();
}

pub(super) fn duplicate_tab(index: usize) {
    let url = UI.with_borrow(|ui| {
        let tab = ui?.tabs.get(index)?;
        let u = current_url(&tab.view);
        (!u.is_empty()).then_some(u)
    });
    if let Some(url) = url {
        // Editor-Tokens gehören genau einem Browser-Dokument. Statt die
        // interne Data-URL zu kopieren, wird die Datei frisch geöffnet.
        let url = editor::path_for_url(&url)
            .and_then(|path| url::Url::from_file_path(path).ok())
            .map(|url| url.to_string())
            .unwrap_or(url);
        new_tab(&url);
    }
}

pub(crate) fn reload_browser(browser: &Browser) {
    if browser.is_loading() != 0 {
        browser.stop_load();
        editor::reload_stopped(browser.identifier());
    } else if editor::confirm_reload(browser) {
        browser.reload();
    }
}

pub(crate) fn reload_view(view: &BrowserView) {
    if let Some(browser) = view.browser() {
        reload_browser(&browser);
    }
}

pub(super) fn reload_tab(index: usize) {
    let view = UI.with_borrow(|ui| ui?.tabs.get(index).map(|tab| tab.view.clone()));
    if let Some(view) = view {
        reload_view(&view);
    }
}

pub(super) fn close_other_tabs(keep: usize) {
    let browsers: Vec<Browser> = UI.with_borrow(|ui| {
        let Some(ui) = ui else { return Vec::new() };
        ui.tabs
            .iter()
            .enumerate()
            .filter(|(i, tab)| *i != keep && !tab.pinned)
            .filter_map(|(_, tab)| tab.view.browser())
            .collect()
    });
    for browser in browsers {
        close_user_tab(&browser);
    }
}

pub(super) fn close_tabs_right(index: usize) {
    let browsers: Vec<Browser> = UI.with_borrow(|ui| {
        let Some(ui) = ui else { return Vec::new() };
        ui.tabs
            .iter()
            .enumerate()
            .filter(|(i, tab)| *i > index && !tab.pinned)
            .filter_map(|(_, tab)| tab.view.browser())
            .collect()
    });
    for browser in browsers {
        close_user_tab(&browser);
    }
}

pub(super) fn sync_window_icon() {
    let Some((window, png)) = UI.with_borrow(|ui| {
        let ui = ui?;
        let tab = ui.tabs.get(ui.current)?;
        let window = tab.view.window()?;
        Some((window, tab.favicon_png.clone()))
    }) else {
        return;
    };
    super::icons::set_window_favicon(&window, png.as_deref());
}

struct Ui {
    bookmarks: bookmarks::Bar,
    omnibox: omnibox::Omnibox,
    toolbar: Toolbar,
    layout: BoxLayout,
    tabstrip: BrowserView,
    recovery_bar: Panel,
    recovery_button: LabelButton,
    find: FindBar,
    tab_search: TabSearchBar,
    status: StatusBubble,
    tabs_menu: tabs_menu::TabsMenu,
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
    refresh_zoom_badge();
    if let Some(badge) = UI.with_borrow(|ui| ui?.toolbar.shield.clone()) {
        update_shield(&badge);
    }
    bookmarks::refresh(url);
    if let Some(bar) = address() {
        bar.set_text(Some(&CefString::from(pages::address(url).as_ref())));
    }
    // Navigation beendet die Statusanzeige (wie in Chrome).
    hide_status();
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
        let Some((title, same_document)) = UI.with_borrow_mut(|ui| {
            let ui = ui?;
            let tab = ui.tabs.get_mut(i)?;
            let old_document = tab.url.split('#').next();
            let same_document = url.starts_with("data:")
                && tab.url != url
                && old_document == url.split('#').next();
            tab.url = url.to_owned();
            Some((tab.title.clone(), same_document))
        }) else {
            return;
        };
        let prefer_accelerators = i32::from(editor::identify(url).is_none());
        let view = UI.with_borrow(|ui| ui?.tabs.get(i).map(|tab| tab.view.clone()));
        if let Some(view) = view {
            view.set_prefer_accelerators(prefer_accelerators);
        }
        editor::navigated(browser, url);
        editor::attach(browser);
        omnibox::record(url, &title);
        apply_zoom_for_url(browser, url);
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
        omnibox::retitle(&url, &title);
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
    let Some(unchanged) = UI.with_borrow_mut(|mut state| {
        let tab = state.as_mut()?.tabs.get_mut(index)?;
        if !loading {
            tab.progress = 0;
        }
        Some(std::mem::replace(&mut tab.loading, loading) == loading)
    }) else {
        return;
    };
    if unchanged {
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
    let changed = UI.with_borrow_mut(|mut ui| {
        let tab = ui.as_mut()?.tabs.get_mut(index)?;
        Some(tab.loading && std::mem::replace(&mut tab.progress, percent) != percent)
    });
    if changed != Some(true) {
        return;
    }
    tabs::refresh_progress(browser.identifier(), percent);
    if index == current {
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

const AUTO_SLEEP_AFTER: std::time::Duration = std::time::Duration::from_secs(300);
const AUTO_SLEEP_INTERVAL_MS: i64 = 60_000;

const MEDIA_PLAYING_JS: &str = r#"(()=>{try{
if(navigator.mediaSession&&navigator.mediaSession.playbackState==='playing')return true;
for(const m of document.querySelectorAll('video,audio')){
if(!m.paused&&!m.ended&&m.readyState>1)return true;
}
return false;
}catch(_){return false;}})()"#;

fn tab_eligible_for_auto_sleep(
    is_current: bool,
    sleeping: bool,
    loading: bool,
    is_internal: bool,
    media_active: bool,
    idle: std::time::Duration,
) -> bool {
    !is_current
        && !sleeping
        && !loading
        && !is_internal
        && !media_active
        && idle >= AUTO_SLEEP_AFTER
}

thread_local! {
    static SLEEP_OBSERVERS: std::cell::RefCell<HashMap<i32, cef::Registration>> =
        std::cell::RefCell::new(HashMap::new());
}

static SLEEP_PENDING: std::sync::Mutex<Option<HashMap<i32, (i32, i32)>>> =
    std::sync::Mutex::new(None);

fn take_sleep_pending(msg_id: i32) -> Option<(i32, i32)> {
    SLEEP_PENDING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|map| map.remove(&msg_id))
}

wrap_dev_tools_message_observer! {
    struct SleepProbe;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            let Some((window_id, browser_id)) = take_sleep_pending(message_id) else {
                return;
            };
            if success == 0 {
                return;
            }
            let Some(bytes) = result else { return };
            let Ok(message) = serde_json::from_slice::<serde_json::Value>(bytes) else {
                return;
            };
            // Only freeze when explicitly confirmed that no media is playing.
            if message.pointer("/result/value").and_then(|v| v.as_bool()) != Some(false) {
                return;
            }
            in_window(window_id, || {
                let candidate = UI.with_borrow(|ui| {
                    let ui = ui?;
                    let idx = ui
                        .tabs
                        .iter()
                        .position(|t| t.view.browser().is_some_and(|b| b.identifier() == browser_id))?;
                    let tab = &ui.tabs[idx];
                    if !tab_eligible_for_auto_sleep(
                        idx == ui.current,
                        tab.sleeping,
                        tab.loading || tab.view.browser().is_some_and(|b| b.is_loading() != 0),
                        pages::identify(&tab.url).is_some(),
                        tab.media_active,
                        tab.last_active.elapsed(),
                    ) {
                        return None;
                    }
                    Some((idx, tab.view.clone()))
                });
                if let Some((idx, view)) = candidate
                    && lifecycle(&view, "frozen")
                {
                    UI.with_borrow_mut(|ui| {
                        if let Some(ui) = ui
                            && let Some(tab) = ui.tabs.get_mut(idx)
                        {
                            tab.sleeping = true;
                        }
                    });
                    refresh_tabs();
                }
            });
        }
    }
}

fn auto_sleep_check(window_id: i32) {
    let exists = WINDOWS.with_borrow(|all| all.contains_key(&window_id));
    if !exists {
        return;
    }
    in_window(window_id, || {
        let candidates = UI.with_borrow(|ui| {
            let Some(ui) = ui else { return vec![] };
            ui.tabs
                .iter()
                .enumerate()
                .filter_map(|(i, t)| {
                    let loading =
                        t.loading || t.view.browser().is_some_and(|b| b.is_loading() != 0);
                    if !tab_eligible_for_auto_sleep(
                        i == ui.current,
                        t.sleeping,
                        loading,
                        pages::identify(&t.url).is_some(),
                        t.media_active,
                        t.last_active.elapsed(),
                    ) {
                        return None;
                    }
                    let browser = t.view.browser()?;
                    Some((browser.identifier(), browser))
                })
                .collect::<Vec<_>>()
        });
        for (browser_id, browser) in candidates {
            let Some(host) = browser.host() else { continue };
            let registered = SLEEP_OBSERVERS.with_borrow(|map| map.contains_key(&browser_id));
            if !registered {
                if let Some(reg) = host.add_dev_tools_message_observer(Some(&mut SleepProbe::new()))
                {
                    SLEEP_OBSERVERS.with_borrow_mut(|map| {
                        map.insert(browser_id, reg);
                    });
                } else {
                    continue;
                }
            }
            let Some(mut params) = dictionary_value_create() else {
                continue;
            };
            params.set_string(
                Some(&CefString::from("expression")),
                Some(&CefString::from(MEDIA_PLAYING_JS)),
            );
            params.set_bool(Some(&CefString::from("returnByValue")), 1);
            let msg_id = host.execute_dev_tools_method(
                0,
                Some(&CefString::from("Runtime.evaluate")),
                Some(&mut params),
            );
            if msg_id > 0 {
                let mut guard = SLEEP_PENDING.lock().unwrap_or_else(|e| e.into_inner());
                let map = guard.get_or_insert_with(HashMap::new);
                if map.len() > 64 {
                    map.clear();
                }
                map.insert(msg_id, (window_id, browser_id));
            }
        }
    });
    post_delayed_task(
        ThreadId::UI,
        Some(&mut AutoSleepTick::new(window_id)),
        AUTO_SLEEP_INTERVAL_MS,
    );
}

wrap_task! {
    struct AutoSleepTick {
        window_id: i32,
    }
    impl Task {
        fn execute(&self) {
            auto_sleep_check(self.window_id);
        }
    }
}

pub fn set_media_access(browser: &Browser, active: bool) {
    let id = browser.identifier();
    if let Some((index, _, _)) = tab_position(id) {
        UI.with_borrow_mut(|ui| {
            if let Some(ui) = ui
                && let Some(tab) = ui.tabs.get_mut(index)
            {
                tab.media_active = active;
            }
        });
    }
}

pub fn forget_sleep_observer(browser_id: i32) {
    SLEEP_OBSERVERS.with_borrow_mut(|map| {
        map.remove(&browser_id);
    });
    let mut guard = SLEEP_PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(map) = guard.as_mut() {
        map.retain(|_, (_, id)| *id != browser_id);
    }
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
                    && !t.media_active
                    && pages::identify(&t.url).is_none()
                    && t.view.browser().is_some_and(|b| b.is_loading() == 0)
            })
            .map(|(i, t)| (i, t.view.clone()))
            .collect::<Vec<_>>()
    });
    for (i, view) in views {
        if lifecycle(&view, "frozen") {
            UI.with_borrow_mut(|mut ui| {
                if let Some(tab) = ui.as_mut().and_then(|ui| ui.tabs.get_mut(i)) {
                    tab.sleeping = true;
                }
            });
        }
    }
    refresh_tabs();
}

/// Aktiviert im bereits per `in_window` gesetzten Fenster den Tab, der zu
/// `browser_id` gehoert (ueber den normalen `switch`-Pfad inkl. Modal-Hooks).
pub(crate) fn activate_tab_by_browser_id(browser_id: i32) {
    let index = UI.with_borrow(|state| {
        state.as_ref().and_then(|ui| {
            ui.tabs
                .iter()
                .position(|t| t.view.browser().is_some_and(|b| b.identifier() == browser_id))
        })
    });
    if let Some(index) = index {
        switch(index);
    }
}

fn switch(index: usize) {
    let now = std::time::Instant::now();
    let Some((old, view, title, loading)) = UI.with_borrow_mut(|state| {
        let ui = state?;
        let old_index = ui.current;
        if index >= ui.tabs.len() || old_index >= ui.tabs.len() {
            return None;
        }
        let old = ui.tabs[old_index].view.clone();
        if recovery::safe(&ui.tabs[old_index].url) {
            ui.last_web = old.browser().map(|b| b.identifier());
        }
        ui.tabs[old_index].last_active = now;
        ui.current = index;
        ui.tabs[index].last_active = now;
        let tab = &ui.tabs[index];
        Some((old, tab.view.clone(), tab.title.clone(), tab.loading))
    }) else {
        return;
    };
    if let Some(browser) = old.browser() {
        persist_browser_zoom(&browser);
    }
    let was_sleeping = UI.with_borrow_mut(|mut ui| {
        ui.as_mut()
            .and_then(|ui| ui.tabs.get_mut(index))
            .is_some_and(|tab| std::mem::take(&mut tab.sleeping))
    });
    if was_sleeping {
        lifecycle(&view, "active");
    }
    old.set_visible(0);
    if let Some(host) = old.browser().and_then(|b| b.host()) {
        host.was_hidden(1);
    }
    view.set_visible(1);
    if let Some(host) = view.browser().and_then(|b| b.host()) {
        host.was_hidden(0);
    }
    view.invalidate_layout();
    set_reload_loading(loading);
    bookmarks::refresh_progress();
    if let Some(window) = view.window() {
        window.set_title(Some(&CefString::from(title.as_str())));
        window.layout();
    }
    sync_window_icon();
    let url = current_url(&view);
    display_url(&url);
    if let Some(browser) = view.browser() {
        if let Some(host) = browser.host() {
            remember_zoom(browser.identifier(), &url, host.zoom_level());
        }
        if let Some(window) = view.window() {
            dialogs::on_tab_activated(window.id(), browser.identifier());
        }
    }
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

pub fn open_background_tab(url: &str) -> bool {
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
    attach_tab_mode(&view, true)
}

// Keep the original BrowserView: OAuth popups rely on their opener and session.
pub fn attach_tab(view: &BrowserView) -> bool {
    attach_tab_mode(view, false)
}

fn attach_tab_mode(view: &BrowserView, background: bool) -> bool {
    let Some(window) = active().and_then(|v| v.window()) else {
        return false;
    };
    let Some(layout) = UI.with_borrow(|state| state.as_ref().map(|ui| ui.layout.clone())) else {
        return false;
    };
    view.set_prefer_accelerators(1);
    let Some(index) = UI.with_borrow_mut(|mut state| {
        let ui = state.as_mut()?;
        ui.tabs.push(Tab {
            view: view.clone(),
            title: "Oxyd".into(),
            url: String::new(),
            sleeping: false,
            loading: view.browser().is_some_and(|b| b.is_loading() != 0),
            progress: 0,
            pinned: false,
            favicon: None,
            favicon_png: None,
            icon_request: 0,
            last_active: std::time::Instant::now(),
            media_active: false,
        });
        Some(ui.tabs.len() - 1)
    }) else {
        return false;
    };
    let mut child = View::from(view);
    window.add_child_view(Some(&mut child));
    layout.set_flex_for_view(Some(&mut child), 1);
    if background {
        view.set_visible(0);
        if let Some(host) = view.browser().and_then(|b| b.host()) {
            host.was_hidden(1);
        }
        window.layout();
        refresh_tabs();
        recovery::checkpoint();
    } else {
        switch(index);
    }
    true
}

fn close_tab() {
    if let Some(browser) = active().and_then(|view| view.browser()) {
        close_user_tab(&browser);
    }
}

/// Nutzer-initiierter Tab-Close (Strg+W, ×, Mittelklick, Kontextmenü).
/// Verwirft zuerst ein eventuell hängendes Fenster-Close-Flag: Nach einem
/// abgebrochenen Fenster-Close (beforeunload-Dialog, "Bleiben" gewählt)
/// blieb das Flag stehen, und handle_close deutete den nächsten Tab-Close
/// desselben Tabs als Fenster-Close -- CEF zerstörte darauf das komplette
/// Fenster samt aller Tabs. Ein Nutzer-Tab-Close ist nie ein Fenster-Close.
pub(super) fn close_user_tab(browser: &Browser) {
    persist_browser_zoom(browser);
    WINDOW_CLOSE.with(|pending| pending.set(None));
    if let Some(host) = browser.host() {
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
    if !editor::confirm_close(id) {
        return true;
    }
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
    dialogs::reset_tab(id);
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
    let Some(view) = UI.with_borrow_mut(|mut state| {
        let ui = state.as_mut()?;
        if index >= ui.tabs.len() {
            return None;
        }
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
        Some(tab.view)
    }) else {
        return;
    };
    recovery::checkpoint();
    if let Some(window) = view.window() {
        window.remove_child_view(Some(&mut View::from(&view)));
        window.layout();
    }
    refresh_tabs();
    pages::refresh();
}

pub fn can_close() -> i32 {
    // CEF ruft CanClose beim Schliessen teils reentrant auf (TryCloseBrowser ->
    // DoClose -> weitere Close-Notification). Im inneren Aufruf nicht erneut
    // try_close_browser starten (sonst inner 1 / outer 0 -> Fensterclose wird
    // nach bereits gestartetem Browser-Close abgebrochen).
    let depth = CAN_CLOSE_DEPTH.with(|d| {
        let v = d.get();
        d.set(v.saturating_add(1));
        v
    });
    struct DepthGuard;
    impl Drop for DepthGuard {
        fn drop(&mut self) {
            CAN_CLOSE_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
        }
    }
    let _guard = DepthGuard;
    if depth > 0 {
        return 1;
    }

    // Offene eigene Tab-Modale halten das Fenster-Close immer zuerst an.
    // Hinweis: is_ready_to_be_closed() bedeutet in CEF nur "kein beforeunload
    // ausstehend" und darf hier NICHT als "Browser schliesst schon" genutzt werden.
    if dialogs::defer_window_close(CURRENT.get()) {
        return 0;
    }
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
        let Some(host) = browser.host() else {
            continue;
        };
        WINDOW_CLOSE.with(|pending| pending.set(Some(browser.identifier())));
        let ready = host.try_close_browser();
        WINDOW_CLOSE.with(|pending| pending.set(None));
        if ready == 0 {
            return 0;
        }
    }
    1
}

pub fn clear(id: i32) {
    dialogs::on_window_closed(id);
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
    tabs_menu::hide();
    if let Some(engine) = search_engine_command(id) {
        let mut prefs = PREFS.with_borrow(|p| *p);
        prefs.search = engine;
        if let Err(error) = pages::save_preferences(prefs) {
            eprintln!("Oxyd: Einstellungen: {error}");
        }
        return;
    }
    match id {
        WINDOW => {
            if let Some(host) = active().and_then(|v| v.browser()).and_then(|b| b.host()) {
                let _ = super::simple_app::new_window(&host);
            }
        }
        PRIVATE => super::session::open(false, None),
        TOR => super::session::open(true, None),
        SETTINGS => pages::open("settings"),
        SHORTCUTS => pages::open("shortcuts"),
        WORKSPACES => pages::open("workspaces"),
        RESEARCH => pages::open("research"),
        IMPORT_BOOKMARKS => {
            if let Some(id) = UI.with_borrow(|ui| ui?.tabstrip.window().map(|w| w.id())) {
                bookmarks::prompt_import_html(id);
            }
        }
        EXPORT_BOOKMARKS => bookmarks::prompt_export_html(),
        IMPORT_BROWSER => pages::open("import"),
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
        FIND => open_find(),
        FIND_NEXT => find_step(true),
        FIND_PREV => find_step(false),
        TAB_SEARCH => open_tab_search(),
        ZOOM_IN => change_zoom(Some(ZOOM_STEP)),
        ZOOM_OUT => change_zoom(Some(-ZOOM_STEP)),
        ZOOM_RESET => change_zoom(None),
        MUTE_TAB => toggle_mute_active_tab(),
        DUPLICATE_TAB => {
            if let Some(index) = UI.with_borrow(|ui| ui.map(|ui| ui.current)) {
                duplicate_tab(index);
            }
        }
        MOVE_LEFT | MOVE_RIGHT => tabs::move_current(id == MOVE_RIGHT),
        // Leere Tab-Liste nie teilen (Invariantenbruch nach Zombie-Tabs).
        NEXT => tabs::cycle(1),
        PREV => tabs::cycle(-1),
        ADDRESS => focus_address(),
        GO_HOME => {
            if let Some(view) = active() {
                navigate(&view, &home_url());
                view.request_focus();
            }
        }
        BOOKMARK => bookmarks::toggle(),
        PRINT => {
            if let Some(browser) = active().and_then(|v| v.browser()) {
                super::win_dialogs::print_page_as_pdf(Some(&browser), true);
            }
        }
        OPEN_EXTERNAL => {
            if let Some(view) = active() {
                let url = current_url(&view);
                let _ = dialogs::open_in_default_browser(&url);
            }
        }
        BLOCKER_SITE => {
            let Some(view) = active() else { return };
            let url = current_url(&view);
            let Some(host) = super::adblock::host_of(&url) else {
                return;
            };
            if let Err(error) = super::adblock::toggle_site(&host) {
                eprintln!("Oxyd: Werbeblocker-Ausnahme: {error}");
                return;
            }
            if let Some(mut browser) = view.browser() {
                super::adblock::refresh_site_scripts(Some(&mut browser), &url);
            }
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
        FIRST_DOWNLOAD..FIRST_TAB => {
            let idx = (id - FIRST_DOWNLOAD) as usize;
            let entries = super::simple_handler::download_entries();
            if let Some(entry) = entries.get(idx)
                && !entry.full_path.is_empty()
                && let Some(parent) = std::path::Path::new(&entry.full_path).parent()
            {
                let _ = super::command("explorer").arg(parent).spawn();
            }
        }
        CLEAR_DOWNLOADS => {
            super::simple_handler::clear_finished_downloads();
            refresh_download_badges();
        }
        FIRST_TAB.. => switch((id - FIRST_TAB) as usize),
        BLANK_HOME | COOL | KEEP_SESSION_COOKIES => {
            let mut prefs = PREFS.with_borrow(|p| *p);
            match id {
                BLANK_HOME => prefs.blank = !prefs.blank,
                COOL => prefs.cool = !prefs.cool,
                KEEP_SESSION_COOKIES => prefs.keep_session_cookies = !prefs.keep_session_cookies,
                _ => unreachable!(),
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
    if matches!(action, Action::Tabs) {
        if let Some(button) = button.as_label_button() {
            tabs_menu::toggle(&button);
        }
        return;
    }
    let Some(window) = button.window() else {
        return;
    };
    let Some(mut model) = menu_model_create(Some(&mut MenuActions::new())) else {
        return;
    };
    if matches!(action, Action::Shield) {
        shield_items(&model, true);
    } else if matches!(action, Action::Downloads) {
        let entries = super::simple_handler::download_entries();
        if entries.is_empty() {
            model.add_item(
                FIRST_DOWNLOAD,
                Some(&CefString::from("Keine aktuellen Downloads")),
            );
            model.set_enabled(FIRST_DOWNLOAD, 0);
        } else {
            let slots = (FIRST_TAB - FIRST_DOWNLOAD) as usize;
            for (i, entry) in entries.iter().take(slots).enumerate() {
                let id = FIRST_DOWNLOAD + i as i32;
                let name = entry.name.replace('&', "&&");
                let label = if entry.in_progress {
                    let pct = if entry.percent < 0 {
                        format!("{} KiB", entry.received / 1024)
                    } else {
                        format!("{}%", entry.percent)
                    };
                    format!("↓ {pct}   {name}")
                } else if entry.complete {
                    format!("✓  {name}  (Ordner öffnen)")
                } else if entry.canceled {
                    format!("✕  {name}  (abgebrochen)")
                } else {
                    format!("!  {name}  (fehlgeschlagen)")
                };
                model.add_item(id, Some(&CefString::from(label.as_str())));
                model.set_enabled(id, (!entry.full_path.is_empty()) as i32);
            }
            if entries.len() > slots {
                let more = format!("… {} weitere Downloads", entries.len() - slots);
                model.add_item(0, Some(&CefString::from(more.as_str())));
                model.set_enabled(0, 0);
            }
        }
        model.add_separator();
        if !super::session::private() {
            model.add_item(
                DOWNLOADS,
                Some(&CefString::from("Alle Downloads    Strg+J")),
            );
        }
        model.add_item(
            CLEAR_DOWNLOADS,
            Some(&CefString::from("Abgeschlossene leeren")),
        );
        model.set_enabled(
            CLEAR_DOWNLOADS,
            entries.iter().any(|e| !e.in_progress) as i32,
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
                model.add_item(
                    IMPORT_BOOKMARKS,
                    Some(&CefString::from("Lesezeichen importieren (HTML)…")),
                );
                model.add_item(
                    EXPORT_BOOKMARKS,
                    Some(&CefString::from("Lesezeichen exportieren (HTML)…")),
                );
                model.add_item(
                    IMPORT_BROWSER,
                    Some(&CefString::from("Von anderem Browser importieren…")),
                );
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
        if let Some(search_menu) = model.add_sub_menu(
            SEARCH_ENGINE_MENU,
            Some(&CefString::from(
                format!("Suchmaschine: {}", p.search.label()).as_str(),
            )),
        ) {
            for (engine, command) in SearchEngine::ALL.into_iter().zip(SEARCH_ENGINE_COMMANDS) {
                search_menu.add_radio_item(command, Some(&CefString::from(engine.label())), 1);
                search_menu.set_checked(command, (engine == p.search) as i32);
            }
            for (kind, color) in theme::menu_colors() {
                search_menu.set_color_at(-1, kind, color);
            }
        }
        model.add_item(FIND, Some(&CefString::from("Auf Seite suchen    Strg+F")));
        let pct = active()
            .and_then(|v| v.browser())
            .and_then(|b| b.host())
            .map(|h| zoom_percent(h.zoom_level()))
            .unwrap_or(100);
        model.add_item(ZOOM_IN, Some(&CefString::from("Vergrößern    Strg++")));
        model.add_item(ZOOM_OUT, Some(&CefString::from("Verkleinern    Strg+-")));
        model.add_item(
            ZOOM_RESET,
            Some(&CefString::from(format!("Zoom {pct}%    Strg+0").as_str())),
        );
        model.add_item(PRINT, Some(&CefString::from("Drucken    Strg+P")));
        let external_url = active().map(|v| current_url(&v)).unwrap_or_default();
        model.add_item(
            OPEN_EXTERNAL,
            Some(&CefString::from("Im Standardbrowser öffnen")),
        );
        model.set_enabled(
            OPEN_EXTERNAL,
            dialogs::is_external_browser_url(&external_url) as i32,
        );
        model.add_separator();
        model.add_item(SETTINGS, Some(&CefString::from("Einstellungen")));
        model.add_item(SHORTCUTS, Some(&CefString::from("Tastenkürzel")));
        for (id, label, on) in [
            (BLANK_HOME, "Leere Startseite", p.blank),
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
    if super::session::blocked(url) {
        display_url(&current_url(browser_view));
        return;
    }
    if let Some(browser) = browser_view.browser() {
        editor::begin_navigation(&browser);
        if editor::should_intercept(url) {
            if !editor::confirm_navigation(&browser, url) {
                display_url(&current_url(browser_view));
                return;
            }
            editor::intercept(&browser, url);
            return;
        }
        if !editor::confirm_navigation(&browser, url) {
            display_url(&current_url(browser_view));
            return;
        }
    }
    if let Some(frame) = browser_view.browser().and_then(|b| b.main_frame()) {
        frame.load_url(Some(&CefString::from(url)));
    }
}

pub(super) fn search_url(query: &str) -> String {
    PREFS.with_borrow(|prefs| prefs.search.search_url(query))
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
    if let Some(url) = crate::shared::positional_url(value) {
        return url;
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

    search_url(value)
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
                27 => {
                    if omnibox::is_visible() {
                        omnibox::hide();
                    } else if let Some(view) = active() {
                        // Wie in gängigen Browsern: Escape ohne offene
                        // Vorschläge setzt die Adressleiste auf die aktuelle
                        // Seite zurück und gibt den Fokus an den Inhalt.
                        let shown = pages::address(&current_url(&view)).into_owned();
                        self.last_text.replace(shown.clone());
                        textfield.set_text(Some(&CefString::from(shown.as_str())));
                        view.request_focus();
                    }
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
    Zoom,
    Downloads,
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
                Action::Reload => reload_view(&view),
                Action::Bookmark => command(BOOKMARK),
                Action::Zoom => command(ZOOM_RESET),
                Action::Downloads | Action::Tabs | Action::Menu | Action::Shield => {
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
                if let Some(window) = self.button.window() {
                    window.layout();
                    sync_overlays();
                }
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
    zoom: LabelButton,
    downloads: LabelButton,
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
                "Suche oder Webadresse  ·  Strg+L"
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
    address.set_accessible_name(Some(&CefString::from("Adresse oder Suche (Strg+L)")));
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

    // Kompaktes Zoom-Badge: erscheint nur, wenn der Zoom != 100 % ist.
    let zoom = label_button_create(
        Some(&mut ToolbarButton::new(Action::Zoom)),
        Some(&CefString::from("100%")),
    )?;
    View::from(&zoom).set_background_color(theme::palette().toolbar);
    zoom.set_enabled_text_colors(theme::palette().text_muted);
    zoom.set_horizontal_alignment(HorizontalAlignment::CENTER);
    zoom.set_minimum_size(Some(&Size {
        width: 44,
        height: theme::TOOLBAR_BUTTON.height,
    }));
    zoom.set_focusable(0);
    zoom.set_visible(0);
    zoom.set_accessible_name(Some(&CefString::from("Zoomstufe zurücksetzen")));
    panel.add_child_view(Some(&mut View::from(&zoom)));

    // Kompaktes Downloads-Popout: erscheint erst, sobald ein Download laeuft/abgeschlossen ist.
    let downloads = label_button_create(
        Some(&mut ToolbarButton::new(Action::Downloads)),
        Some(&CefString::from("↓")),
    )?;
    View::from(&downloads).set_background_color(theme::palette().toolbar);
    downloads.set_enabled_text_colors(theme::palette().text_muted);
    downloads.set_horizontal_alignment(HorizontalAlignment::CENTER);
    downloads.set_minimum_size(Some(&Size {
        width: 44,
        height: theme::TOOLBAR_BUTTON.height,
    }));
    downloads.set_focusable(0);
    downloads.set_visible(0);
    downloads.set_tooltip_text(Some(&CefString::from("Downloads")));
    downloads.set_accessible_name(Some(&CefString::from("Downloads")));
    panel.add_child_view(Some(&mut View::from(&downloads)));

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
        zoom,
        downloads,
        shield,
        compact: false,
    };
    toolbar.set_layout(false)?;
    Some(toolbar)
}

#[test]
fn download_badge_distinguishes_outcomes() {
    use super::simple_handler::DownloadEntry;
    let mut entry = DownloadEntry {
        id: 1, name: String::new(), full_path: String::new(), percent: 42, received: 0,
        in_progress: false, complete: false, canceled: true,
    };
    let badge = |item: &DownloadEntry| download_badge(std::slice::from_ref(item)).0;
    assert_eq!(badge(&entry), "↓ ×");
    entry.canceled = false;
    assert_eq!(badge(&entry), "↓ !");
    let failed = entry.clone();
    entry.complete = true;
    assert_eq!(badge(&entry), "↓ ✓");
    assert_eq!(download_badge(&[entry.clone(), failed]).0, "↓ !");
    entry.complete = false;
    entry.in_progress = true;
    assert_eq!(badge(&entry), "↓ 42%");
    assert_eq!(download_badge(&[entry.clone(), entry]).0, "↓ 2");
}

fn download_badge(entries: &[super::simple_handler::DownloadEntry]) -> (String, u32) {
    let active_count = entries.iter().filter(|e| e.in_progress).count();
    if active_count > 0 {
        if let Some(first) = entries.iter().find(|e| e.in_progress)
            && first.percent >= 0
            && active_count == 1
        {
            (format!("↓ {}%", first.percent), theme::palette().accent)
        } else {
            (format!("↓ {active_count}"), theme::palette().accent)
        }
    } else if entries.iter().any(|e| !e.complete && !e.canceled) {
        ("↓ !".to_owned(), theme::palette().danger)
    } else if entries.iter().any(|e| e.canceled) {
        ("↓ ×".to_owned(), theme::palette().warning)
    } else {
        ("↓ ✓".to_owned(), theme::palette().success)
    }
}

pub fn refresh_download_badges() {
    let entries = super::simple_handler::download_entries();
    let visible = !entries.is_empty();
    let active_count = entries.iter().filter(|e| e.in_progress).count();
    let (label, color) = download_badge(&entries);
    let completed = entries.iter().filter(|e| e.complete).count();
    let canceled = entries.iter().filter(|e| e.canceled).count();
    let failed = entries.iter().filter(|e| !e.in_progress && !e.complete && !e.canceled).count();
    let summary = CefString::from(format!(
        "Downloads: {active_count} aktiv, {completed} fertig, {canceled} abgebrochen, {failed} fehlgeschlagen"
    ).as_str());
    let buttons: Vec<LabelButton> = WINDOWS.with_borrow(|all| {
        all.values()
            .map(|ui| ui.toolbar.downloads.clone())
            .collect()
    });
    for button in buttons {
        let was_visible = button.is_visible() != 0;
        if visible {
            if CefString::from(&button.text()).to_string() != label {
                button.set_text(Some(&CefString::from(label.as_str())));
            }
            button.set_enabled_text_colors(color);
            button.set_tooltip_text(Some(&summary));
            button.set_accessible_name(Some(&summary));
        }
        if visible != was_visible {
            button.set_visible(visible as i32);
            if let Some(window) = button.window() {
                window.layout();
                sync_overlays();
            }
        }
    }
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
        let tabs_button = ui.toolbar.tabs.clone();
        let tab_count = ui.tabs.len();
        if ui.tabs_menu.is_visible()
            && let Some(window) = tabs_button.window()
        {
            ui.tabs_menu.sync(&window, &tabs_button, tab_count);
        }
    });
    dialogs::on_window_bounds_changed(CURRENT.get());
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
    let Some(tabs_menu) = tabs_menu::TabsMenu::new(window) else {
        return;
    };
    let Some((recovery_bar, recovery_button)) = recovery_bar() else {
        return;
    };
    let Some(find) = find_bar() else {
        return;
    };
    let find_panel = find.panel.clone();
    let Some(tab_search) = tab_search_bar() else {
        return;
    };
    let tab_search_panel = tab_search.panel.clone();
    let Some(status) = status_bubble(window) else {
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
                find,
                tab_search,
                status,
                tabs_menu,
                tabs: vec![Tab {
                    view: view.clone(),
                    title: "Oxyd".into(),
                    url: String::new(),
                    sleeping: false,
                    loading: false,
                    progress: 0,
                    pinned: false,
                    favicon: None,
                    favicon_png: None,
                    icon_request: 0,
                    last_active: std::time::Instant::now(),
                    media_active: false,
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
    window.add_child_view(Some(&mut View::from(&find_panel)));
    window.add_child_view(Some(&mut View::from(&tab_search_panel)));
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
    post_delayed_task(
        ThreadId::UI,
        Some(&mut AutoSleepTick::new(id)),
        AUTO_SLEEP_INTERVAL_MS,
    );
    if !super::session::private() {
        window.set_accelerator(WINDOW, b'N'.into(), 0, 1, 0, 1);
    }
    window.set_accelerator(REOPEN, b'T'.into(), 1, 1, 0, 1);
    window.set_accelerator(TAB_SEARCH, b'A'.into(), 1, 1, 0, 1);
    window.set_accelerator(SLEEP, b'Y'.into(), 1, 1, 0, 1);
    window.set_accelerator(FIND_NEXT, 0x72, 0, 0, 0, 1); // F3
    window.set_accelerator(FIND_PREV, 0x72, 1, 0, 0, 1); // Shift+F3
    window.set_accelerator(ZOOM_IN, 0xBB, 0, 1, 0, 1); // Ctrl+=
    window.set_accelerator(ZOOM_OUT, 0xBD, 0, 1, 0, 1); // Ctrl+-
    window.set_accelerator(ZOOM_RESET, b'0'.into(), 0, 1, 0, 1); // Ctrl+0
    window.set_accelerator(MOVE_LEFT, 0x21, 1, 1, 0, 1);
    window.set_accelerator(MOVE_RIGHT, 0x22, 1, 1, 0, 1);
    window.set_accelerator(PRIVATE, b'N'.into(), 1, 1, 0, 1);
    window.set_accelerator(TOR, b'N'.into(), 1, 0, 1, 1);
    for (id, key) in [
        (PRINT, b'P'),
        (FIND, b'F'),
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
    window.set_accelerator(PREV, 9, 1, 1, 0, 1); // Ctrl+Shift+Tab
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_text_kuerzt_und_trimmt() {
        assert_eq!(status_text("  https://example.com/  "), "https://example.com/");
        assert_eq!(status_text(""), "");
        assert_eq!(status_text("   "), "");
        assert_eq!(status_text(&"b".repeat(400)).chars().count(), 400);
        let shown = status_text(&"a".repeat(500));
        assert_eq!(shown.chars().count(), 398);
        assert!(shown.ends_with('…'));
    }

    #[test]
    fn auto_sleep_protects_active_loading_internal_media_and_recent_tabs() {
        let long = AUTO_SLEEP_AFTER;
        let short = std::time::Duration::from_secs(60);
        assert!(tab_eligible_for_auto_sleep(
            false, false, false, false, false, long
        ));
        assert!(!tab_eligible_for_auto_sleep(
            true, false, false, false, false, long
        ));
        assert!(!tab_eligible_for_auto_sleep(
            false, true, false, false, false, long
        ));
        assert!(!tab_eligible_for_auto_sleep(
            false, false, true, false, false, long
        ));
        assert!(!tab_eligible_for_auto_sleep(
            false, false, false, true, false, long
        ));
        assert!(!tab_eligible_for_auto_sleep(
            false, false, false, false, true, long
        ));
        assert!(!tab_eligible_for_auto_sleep(
            false, false, false, false, false, short
        ));
    }

    #[test]
    fn tageszeit_praeferenz_rundreise_und_namen() {
        assert_eq!(TimeOfDay::parse("auto"), Some(TimeOfDay::Auto));
        assert_eq!(TimeOfDay::parse(" Morgengrauen "), Some(TimeOfDay::Dawn));
        assert_eq!(TimeOfDay::parse("tag"), Some(TimeOfDay::Day));
        assert_eq!(TimeOfDay::parse("Abendrot"), Some(TimeOfDay::Dusk));
        assert_eq!(TimeOfDay::parse("NACHT"), Some(TimeOfDay::Night));
        assert_eq!(TimeOfDay::parse("mittag"), None);
        for tod in [
            TimeOfDay::Auto,
            TimeOfDay::Dawn,
            TimeOfDay::Day,
            TimeOfDay::Dusk,
            TimeOfDay::Night,
        ] {
            let prefs = Preferences {
                cool: true,
                tod,
                ..Default::default()
            };
            let conf = prefs.to_conf();
            let loaded = Preferences::from_conf(&conf);
            assert_eq!(loaded.tod, tod);
            assert!(loaded.cool);
            assert!(!conf.contains("tod=auto"));
        }
        assert_eq!(Preferences::from_conf("blank\ntod=night").tod, TimeOfDay::Night);
        assert_eq!(
            Preferences::from_conf("tod=unbekannt").tod,
            TimeOfDay::Auto
        );
    }

    #[test]
    fn search_engines_round_trip_and_encode_queries() {
        for engine in SearchEngine::ALL {
            assert_eq!(SearchEngine::parse(engine.as_str()), Some(engine));
            assert!(engine.search_url("a b&c").ends_with("a%20b%26c"));
            assert!(!engine.label().is_empty());
        }
        assert_eq!(SearchEngine::parse("ddg"), Some(SearchEngine::DuckDuckGo));
    }

    #[test]
    fn search_engine_menu_commands_cover_every_engine_once() {
        for (index, engine) in SearchEngine::ALL.into_iter().enumerate() {
            assert_eq!(
                search_engine_command(SEARCH_ENGINE_COMMANDS[index]),
                Some(engine)
            );
        }
        assert!(search_engine_command(SEARCH_ENGINE_MENU).is_none());
        assert!(search_engine_command(60).is_none());
        assert!(search_engine_command(80).is_none());
    }

    #[test]
    fn preferences_migrate_legacy_google_flag() {
        assert_eq!(
            Preferences::from_conf("google\n").search,
            SearchEngine::Google
        );
        assert_eq!(
            Preferences::from_conf("search=brave\n").search,
            SearchEngine::Brave
        );
        assert_eq!(
            Preferences::from_conf("search=unbekannt\ngoogle\n").search,
            SearchEngine::Google
        );
        assert_eq!(Preferences::from_conf("").search, SearchEngine::DuckDuckGo);
        assert!(
            Preferences::from_conf("search=startpage\n")
                .to_conf()
                .contains("search=startpage")
        );
    }

    #[test]
    fn resolve_input_uses_selected_search_engine() {
        let old = PREFS.with_borrow(|prefs| *prefs);
        PREFS.with_borrow_mut(|prefs| prefs.search = SearchEngine::Brave);
        assert_eq!(
            resolve_input("rust browser", "oxyd://home"),
            "https://search.brave.com/search?q=rust%20browser"
        );
        PREFS.with_borrow_mut(|prefs| *prefs = old);
    }

    #[test]
    fn window_size_and_zoom_helpers_clamp_cleanly() {
        assert_eq!(clamp_window_size(200, 100), MIN_WINDOW_SIZE);
        assert_eq!(clamp_window_size(99999, 99999), MAX_WINDOW_SIZE);
        assert_eq!(clamp_window_size(1440, 900), (1440, 900));
        assert_eq!(zoom_percent(0.0), 100);
        assert!(zoom_percent(ZOOM_STEP) > 100);
        assert!(zoom_percent(-ZOOM_STEP) < 100);
    }

    #[test]
    fn zoom_map_stores_updates_and_removes_default_level() {
        let mut map = HashMap::new();
        assert!(store_zoom_level(&mut map, "example.org".into(), 0.5));
        assert_eq!(map.get("example.org"), Some(&0.5));
        assert!(!store_zoom_level(&mut map, "example.org".into(), 0.5));
        assert!(store_zoom_level(&mut map, "example.org".into(), 1.0));
        assert_eq!(map.get("example.org"), Some(&1.0));
        assert!(store_zoom_level(&mut map, "example.org".into(), 0.0));
        assert!(!map.contains_key("example.org"));
    }

    #[test]
    fn zoom_map_stays_bounded() {
        let mut map = HashMap::new();
        for i in 0..MAX_ZOOM_HOSTS {
            map.insert(format!("host{i}.test"), 0.5);
        }
        assert!(store_zoom_level(&mut map, "new.test".into(), 1.0));
        assert_eq!(map.len(), MAX_ZOOM_HOSTS);
        assert_eq!(map.get("new.test"), Some(&1.0));
    }
}
