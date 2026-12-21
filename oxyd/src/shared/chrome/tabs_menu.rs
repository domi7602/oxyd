//! Ein kompakter Tab-Umschalter als internes CEF-Overlay.
//!
//! Das native CEF-Menü kann keine Favicons oder eigenen Zustands-Badges
//! darstellen. Deshalb nutzt dieses Popover dieselbe HTML-/Action-Brücke wie
//! Tab-Leiste und Lesezeichen. Das Suchfeld ist ein natives Textfield, weil
//! CEF einem HTML-Overlay sonst keinen systemweiten Tastaturfokus gibt.
use super::theme;
use super::{PREFS, UI, active, command, is_home, switch, tab_position};
use crate::shared::adblock;
use cef::*;
use serde_json::{Value, json};
use std::collections::HashMap;

const MENU_WIDTH: i32 = 420;
const MENU_MAX_HEIGHT: i32 = 560;
const MENU_MIN_HEIGHT: i32 = 180;
const MENU_ROW_HEIGHT: i32 = 58;
const MENU_CHROME_HEIGHT: i32 = 116;

thread_local! {
    static MENU: String = super::super::html_data_url(
        &theme::chrome_html(include_str!("../../../resources/tabs-menu.html"))
    );
}

pub(super) struct TabsMenu {
    view: BrowserView,
    input: Textfield,
    backdrop_button: LabelButton,
    overlay: Option<OverlayController>,
    input_overlay: Option<OverlayController>,
    backdrop: Option<OverlayController>,
    visible: bool,
}

impl TabsMenu {
    pub(super) fn new(window: &Window) -> Option<Self> {
        let mut client = TabsMenuClient::new(window.id());
        let mut delegate = TabsMenuView::new();
        let settings = BrowserSettings {
            background_color: theme::palette().surface,
            ..Default::default()
        };
        let view = browser_view_create(
            Some(&mut client),
            Some(&MENU.with(|url| CefString::from(url.as_str()))),
            Some(&settings),
            None,
            None,
            Some(&mut delegate),
        )?;
        view.set_prefer_accelerators(0);
        view.set_visible(1);

        let mut input_delegate = TabsMenuInput::new(window.id());
        let input = textfield_create(Some(&mut input_delegate))?;
        input.set_placeholder_text(Some(&CefString::from("Tabs filtern …")));
        input.set_accessible_name(Some(&CefString::from("Tabs filtern")));
        View::from(&input).set_background_color(theme::palette().surface);

        let mut backdrop_delegate = TabsMenuBackdrop::new(window.id());
        let backdrop_button =
            label_button_create(Some(&mut backdrop_delegate), Some(&CefString::from("")))?;
        backdrop_button.set_focusable(0);
        backdrop_button.set_ink_drop_enabled(0);
        backdrop_button.set_accessible_name(Some(&CefString::from("Tabs-Menü schließen")));
        View::from(&backdrop_button).set_background_color(0x0000_0000);

        Some(Self {
            view,
            input,
            backdrop_button,
            overlay: None,
            input_overlay: None,
            backdrop: None,
            visible: false,
        })
    }

    pub(super) fn is_visible(&self) -> bool {
        self.visible
    }

    pub(super) fn show(
        &mut self,
        window: &Window,
        button: &LabelButton,
        tab_count: usize,
        state: &Value,
    ) {
        // CEF zeichnet zuerst hinzugefügte Overlays zuoberst. Deshalb:
        // Eingabe -> HTML-Popover -> transparenter Backdrop.
        if self.input_overlay.is_none() {
            let mut input_view = View::from(&self.input);
            let Some(overlay) =
                window.add_overlay_view(Some(&mut input_view), DockingMode::CUSTOM, 1)
            else {
                return;
            };
            overlay.set_visible(0);
            self.input_overlay = Some(overlay);
        }
        if self.overlay.is_none() {
            let mut menu_view = View::from(&self.view);
            let Some(overlay) =
                window.add_overlay_view(Some(&mut menu_view), DockingMode::CUSTOM, 0)
            else {
                return;
            };
            overlay.set_visible(0);
            self.overlay = Some(overlay);
        }
        if self.backdrop.is_none() {
            let mut backdrop_view = View::from(&self.backdrop_button);
            let Some(overlay) =
                window.add_overlay_view(Some(&mut backdrop_view), DockingMode::CUSTOM, 0)
            else {
                return;
            };
            overlay.set_visible(0);
            self.backdrop = Some(overlay);
        }
        self.visible = true;
        self.input.set_text(Some(&CefString::from("")));
        self.sync(window, button, tab_count);
        self.render(state);
        render_query(&self.view, "");
    }

    pub(super) fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        for overlay in [
            self.input_overlay.take(),
            self.overlay.take(),
            self.backdrop.take(),
        ]
        .into_iter()
        .flatten()
        {
            overlay.set_visible(0);
            overlay.destroy();
        }
    }

    pub(super) fn sync(&mut self, window: &Window, button: &LabelButton, tab_count: usize) {
        if !self.visible {
            return;
        }
        let (Some(overlay), Some(input_overlay), Some(backdrop)) =
            (&self.overlay, &self.input_overlay, &self.backdrop)
        else {
            return;
        };
        let client = window.client_area_bounds_in_screen();
        if client.width <= 0 || client.height <= 0 {
            return;
        }
        backdrop.set_bounds(Some(&Rect {
            x: 0,
            y: 0,
            width: client.width,
            height: client.height,
        }));
        backdrop.set_visible(1);

        let screen = button.bounds_in_screen();
        if screen.width <= 0 || screen.height <= 0 {
            return;
        }
        let width = MENU_WIDTH.min(client.width - 2 * theme::SPACE_MD).max(1);
        let desired = (MENU_CHROME_HEIGHT + tab_count as i32 * MENU_ROW_HEIGHT)
            .clamp(MENU_MIN_HEIGHT, MENU_MAX_HEIGHT);
        let height = desired.min(client.height - 2 * theme::SPACE_MD).max(1);
        let anchor_right = screen.x + screen.width - client.x;
        let anchor_top = screen.y - client.y;
        let anchor_bottom = screen.y + screen.height - client.y;
        let x = (anchor_right - width).clamp(
            theme::SPACE_MD,
            (client.width - width - theme::SPACE_MD).max(theme::SPACE_MD),
        );
        let mut y = anchor_bottom + theme::SPACE_SM;
        if y + height > client.height - theme::SPACE_MD {
            y = anchor_top - height - theme::SPACE_SM;
        }
        y = y.clamp(
            theme::SPACE_MD,
            (client.height - height - theme::SPACE_MD).max(theme::SPACE_MD),
        );
        overlay.set_bounds(Some(&Rect {
            x,
            y,
            width,
            height,
        }));
        overlay.set_visible(1);
        input_overlay.set_bounds(Some(&Rect {
            x: x + 40,
            y: y + 8,
            width: (width - 52).max(1),
            height: 30,
        }));
        input_overlay.set_visible(1);
    }

    fn render(&self, state: &Value) {
        let Some(frame) = self.view.browser().and_then(|browser| browser.main_frame()) else {
            return;
        };
        let script = format!("window.renderTabsMenu?.({})", json!(state));
        frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
    }
}

pub(super) fn toggle(button: &LabelButton) {
    let Some((window, tab_count, state, visible)) = UI.with_borrow(|ui| {
        let ui = ui?;
        let window = button.window()?;
        Some((
            window,
            ui.tabs.len(),
            snapshot(ui),
            ui.tabs_menu.is_visible(),
        ))
    }) else {
        return;
    };
    if visible {
        hide();
    } else {
        UI.with_borrow_mut(|ui| {
            if let Some(ui) = ui {
                ui.tabs_menu.show(&window, button, tab_count, &state);
            }
        });
        window.layout();
        focus_open_menu();
    }
}

pub(super) fn hide() {
    let was_visible = UI.with_borrow_mut(|ui| {
        let ui = ui?;
        let visible = ui.tabs_menu.is_visible();
        ui.tabs_menu.hide();
        Some(visible)
    });
    if was_visible.unwrap_or(false)
        && let Some(view) = active()
    {
        view.request_focus();
    }
}

pub(super) fn refresh() {
    let Some((view, state)) = UI.with_borrow(|ui| {
        let ui = ui?;
        if !ui.tabs_menu.is_visible() {
            return None;
        }
        Some((ui.tabs_menu.view.clone(), snapshot(ui)))
    }) else {
        return;
    };
    let Some(frame) = view.browser().and_then(|browser| browser.main_frame()) else {
        return;
    };
    let script = format!("window.renderTabsMenu?.({})", json!(state));
    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
}

fn menu_url(tab_url: &str, internal: bool) -> String {
    let display = super::pages::address(tab_url);
    let display = display.as_ref();
    let scheme = tab_url.split_once(':').map(|(scheme, _)| scheme);
    if !matches!(scheme, Some("http" | "https" | "file")) && !internal {
        return String::new();
    }
    let mut short: String = display.chars().take(160).collect();
    if display.chars().count() > 160 {
        short.push('…');
    }
    short
}

fn snapshot(ui: &super::Ui) -> Value {
    let tabs = ui
        .tabs
        .iter()
        .enumerate()
        .filter_map(|(index, tab)| {
            let browser = tab.view.browser()?;
            let home = is_home(&tab.url);
            let internal = super::pages::identify(&tab.url).is_some();
            let raw_title = if home {
                "Neuer Tab"
            } else {
                tab.title.strip_suffix(" — Oxyd").unwrap_or(&tab.title)
            };
            let url = if home {
                String::new()
            } else {
                menu_url(&tab.url, internal)
            };
            let host = adblock::host_of(&tab.url).unwrap_or_default();
            let preview = if home {
                "Oxyd-Startseite".to_owned()
            } else if url.is_empty() {
                "Interne Seite".to_owned()
            } else {
                let display = url
                    .strip_prefix("https://")
                    .or_else(|| url.strip_prefix("http://"))
                    .unwrap_or(&url)
                    .trim_end_matches('/');
                let mut short: String = display.chars().take(110).collect();
                if display.chars().count() > 110 {
                    short.push('…');
                }
                if short.is_empty() {
                    host.clone()
                } else {
                    short
                }
            };
            let title = if raw_title.trim().is_empty() {
                preview.clone()
            } else {
                raw_title.chars().take(120).collect()
            };
            let muted = browser
                .host()
                .is_some_and(|host| host.is_audio_muted() != 0);
            Some(json!({
                "id": browser.identifier(),
                "title": title,
                "url": url,
                "preview": preview,
                "icon": tab.favicon,
                "active": index == ui.current,
                "loading": tab.loading,
                "sleeping": tab.sleeping,
                "pinned": tab.pinned,
                "muted": muted,
                "home": internal,
            }))
        })
        .collect::<Vec<_>>();
    let current_muted = ui
        .tabs
        .get(ui.current)
        .and_then(|tab| tab.view.browser())
        .and_then(|browser| browser.host())
        .is_some_and(|host| host.is_audio_muted() != 0);
    let can_sleep = ui.tabs.iter().enumerate().any(|(index, tab)| {
        index != ui.current
            && !tab.sleeping
            && !tab.media_active
            && super::pages::identify(&tab.url).is_none()
            && tab
                .view
                .browser()
                .is_some_and(|browser| browser.is_loading() == 0)
    });
    json!({
        "tabs": tabs,
        "canReopen": !ui.closed.is_empty() || super::recovery::count() > 0,
        "canSleep": can_sleep,
        "currentMuted": current_muted,
        "cool": PREFS.with_borrow(|prefs| prefs.cool),
    })
}

#[derive(Clone, Debug)]
enum Action {
    Switch(i32),
    New,
    Duplicate,
    Mute,
    Close,
    Reopen,
    Sleep,
    Hide,
}

fn parse_action(raw: &str) -> Option<Action> {
    let rest = raw.strip_prefix("oxyd-tabs-menu:")?;
    let (name, query) = rest.split_once('?').unwrap_or((rest, ""));
    let params: HashMap<String, String> = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    match name {
        "switch" => params
            .get("id")
            .and_then(|value| value.parse().ok())
            .map(Action::Switch),
        "new" => Some(Action::New),
        "duplicate" => Some(Action::Duplicate),
        "mute" => Some(Action::Mute),
        "close" => Some(Action::Close),
        "reopen" => Some(Action::Reopen),
        "sleep" => Some(Action::Sleep),
        "hide" => Some(Action::Hide),
        _ => None,
    }
}

fn handle_action(action: Action) {
    match action {
        Action::Switch(id) => {
            hide();
            if let Some((index, _, _)) = tab_position(id) {
                switch(index);
            }
        }
        Action::New => {
            hide();
            command(super::NEW);
        }
        Action::Duplicate => {
            hide();
            command(super::DUPLICATE_TAB);
        }
        Action::Mute => {
            hide();
            command(super::MUTE_TAB);
        }
        Action::Close => {
            hide();
            command(super::CLOSE);
        }
        Action::Reopen => {
            hide();
            command(super::REOPEN);
        }
        Action::Sleep => {
            hide();
            command(super::SLEEP);
        }
        Action::Hide => hide(),
    }
}

fn menu_view() -> Option<BrowserView> {
    UI.with_borrow(|ui| ui.map(|ui| ui.tabs_menu.view.clone()))
}

fn render_query(view: &BrowserView, query: &str) {
    let Some(frame) = view.browser().and_then(|browser| browser.main_frame()) else {
        return;
    };
    let script = format!(
        "window.setTabsMenuQuery?.({})",
        serde_json::to_string(query).unwrap_or_default()
    );
    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
}

fn update_query(window_id: i32, query: &str) {
    super::in_window(window_id, || {
        if let Some(view) = menu_view() {
            render_query(&view, query);
        }
    });
}

fn move_selection(window_id: i32, delta: i32) {
    super::in_window(window_id, || {
        let Some(view) = menu_view() else { return };
        let Some(frame) = view.browser().and_then(|browser| browser.main_frame()) else {
            return;
        };
        let script = format!("window.moveTabsMenuSelection?.({delta})");
        frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
    });
}

fn activate_selected(window_id: i32) {
    super::in_window(window_id, || {
        let Some(view) = menu_view() else { return };
        let Some(frame) = view.browser().and_then(|browser| browser.main_frame()) else {
            return;
        };
        frame.execute_java_script(
            Some(&CefString::from("window.activateSelectedTabsMenu?.()")),
            None,
            0,
        );
    });
}

fn focus_open_menu() {
    let Some(input) = UI.with_borrow(|ui| {
        let ui = ui?;
        ui.tabs_menu
            .is_visible()
            .then(|| ui.tabs_menu.input.clone())
    }) else {
        return;
    };
    input.request_focus();
    let mut task = FocusTabsMenu::new(input);
    post_delayed_task(ThreadId::UI, Some(&mut task), 60);
}

wrap_task! {
    struct FocusTabsMenu { input: Textfield, }
    impl Task {
        fn execute(&self) {
            if UI.with_borrow(|ui| ui.is_some_and(|ui| ui.tabs_menu.is_visible())) {
                self.input.request_focus();
            }
        }
    }
}

wrap_textfield_delegate! {
    struct TabsMenuInput { window_id: i32, }
    impl ViewDelegate {}
    impl TextfieldDelegate {
        fn on_after_user_action(&self, textfield: Option<&mut Textfield>) {
            let Some(textfield) = textfield else { return };
            let query = CefString::from(&textfield.text()).to_string();
            update_query(self.window_id, &query);
        }
        fn on_key_event(&self, _textfield: Option<&mut Textfield>, event: Option<&KeyEvent>) -> i32 {
            let Some(event) = event else { return 0 };
            if event.type_ != KeyEventType::RAWKEYDOWN && event.type_ != KeyEventType::KEYDOWN {
                return 0;
            }
            match event.windows_key_code {
                27 => {
                    super::in_window(self.window_id, hide);
                    1
                }
                13 => {
                    activate_selected(self.window_id);
                    1
                }
                38 => {
                    move_selection(self.window_id, -1);
                    1
                }
                40 => {
                    move_selection(self.window_id, 1);
                    1
                }
                _ => 0,
            }
        }
    }
}

wrap_task! {
    struct TabsMenuActionTask { window_id: i32, action: Action, }
    impl Task {
        fn execute(&self) {
            super::in_window(self.window_id, || handle_action(self.action.clone()));
        }
    }
}

wrap_button_delegate! {
    struct TabsMenuBackdrop { window_id: i32, }
    impl ViewDelegate {}
    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {
            super::in_window(self.window_id, hide);
        }
    }
}

wrap_request_handler! {
    struct TabsMenuRequestHandler { window_id: i32, }
    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _gesture: i32,
            _redirect: i32,
        ) -> i32 {
            if frame.is_none_or(|frame| frame.is_main() == 0) {
                return 1;
            }
            let Some(request) = request else { return 1 };
            let url = CefString::from(&request.url()).to_string();
            if MENU.with(|menu| *menu == url) {
                return 0;
            }
            if let Some(action) = parse_action(&url) {
                let mut task = TabsMenuActionTask::new(self.window_id, action);
                post_task(ThreadId::UI, Some(&mut task));
            }
            1
        }
    }
}

wrap_load_handler! {
    struct TabsMenuLoad { window_id: i32, }
    impl LoadHandler {
        fn on_load_end(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _status: i32) {
            let Some(frame) = frame else { return };
            let url = CefString::from(&frame.url()).to_string();
            super::in_window(self.window_id, || {
                if MENU.with(|menu| *menu == url) {
                    refresh();
                    focus_open_menu();
                }
            });
        }
    }
}

wrap_context_menu_handler! {
    struct TabsMenuContextMenu {}
    impl ContextMenuHandler {
        fn on_before_context_menu(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>, model: Option<&mut MenuModel>) {
            if let Some(model) = model {
                model.clear();
            }
        }
        fn run_context_menu(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>, _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>) -> i32 {
            if let Some(callback) = callback {
                callback.cancel();
            }
            1
        }
    }
}

wrap_client! {
    struct TabsMenuClient { window_id: i32, }
    impl Client {
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(TabsMenuRequestHandler::new(self.window_id))
        }
        fn load_handler(&self) -> Option<LoadHandler> {
            Some(TabsMenuLoad::new(self.window_id))
        }
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(TabsMenuContextMenu::new())
        }
    }
}

wrap_browser_view_delegate! {
    struct TabsMenuView {}
    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: MENU_WIDTH, height: MENU_MAX_HEIGHT }
        }
    }
    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle { RuntimeStyle::ALLOY }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_urls_are_bounded_and_non_hierarchical_urls_are_hidden() {
        assert_eq!(menu_url("data:text/html,<h1>privat</h1>", false), "");
        assert_eq!(menu_url("about:blank", false), "");
        assert_eq!(menu_url("oxyd://settings", true), "oxyd://settings");
        let long = format!("https://example.com/{}", "a".repeat(500));
        let bounded = menu_url(&long, false);
        assert_eq!(bounded.chars().count(), 161);
        assert!(bounded.ends_with('…'));
    }

    #[test]
    fn actions_are_parsed_without_accepting_unknown_urls() {
        assert!(matches!(
            parse_action("oxyd-tabs-menu:switch?id=42"),
            Some(Action::Switch(42))
        ));
        assert!(matches!(
            parse_action("oxyd-tabs-menu:new"),
            Some(Action::New)
        ));
        assert!(matches!(
            parse_action("oxyd-tabs-menu:hide"),
            Some(Action::Hide)
        ));
        assert!(parse_action("oxyd-tabs-menu:switch").is_none());
        assert!(parse_action("https://example.com/oxyd-tabs-menu:new").is_none());
    }
}
