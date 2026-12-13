use cef::*;
use std::cell::RefCell;

use super::simple_handler::*;

wrap_window_delegate! {
    struct SimpleWindowDelegate {
        browser_view: RefCell<Option<BrowserView>>,
        runtime_style: RuntimeStyle,
        initial_show_state: ShowState,
        // Only the main window gets a toolbar and tabs.
        start_url: Option<String>,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size {
                width: 1200,
                height: 800,
            }
        }
    }

    impl PanelDelegate {}

    impl WindowDelegate {
        fn linux_window_properties(
            &self,
            _window: Option<&mut Window>,
            properties: Option<&mut LinuxWindowProperties>,
        ) -> i32 {
            let Some(properties) = properties else { return 0 };
            // Match oxyd.desktop so the shell groups windows under the launcher.
            // cef-rs 158 only writes borrowed strings back to output structs.
            static ID: [u16; 5] = [b'o' as u16, b'x' as u16, b'y' as u16, b'd' as u16, 0];
            let id = cef::sys::cef_string_utf16_t {
                str_: ID.as_ptr().cast_mut(),
                length: ID.len() - 1,
                dtor: None,
            };
            properties.wayland_app_id = id.into();
            properties.wm_class_name = id.into();
            properties.wm_class_class = id.into();
            1
        }

        fn on_window_created(&self, window: Option<&mut Window>) {
            let browser_view = self.browser_view.borrow().clone();
            let (Some(window), Some(browser_view)) = (window, browser_view.as_ref()) else {
                return;
            };

            if let Some(start_url) = &self.start_url {
                // Eigene UI: Toolbar oben, BrowserView darunter.
                super::chrome::build_ui(window, browser_view, start_url);
                self.browser_view.take();
            } else {
                let mut view = View::from(browser_view);
                window.add_child_view(Some(&mut view));
            }

            if self.initial_show_state != ShowState::HIDDEN {
                window.show();
            }
        }

        fn on_window_activation_changed(&self, window: Option<&mut Window>, active: i32) {
            if self.start_url.is_some() && active != 0 {
                if let Some(w) = window { super::chrome::activate(w); }
            }
        }

        fn on_accelerator(&self, window: Option<&mut Window>, command_id: i32) -> i32 {
            if let Some(w) = window { super::chrome::activate(w); }
            super::chrome::command(command_id);
            1
        }

        fn on_window_destroyed(&self, window: Option<&mut Window>) {
            if self.start_url.is_some() {
                if let Some(w) = window { super::chrome::clear(w.id()); }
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
            let browser_view = browser_view.as_ref().expect("BrowserView is None");
            if let Some(browser) = browser_view.browser() {
                let browser_host = browser.host().expect("BrowserHost is None");
                browser_host.try_close_browser()
            } else {
                1
            }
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
            if is_devtools != 0 { return None; }
            Some(SimpleBrowserViewDelegate::new(self.runtime_style))
        }

        fn on_popup_browser_view_created(
            &self,
            _browser_view: Option<&mut BrowserView>,
            popup_browser_view: Option<&mut BrowserView>,
            is_devtools: i32,
        ) -> i32 {
            if is_devtools == 0 && self.runtime_style == RuntimeStyle::ALLOY {
                if let Some(w)=_browser_view.and_then(|v|v.window()){super::chrome::activate(&w);}
                if let Some(view) = popup_browser_view.as_deref() {
                    if super::chrome::attach_tab(view) {
                        return 1;
                    }
                }
            }
            // DevTools and Chrome-style windows need a separate host.
            let mut window_delegate = SimpleWindowDelegate::new(
                RefCell::new(popup_browser_view.cloned()),
                self.runtime_style,
                ShowState::NORMAL,
                None,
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
            // Use the native GTK theme. Forcing Chromium dark mode paints
            // the maximized Wayland frame red on Alloy windows.
            // Echtes Headless: Ozone-Headless statt X11/Wayland. Ohne das
            // sucht CEF beim Start ein Display, auch fuer windowless Browser.
            if super::headless_requested(cl) {
                cl.append_switch_with_value(
                    Some(&CefString::from("ozone-platform")), Some(&CefString::from("headless")),
                );
            }

            let port = std::env::var("OXYD_AGENT_PORT")
                .ok()
                .filter(|p| p.parse::<u16>().is_ok())
                .or_else(|| {
                    let from_switch = CefString::from(&cl.switch_value(Some(&CefString::from(
                        "agent-port",
                    ))))
                    .to_string();
                    from_switch
                        .parse::<u16>()
                        .is_ok()
                        .then_some(from_switch)
                });

            if let Some(port) = port {
                cl.append_switch_with_value(
                    Some(&CefString::from("remote-debugging-port")),
                    Some(&CefString::from(port.as_str())),
                );
                println!("agent steering active: CDP on 127.0.0.1:{port}");
            }
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(SimpleBrowserProcessHandler::new(RefCell::new(None)))
        }
    }
}

wrap_browser_process_handler! {
    struct SimpleBrowserProcessHandler {
        client: RefCell<Option<Client>>,
    }

    impl BrowserProcessHandler {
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

            // Specify CEF browser settings here.
            let settings = BrowserSettings {
                windowless_frame_rate: if headless { 30 } else { 0 },
                // Opaque fallback for pages without an explicit canvas color.
                // Headless bleibt weiss (Agenten-Screenshots), Desktop folgt
                // dem Theme.
                background_color: if headless {
                    0xffff_ffff
                } else {
                    super::theme::palette().window
                },
                ..Default::default()
            };

            // Eigene Startseite, wenn keine --url angegeben wurde.
            let url = CefString::from(&command_line.switch_value(Some(&CefString::from("url"))))
                .to_string();
            let start_url = if url.is_empty() {
                super::chrome::home_url()
            } else {
                url
            };
            let url = CefString::from(start_url.as_str());


            // Windowless (OSR): kein Fenster, Rendering ueber den RenderHandler.
            // Der laeuft ohne WM und kann weder docken noch Fokus stehlen.
            if headless {
                let window_info = WindowInfo {
                    windowless_rendering_enabled: 1,
                    runtime_style: RuntimeStyle::ALLOY,
                    ..Default::default()
                };
                let mut client = self.default_client();
                browser_host_create_browser(
                    Some(&window_info),
                    client.as_mut(),
                    Some(&url),
                    Some(&settings),
                    None,
                    None,
                );
            } else if use_views {
                // Create the BrowserView.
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
                let initial_show_state = match initial_show_state.as_str() {
                    "minimized" => ShowState::MINIMIZED,
                    "maximized" => ShowState::MAXIMIZED,
                    "hidden" => ShowState::HIDDEN,
                    _ => ShowState::NORMAL,
                };

                // Create the Window. It will show itself after creation.
                let mut delegate = SimpleWindowDelegate::new(
                    RefCell::new(browser_view),
                    RuntimeStyle::ALLOY,
                    initial_show_state,
                    Some(start_url),
                );
                window_create_top_level(Some(&mut delegate));
            } else {
                // Information used when creating the native window.
                let window_info = WindowInfo {
                    runtime_style,
                    ..Default::default()
                };

                #[cfg(target_os = "windows")]
                let window_info = window_info.set_as_popup(Default::default(), "cefsimple");

                let mut client = self.default_client();
                browser_host_create_browser(
                    Some(&window_info),
                    client.as_mut(),
                    Some(&url),
                    Some(&settings),
                    None,
                    None,
                );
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
    );
    window_create_top_level(Some(&mut window));
}

pub fn new_window(host: &BrowserHost) {
    let url = super::chrome::home_url();
    let mut delegate = SimpleBrowserViewDelegate::new(RuntimeStyle::ALLOY);
    let Some(view) = browser_view_create(
        host.client().as_mut(),
        Some(&CefString::from(url.as_str())),
        Some(&BrowserSettings::default()),
        None,
        host.request_context().as_mut(),
        Some(&mut delegate),
    ) else {
        return;
    };
    let mut window = SimpleWindowDelegate::new(
        RefCell::new(Some(view)),
        RuntimeStyle::ALLOY,
        ShowState::NORMAL,
        Some(url),
    );
    window_create_top_level(Some(&mut window));
}
