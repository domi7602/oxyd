use cef::wrapper::message_router::MessageRouterRendererSideHandlerCallbacks;
use cef::*;
use std::cell::RefCell;
use std::sync::Arc;

use super::simple_handler::*;

fn startup_state(requested: &str, maximized: bool) -> ShowState {
    match requested {
        "minimized" => ShowState::MINIMIZED,
        "maximized" => ShowState::MAXIMIZED,
        "hidden" => ShowState::HIDDEN,
        "normal" => ShowState::NORMAL,
        _ if maximized => ShowState::MAXIMIZED,
        _ => ShowState::NORMAL,
    }
}

fn collect_startup_urls(
    explicit: String,
    arguments: impl IntoIterator<Item = String>,
) -> Vec<String> {
    let mut urls = Vec::new();
    if !explicit.is_empty() {
        urls.push(explicit);
    }
    for argument in arguments {
        if argument.starts_with('-') {
            continue;
        }
        if let Some(url) = super::positional_url(&argument)
            && !urls.contains(&url)
        {
            urls.push(url);
        }
    }
    urls
}

thread_local! {
    static RESTORING_WINDOW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static STARTING: RefCell<std::collections::HashMap<i32, Window>> = RefCell::default();
}

// Nur die lokale Startseite abwarten, nie eine Website oder einen Unterframe.
wrap_task! {
    struct RevealHome { browser_id: i32, }
    impl Task {
        fn execute(&self) {
            reveal_home(self.browser_id);
        }
    }
}

fn reveal_home(id: i32) {
    let window = STARTING.with_borrow_mut(|pending| pending.remove(&id));
    if let Some(window) = window {
        window.layout();
        window.show();
        super::chrome::in_window(window.id(), super::chrome::sync_overlays);
    }
}

pub(super) fn home_ready(id: i32, frame: &Frame) {
    if STARTING.with_borrow(|pending| pending.contains_key(&id))
        && super::chrome::is_home(&CefString::from(&frame.url()).to_string())
        && post_task(ThreadId::UI, Some(&mut RevealHome::new(id))) == 0
    {
        reveal_home(id);
    }
}

wrap_window_delegate! {
    struct SimpleWindowDelegate {
        browser_view: RefCell<Option<BrowserView>>,
        runtime_style: RuntimeStyle,
        initial_show_state: ShowState,
        // Only the main window gets a toolbar and tabs.
        start_url: Option<String>,
        additional_urls: Vec<String>,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            let (width, height) = super::chrome::load_window_size();
            Size { width, height }
        }
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if self.start_url.is_some()
                && let Some(view) = view
            {
                view.set_background_color(super::theme::palette().window);
            }
        }
    }

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let browser_view = self.browser_view.borrow().clone();
            let (Some(window), Some(browser_view)) = (window, browser_view.as_ref()) else {
                return;
            };

            if let Some(start_url) = &self.start_url {
                // Eigene UI: Toolbar oben, BrowserView darunter.
                super::chrome::build_ui(window, browser_view, start_url);
                super::chrome::apply_theme(window);
                window.theme_changed();
                self.browser_view.take();
                for url in &self.additional_urls {
                    super::chrome::new_tab(url);
                }
            } else {
                let mut view = View::from(browser_view);
                window.add_child_view(Some(&mut view));
            }

            if self.initial_show_state != ShowState::HIDDEN {
                let state = if self.start_url.is_some() {
                    Some(super::chrome::load_window_state())
                } else {
                    None
                };
                RESTORING_WINDOW.set(true);
                if let Some(st) = state
                    && !st.maximized
                    && let (Some(x), Some(y)) = (st.x, st.y)
                {
                    window.set_bounds(Some(&Rect {
                        x,
                        y,
                        width: st.width,
                        height: st.height,
                    }));
                }
                if self.initial_show_state != ShowState::MINIMIZED
                    && self.additional_urls.is_empty()
                    && self.start_url.as_deref().is_some_and(super::chrome::is_home)
                    && let Some(browser) = browser_view.browser()
                {
                    let id = browser.identifier();
                    STARTING.with_borrow_mut(|pending| pending.insert(id, window.clone()));
                    // Notausgang, wenn der Renderer keinen Ladeabschluss meldet.
                    if post_delayed_task(ThreadId::UI, Some(&mut RevealHome::new(id)), 2000) == 0 {
                        reveal_home(id);
                    }
                } else {
                    window.show();
                }
                RESTORING_WINDOW.set(false);
                super::chrome::sync_overlays();
            }
            super::icons::set_window_icons(window);
        }

        fn on_theme_colors_changed(&self, window: Option<&mut Window>, _chrome_theme: i32) {
            if self.start_url.is_some() && let Some(window) = window {
                super::chrome::apply_theme(window);
            }
        }

        fn on_window_activation_changed(&self, window: Option<&mut Window>, active: i32) {
            if self.start_url.is_some() && active != 0
                && let Some(w) = window { super::chrome::activate(w); }
        }

        fn on_window_bounds_changed(&self, window: Option<&mut Window>, _new_bounds: Option<&Rect>) {
            if self.start_url.is_none() {
                return;
            }
            if let Some(window) = window {
                let id = window.id();
                if !RESTORING_WINDOW.get() {
                    let bounds = window.bounds();
                    let maximized = window.is_maximized() != 0;
                    super::chrome::save_window_state(&bounds, maximized);
                }
                let size = window.size();
                super::chrome::in_window(id, || {
                    super::chrome::fit_toolbar(size.width);
                    window.layout();
                    super::chrome::sync_overlays();
                });
            }
        }

        fn on_accelerator(&self, window: Option<&mut Window>, command_id: i32) -> i32 {
            if let Some(w) = window { super::chrome::activate(w); }
            super::chrome::command(command_id);
            1
        }

        fn on_window_destroyed(&self, window: Option<&mut Window>) {
            if self.start_url.is_some()
                && let Some(w) = window {
                    STARTING.with_borrow_mut(|pending| pending.retain(|_, win| win.id() != w.id()));
                    super::chrome::clear(w.id());
                }
            let mut browser_view = self.browser_view.borrow_mut();
            *browser_view = None;
        }

        // cef-rs defaults these callbacks to 0, unlike the C++ delegate.
        fn can_resize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_maximize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_minimize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_close(&self, window: Option<&mut Window>) -> i32 {
            if self.start_url.is_some() {
                return window.map_or(1, |w|super::chrome::in_window(w.id(),super::chrome::can_close));
            }
            let browser_view = self.browser_view.borrow();
            let Some(browser) = browser_view.as_ref().and_then(|view| view.browser()) else {
                return 1;
            };
            browser.host().map_or(1, |host| host.try_close_browser())
        }

        fn initial_show_state(&self, _window: Option<&mut Window>) -> ShowState {
            self.initial_show_state
        }

        fn window_runtime_style(&self) -> RuntimeStyle {
            self.runtime_style
        }
    }
}

wrap_browser_view_delegate! {
    pub struct SimpleBrowserViewDelegate {
        runtime_style: RuntimeStyle,
    }

    impl ViewDelegate {}

    impl BrowserViewDelegate {
        fn delegate_for_popup_browser_view(
            &self,
            _browser_view: Option<&mut BrowserView>,
            _settings: Option<&BrowserSettings>,
            _client: Option<&mut Client>,
            is_devtools: i32,
        ) -> Option<BrowserViewDelegate> {
            let style = if is_devtools != 0 {
                RuntimeStyle::ALLOY
            } else {
                self.runtime_style
            };
            Some(SimpleBrowserViewDelegate::new(style))
        }

        fn on_popup_browser_view_created(
            &self,
            _browser_view: Option<&mut BrowserView>,
            popup_browser_view: Option<&mut BrowserView>,
            is_devtools: i32,
        ) -> i32 {
            if is_devtools == 0 && self.runtime_style == RuntimeStyle::ALLOY {
                if let Some(w)=_browser_view.and_then(|v|v.window()){super::chrome::activate(&w);}
                if let Some(view) = popup_browser_view.as_deref()
                    && super::chrome::attach_tab(view) {
                        return 1;
                    }
            }
            // DevTools and Chrome-style windows need a separate host.
            let runtime_style = if is_devtools != 0 {
                RuntimeStyle::ALLOY
            } else {
                self.runtime_style
            };
            let mut window_delegate = SimpleWindowDelegate::new(
                RefCell::new(popup_browser_view.cloned()),
                runtime_style,
                ShowState::NORMAL,
                None,
                Vec::new(),
            );
            window_create_top_level(Some(&mut window_delegate));

            // We created the Window.
            1
        }

        fn browser_runtime_style(&self) -> RuntimeStyle {
            self.runtime_style
        }
    }
}

wrap_app! {
    pub struct SimpleApp;

    impl App {
        fn on_before_command_line_processing(
            &self,
            process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            // Agent-Steuerleitung: nur im Browser-Prozess (process_type ist dort
            // None, sonst z.B. "renderer"/"gpu-process"). Sonst loggt jeder
            // Child-Prozess mit und die Flags landen unnoetig in dessen Cmdline.
            if process_type.is_some() {
                return;
            }
            let Some(cl) = command_line else {
                return;
            };

            super::session::configure(cl);
            // Headless nutzt Ozones headless-Plattformmodul, damit CEF kein
            // Desktop-Fenster sucht (auch fuer windowless Browser).
            if super::headless_requested(cl) {
                cl.append_switch_with_value(
                    Some(&CefString::from("ozone-platform")), Some(&CefString::from("headless")),
                );
            }

            super::cdp::configure(cl);
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(SimpleBrowserProcessHandler::new(RefCell::new(None)))
        }

        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(SimpleRenderProcessHandler::new(
                super::chrome::editor::renderer_router(),
            ))
        }
    }
}

// JavaScript `window.print()` laeuft in CEF-Alloy unter Windows nicht ueber einen
// abbrechbaren PrintHandler und laesst die Seite ohne Dialog einfrieren. Diesen
// synchronen Hook in on_context_created (Renderer-Thread, beim Erstellen der
// V8-Umgebung VOR jedem Seitenskript) nutzen wir, um `window.print` in jedem
// Frame-Kontext (Hauptframe und iframes, auch about:blank) durch den lokalen
// PDF-Shim zu ersetzen – ohne Ladezeit-Race wie bei execute_java_script in
// on_load_start. Nur die Hauptwelt des Frames, keine isolierten Extension-Welten.
fn install_print_shim(frame: Option<&Frame>, context: Option<&V8Context>) {
    let (Some(frame), Some(context)) = (frame, context) else {
        return;
    };
    if context.is_valid() == 0 {
        return;
    }
    let is_main_world = frame
        .v8_context()
        .is_some_and(|mut main| context.is_same(Some(&mut main)) != 0);
    if !is_main_world {
        return;
    }
    let url = CefString::from(&frame.url()).to_string();
    if url.starts_with("chrome-extension://") || url.starts_with("chrome://") {
        return;
    }
    let js = super::win_dialogs::print_shim_script();
    let code = CefString::from(js.as_str());
    let script_url = CefString::from("oxyd-print-shim.js");
    let mut retval = None;
    let mut exc = None;
    context.eval(
        Some(&code),
        Some(&script_url),
        0,
        Some(&mut retval),
        Some(&mut exc),
    );
}

wrap_render_process_handler! {
    struct SimpleRenderProcessHandler {
        router: Arc<cef::wrapper::message_router::RendererSideRouter>,
    }
    impl RenderProcessHandler {
        fn on_context_created(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            context: Option<&mut V8Context>,
        ) {
            install_print_shim(frame.as_deref(), context.as_deref());
            self.router
                .on_context_created(browser.cloned(), frame.cloned(), context.cloned());
        }
        fn on_context_released(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            context: Option<&mut V8Context>,
        ) {
            self.router
                .on_context_released(browser.cloned(), frame.cloned(), context.cloned());
        }
        fn on_process_message_received(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            self.router.on_process_message_received(
                browser.cloned(),
                frame.cloned(),
                Some(source_process),
                message.cloned(),
            )
                .into()
        }
    }
}

wrap_browser_process_handler! {
    struct SimpleBrowserProcessHandler {
        client: RefCell<Option<Client>>,
    }

    impl BrowserProcessHandler {
        fn on_before_child_process_launch(&self, command_line: Option<&mut CommandLine>) {
            // Gibt das prozessuebergreifende Druck-Shim-Token an Renderer-Kinder weiter,
            // damit deren `window.print()`-Shim und der Browser-IO-Thread denselben
            // Token pruefen (prozesslokale OnceLock-Werte waeren verschieden!).
            if let Some(cl) = command_line {
                let key = CefString::from("oxyd-print-token");
                let val = CefString::from(super::win_dialogs::browser_print_token());
                cl.append_switch_with_value(Some(&key), Some(&val));
            }
        }

        fn on_already_running_app_relaunch(
            &self,
            command_line: Option<&mut CommandLine>,
            _current_directory: Option<&CefString>,
        ) -> i32 {
            let urls = command_line
                .map(|command_line| {
                    let mut arguments = CefStringList::new();
                    command_line.arguments(Some(&mut arguments));
                    arguments
                        .into_iter()
                        .filter_map(|argument| super::positional_url(&argument))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            super::chrome::handle_relaunch(urls);
            // Auch ohne registriertes Oxyd-Fenster (z. B. Headless) schlucken
            // wir den Relaunch, damit CEF niemals sein Chromium-Fenster öffnet.
            1
        }

        fn on_context_initialized(&self) {
            debug_assert_ne!(currently_on(ThreadId::UI), 0);

            super::adblock::start();

            if super::session::tor() && !super::session::restrict_webrtc() {
                eprintln!("Tor: WebRTC konnte nicht eingeschränkt werden.");
                std::process::exit(1);
            }
            // A Views window hosts multiple Alloy tabs.
            let command_line = command_line_get_global().expect("Failed to get command line");
            let headless = super::headless_requested(&command_line);
            let use_views = command_line.has_switch(Some(&CefString::from("use-native"))) == 0;
            let use_alloy_style = headless || use_views
                || command_line.has_switch(Some(&CefString::from("use-alloy-style"))) != 0;
            let runtime_style = if use_alloy_style {
                RuntimeStyle::ALLOY
            } else {
                RuntimeStyle::DEFAULT
            };

            {
                // SimpleHandler implements browser-level callbacks.
                let mut client = self.client.borrow_mut();
                *client = Some(SimpleHandlerClient::new(SimpleHandler::new(
                    use_alloy_style,
                )));
            }
            // Strg+Mausrad-Zoom wird von Chromium ohne CEF-Callback veraendert;
            // der Poll haelt den Prozent-Badge dazu aktuell.
            super::chrome::start_zoom_poll();

            // Specify CEF browser settings here.
            let settings = BrowserSettings {
                windowless_frame_rate: if headless { 30 } else { 0 },
                // Windowless CEF would otherwise enable transparent painting.
                background_color: if headless { 0xffff_ffff } else { 0 },
                ..Default::default()
            };

            // --url bleibt kompatibel. Desktop-Launcher uebergeben ihre URIs
            // dagegen positional; jede weitere URL wird ein eigener Tab.
            let explicit = CefString::from(
                &command_line.switch_value(Some(&CefString::from("url"))),
            )
            .to_string();
            let arguments = std::env::args_os()
                .skip(1)
                .filter_map(|argument| argument.into_string().ok());
            let mut urls = collect_startup_urls(explicit, arguments);
            if urls.is_empty() {
                urls.push(super::chrome::home_url());
            }
            let start_url = urls.remove(0);
            let additional_urls = urls;

            // Windowless (OSR): kein Fenster, Rendering ueber den RenderHandler.
            // Der laeuft ohne WM und kann weder docken noch Fokus stehlen.
            if headless {
                let window_info = WindowInfo {
                    windowless_rendering_enabled: 1,
                    runtime_style: RuntimeStyle::ALLOY,
                    ..Default::default()
                };
                let mut client = self.default_client();
                for url in std::iter::once(&start_url).chain(additional_urls.iter()) {
                    browser_host_create_browser(
                        Some(&window_info),
                        client.as_mut(),
                        Some(&CefString::from(url.as_str())),
                        Some(&settings),
                        None,
                        None,
                    );
                }
                if let Some(client) = self.default_client() {
                    super::control::start(client);
                }
            } else if use_views {
                // Create the BrowserView.
                let url = CefString::from(start_url.as_str());
                let mut client = self.default_client();
                let mut delegate = SimpleBrowserViewDelegate::new(RuntimeStyle::ALLOY);
                let browser_view = browser_view_create(
                    client.as_mut(),
                    Some(&url),
                    Some(&settings),
                    None,
                    None,
                    Some(&mut delegate),
                );
                // Optionally configure the initial show state.
                let initial_show_state = CefString::from(
                    &command_line.switch_value(Some(&CefString::from("initial-show-state"))),
                )
                .to_string();
                let initial_show_state = startup_state(
                    &initial_show_state,
                    super::chrome::load_window_state().maximized,
                );

                // Create the Window. It will show itself after creation.
                let mut delegate = SimpleWindowDelegate::new(
                    RefCell::new(browser_view),
                    RuntimeStyle::ALLOY,
                    initial_show_state,
                    Some(start_url),
                    additional_urls,
                );
                window_create_top_level(Some(&mut delegate));
            } else {
                // Information used when creating the native window.
                let window_info = WindowInfo {
                    runtime_style,
                    ..Default::default()
                };

                let window_info = window_info.set_as_popup(Default::default(), "cefsimple");

                let mut client = self.default_client();
                for url in std::iter::once(&start_url).chain(additional_urls.iter()) {
                    browser_host_create_browser(
                        Some(&window_info),
                        client.as_mut(),
                        Some(&CefString::from(url.as_str())),
                        Some(&settings),
                        None,
                        None,
                    );
                }
            }
        }

        fn default_client(&self) -> Option<Client> {
            self.client.borrow().clone()
        }
    }
}

// Built-in managers require a Chrome-style browser and the originating context.
pub fn manager(host: &BrowserHost, url: &str) {
    let mut delegate = SimpleBrowserViewDelegate::new(RuntimeStyle::CHROME);
    let Some(view) = browser_view_create(
        host.client().as_mut(),
        Some(&CefString::from(url)),
        Some(&BrowserSettings::default()),
        None,
        host.request_context().as_mut(),
        Some(&mut delegate),
    ) else {
        return;
    };
    let mut window = SimpleWindowDelegate::new(
        RefCell::new(Some(view)),
        RuntimeStyle::CHROME,
        ShowState::NORMAL,
        None,
        Vec::new(),
    );
    window_create_top_level(Some(&mut window));
}

pub fn new_window(host: &BrowserHost) -> Option<Window> {
    window_with_tabs(host, super::chrome::home_url(), Vec::new())
}

pub fn window_with_tabs(
    host: &BrowserHost,
    url: String,
    additional: Vec<String>,
) -> Option<Window> {
    let mut delegate = SimpleBrowserViewDelegate::new(RuntimeStyle::ALLOY);
    let view = browser_view_create(
        host.client().as_mut(),
        Some(&CefString::from(url.as_str())),
        Some(&BrowserSettings::default()),
        None,
        host.request_context().as_mut(),
        Some(&mut delegate),
    )?;
    let mut window = SimpleWindowDelegate::new(
        RefCell::new(Some(view)),
        RuntimeStyle::ALLOY,
        startup_state("", super::chrome::load_window_state().maximized),
        Some(url),
        additional,
    );
    window_create_top_level(Some(&mut window))
}

#[cfg(test)]
mod tests {
    use super::{ShowState, collect_startup_urls, startup_state};

    #[test]
    fn restores_maximized_before_first_show_unless_overridden() {
        assert!(startup_state("", true) == ShowState::MAXIMIZED);
        assert!(startup_state("", false) == ShowState::NORMAL);
        assert!(startup_state("normal", true) == ShowState::NORMAL);
        assert!(startup_state("hidden", true) == ShowState::HIDDEN);
        assert!(startup_state("minimized", true) == ShowState::MINIMIZED);
        assert!(startup_state("maximized", false) == ShowState::MAXIMIZED);
    }

    #[test]
    fn startup_urls_preserve_explicit_url_and_collect_desktop_arguments() {
        let (path, expected) = (r"C:\Temp\Oxyd Test.html", "file:///C:/Temp/Oxyd%20Test.html");
        let urls = collect_startup_urls(
            "https://first.example/".to_owned(),
            [
                "--private".to_owned(),
                "https://second.example/".to_owned(),
                path.to_owned(),
                "https://first.example/".to_owned(),
                "example.com".to_owned(),
                "javascript:alert(1)".to_owned(),
            ],
        );
        assert_eq!(
            urls,
            [
                "https://first.example/",
                "https://second.example/",
                expected,
            ]
        );
    }
}
