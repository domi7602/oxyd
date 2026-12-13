use cef::*;
use std::sync::{Arc, Mutex, OnceLock, Weak};

fn get_data_uri(data: &[u8], mime_type: &str) -> String {
    let data = CefString::from(&base64_encode(Some(data)));
    let uri = CefString::from(&uriencode(Some(&data), 0)).to_string();
    format!("data:{mime_type};base64,{uri}")
}

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac::*;

#[cfg(target_os = "windows")]
mod win;
#[cfg(target_os = "windows")]
use win::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::*;

#[cfg(not(target_os = "macos"))]
fn platform_show_window(_browser: Option<&mut Browser>) {
    todo!("Implement platform_show_window for non-macOS platforms");
}

static SIMPLE_HANDLER_INSTANCE: OnceLock<Weak<Mutex<SimpleHandler>>> = OnceLock::new();

pub struct SimpleHandler {
    is_alloy_style: bool,
    browser_list: Vec<Browser>,
    is_closing: bool,
    weak_self: Weak<Mutex<Self>>,
}

impl SimpleHandler {
    pub fn instance() -> Option<Arc<Mutex<Self>>> {
        SIMPLE_HANDLER_INSTANCE
            .get()
            .and_then(|weak| weak.upgrade())
    }

    pub fn new(is_alloy_style: bool) -> Arc<Mutex<Self>> {
        Arc::new_cyclic(|weak| {
            if let Err(instance) = SIMPLE_HANDLER_INSTANCE.set(weak.clone()) {
                assert_eq!(instance.strong_count(), 0, "Replacing a viable instance");
            }

            Mutex::new(Self {
                is_alloy_style,
                browser_list: Vec::new(),
                is_closing: false,
                weak_self: weak.clone(),
            })
        })
    }

    fn on_title_change(&mut self, browser: Option<&mut Browser>, title: Option<&CefString>) {
        debug_assert_ne!(currently_on(ThreadId::UI), 0);

        // Branding: "Seitentitel — Oxyd", Startseite bleibt einfach "Oxyd".
        let title = title.map(CefString::to_string).unwrap_or_default();
        let branded = if title.is_empty() || title == "Oxyd" {
            "Oxyd".to_string()
        } else {
            format!("{title} — Oxyd")
        };
        let branded = if super::session::tor() {
            format!("{branded} · Privat mit Tor")
        } else if super::session::private() {
            format!("{branded} · Privat")
        } else {
            branded
        };
        if browser.as_ref().is_some_and(|b| {
            !super::chrome::for_browser(b.identifier(), || super::chrome::update_title(b, &branded))
        }) {
            return;
        }
        let branded = CefString::from(branded.as_str());

        let mut browser = browser.cloned();
        if let Some(browser_view) = browser_view_get_for_browser(browser.as_mut()) {
            if let Some(window) = browser_view.window() {
                window.set_title(Some(&branded));
            }
        } else if self.is_alloy_style {
            platform_title_change(browser.as_mut(), Some(&branded));
        }
    }

    fn on_after_created(&mut self, browser: Option<&mut Browser>) {
        debug_assert_ne!(currently_on(ThreadId::UI), 0);

        let browser = browser.cloned().expect("Browser is None");

        // The extension manager uses Chrome style, desktop tabs use Alloy.
        // Agent-Betrieb: sichtbares Fenster ohne Dock-Eintrag und ohne
        // Fokus-Klau (vom CLI via OXYD_NO_DOCK=1 gesetzt). Im Headless-Modus
        // gibt es gar kein Fenster. Etwas verzoegert, weil der X11-Window-Handle
        // direkt nach dem Erstellen noch nicht brauchbar ist.
        #[cfg(all(target_os = "linux", feature = "linux-x11"))]
        if std::env::var("OXYD_NO_DOCK")
            .map(|v| !v.is_empty() && v != "0")
            .unwrap_or(false)
        {
            let mut task = ApplyWindowHints::new(std::process::id());
            post_delayed_task(ThreadId::UI, Some(&mut task), 400);
        }

        // Add to the list of existing browsers.
        self.browser_list.push(browser);
    }

    fn do_close(&mut self, _browser: Option<&mut Browser>) -> bool {
        debug_assert_ne!(currently_on(ThreadId::UI), 0);

        // Closing the main window requires special handling. See the DoClose()
        // documentation in the CEF header for a detailed destription of this
        // process.
        if self.browser_list.len() == 1 {
            // Set a flag to indicate that the window close should be allowed.
            self.is_closing = true;
        }

        // Allow the close. For windowed browsers this will result in the OS close
        // event being sent.
        false
    }

    fn on_before_close(&mut self, browser: Option<&mut Browser>) {
        debug_assert_ne!(currently_on(ThreadId::UI), 0);

        // Remove from the list of existing browsers.
        let mut browser = browser.cloned().expect("Browser is None");
        if let Some(index) = self
            .browser_list
            .iter()
            .position(move |elem| elem.is_same(Some(&mut browser)) != 0)
        {
            self.browser_list.remove(index);
        }

        if self.browser_list.is_empty() {
            // All browser windows have closed. Quit the application message loop.
            quit_message_loop();
        }
    }

    fn on_load_error(
        &mut self,
        _browser: Option<&mut Browser>,
        frame: Option<&mut Frame>,
        error_code: Errorcode,
        error_text: Option<&CefString>,
        failed_url: Option<&CefString>,
    ) {
        debug_assert_ne!(currently_on(ThreadId::UI), 0);

        // Allow Chrome to show the error page.
        if !self.is_alloy_style {
            return;
        }

        // Don't display an error for downloaded files.
        let error_code = sys::cef_errorcode_t::from(error_code);
        if error_code == sys::cef_errorcode_t::ERR_ABORTED {
            return;
        }
        let error_code = error_code as i32;

        let frame = frame.expect("Frame is None");

        // Display a load error message using a data: URI.
        let error_text = error_text.map(CefString::to_string).unwrap_or_default();
        let failed_url = failed_url.map(CefString::to_string).unwrap_or_default();
        let data = format!(
            r#"
            <html>
                <body bgcolor="white">
                    <h2>Failed to load URL {failed_url} with error {error_text} ({error_code}).</h2>
                </body>
            </html>
            "#
        );

        let uri = get_data_uri(data.as_bytes(), "text/html");
        let uri = CefString::from(uri.as_str());
        frame.load_url(Some(&uri));
    }

    pub fn show_main_window(&mut self) {
        let thread_id = ThreadId::UI;
        if currently_on(thread_id) == 0 {
            // Execute on the UI thread.
            let this = self
                .weak_self
                .upgrade()
                .expect("Weak reference to SimpleHandler is None");
            let mut task = ShowMainWindow::new(this);
            post_task(thread_id, Some(&mut task));
            return;
        }

        let Some(mut main_browser) = self.browser_list.first().cloned() else {
            return;
        };

        if let Some(browser_view) = browser_view_get_for_browser(Some(&mut main_browser)) {
            // Show the window using the Views framework.
            if let Some(window) = browser_view.window() {
                window.show();
            }
        } else if self.is_alloy_style {
            platform_show_window(Some(&mut main_browser));
        }
    }

    pub fn close_all_browsers(&mut self, force_close: bool) {
        let thread_id = ThreadId::UI;
        if currently_on(thread_id) == 0 {
            // Execute on the UI thread.
            let this = self
                .weak_self
                .upgrade()
                .expect("Weak reference to SimpleHandler is None");
            let mut task = CloseAllBrowsers::new(this, force_close);
            post_task(thread_id, Some(&mut task));
            return;
        }

        for browser in self.browser_list.iter() {
            let browser_host = browser.host().expect("BrowserHost is None");
            browser_host.close_browser(force_close.into());
        }
    }

    pub fn is_closing(&self) -> bool {
        self.is_closing
    }
}

fn headless_viewport() -> (i32, i32) {
    let raw = std::env::var("OXYD_VIEWPORT").unwrap_or_default();
    let mut parts = raw.split(['x', 'X']);
    let width = parts.next().and_then(|v| v.parse().ok()).unwrap_or(1280);
    let height = parts.next().and_then(|v| v.parse().ok()).unwrap_or(800);
    (width, height)
}

wrap_render_handler! {
    struct HeadlessRenderHandler {
        width: i32,
        height: i32,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                rect.x = 0;
                rect.y = 0;
                rect.width = self.width;
                rect.height = self.height;
            }
        }

        fn screen_info(
            &self,
            _browser: Option<&mut Browser>,
            screen_info: Option<&mut ScreenInfo>,
        ) -> i32 {
            if let Some(info) = screen_info {
                info.device_scale_factor = 1.0;
                info.depth = 32;
                info.depth_per_component = 8;
                info.is_monochrome = 0;
                info.rect = Rect {
                    x: 0,
                    y: 0,
                    width: self.width,
                    height: self.height,
                };
                info.available_rect = info.rect.clone();
                1
            } else {
                0
            }
        }

        fn on_paint(
            &self,
            _browser: Option<&mut Browser>,
            _type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            _buffer: *const u8,
            _width: i32,
            _height: i32,
        ) {
            // Frames werden nicht angezeigt. CDP-Screenshots kommen direkt
            // aus dem Renderer; hier koennte spaeter ein Frame-Grabber sitzen.
        }
    }
}

wrap_client! {
    pub struct SimpleHandlerClient {
        inner: Arc<Mutex<SimpleHandler>>,
    }

    impl Client {
        fn download_handler(&self)->Option<DownloadHandler>{
            if std::env::var_os("OXYD_HEADLESS").is_some(){return None;}
            Some(DesktopDownloads::new())
        }
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(super::session::NetworkPolicy::new())
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(SimpleHandlerDisplayHandler::new(self.inner.clone()))
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(SimpleHandlerLifeSpanHandler::new(self.inner.clone()))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(SimpleHandlerLoadHandler::new(self.inner.clone()))
        }

        fn render_handler(&self) -> Option<RenderHandler> {
            // Nur im windowless Modus relevant; fuer Fenster-Browser None.
            if !std::env::var("OXYD_HEADLESS")
                .map(|v| !v.is_empty() && v != "0")
                .unwrap_or(false)
            {
                return None;
            }
            let (width, height) = headless_viewport();
            Some(HeadlessRenderHandler::new(width, height))
        }
    }
}

wrap_display_handler! {
    struct SimpleHandlerDisplayHandler {
        inner: Arc<Mutex<SimpleHandler>>,
    }

    impl DisplayHandler {
        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            let mut inner = self.inner.lock().expect("Failed to lock inner");
            inner.on_title_change(browser, title);
        }

        fn on_address_change(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            if let (Some(browser), Some(frame), Some(url)) = (browser, frame, url) {
                if frame.is_main() != 0 {
                    super::chrome::for_browser(browser.identifier(), || super::chrome::update_address(browser, &url.to_string()));
                }
            }
        }
    }
}

wrap_life_span_handler! {
    struct SimpleHandlerLifeSpanHandler {
        inner: Arc<Mutex<SimpleHandler>>,
    }

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            let mut inner = self.inner.lock().expect("Failed to lock inner");
            inner.on_after_created(browser);
        }

        fn do_close(&self, browser: Option<&mut Browser>) -> i32 {
            let mut inner = self.inner.lock().expect("Failed to lock inner");
            if browser.as_ref().is_some_and(|b| super::chrome::for_browser(b.identifier(), || super::chrome::handle_close(b.identifier()))) {
                return 1;
            }
            inner.do_close(browser).into()
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser.as_ref() {
                super::adblock::forget_browser(browser.identifier());
            }
            let mut inner = self.inner.lock().expect("Failed to lock inner");
            inner.on_before_close(browser);
        }
    }
}

wrap_load_handler! {
    struct SimpleHandlerLoadHandler {
        inner: Arc<Mutex<SimpleHandler>>,
    }

    impl LoadHandler {
        fn on_loading_state_change(
            &self,
            browser: Option<&mut Browser>,
            is_loading: ::std::os::raw::c_int,
            _can_go_back: ::std::os::raw::c_int,
            _can_go_forward: ::std::os::raw::c_int,
        ) {
            if let Some(browser) = browser {
                super::chrome::set_loading(browser, is_loading != 0);
            }
        }

        fn on_load_end(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _http_status_code: i32,
        ) {
            if let Some(browser) = browser.as_ref() {
                super::chrome::set_loading(browser, false);
            }
            super::adblock::inject_cosmetic(browser, frame);
        }

        fn on_load_error(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            let mut inner = self.inner.lock().expect("Failed to lock inner");
            inner.on_load_error(browser, frame, error_code, error_text, failed_url);
        }
    }
}

wrap_task! {
    struct ApplyWindowHints {
        pid: u32,
    }

    impl Task {
        fn execute(&self) {
            #[cfg(all(target_os = "linux", feature = "linux-x11"))]
            crate::linux::apply_hints_to_process_windows(self.pid);
        }
    }
}

wrap_task! {
    struct ShowMainWindow {
        inner: Arc<Mutex<SimpleHandler>>,
    }

    impl Task {
        fn execute(&self) {
            debug_assert_ne!(currently_on(ThreadId::UI), 0);

            let mut inner = self.inner.lock().expect("Failed to lock inner");
            inner.show_main_window();
        }
    }
}

wrap_task! {
    struct CloseAllBrowsers {
        inner: Arc<Mutex<SimpleHandler>>,
        force_close: bool,
    }

    impl Task {
        fn execute(&self) {
            debug_assert_ne!(currently_on(ThreadId::UI), 0);

            let mut inner = self.inner.lock().expect("Failed to lock inner");
            inner.close_all_browsers(self.force_close);
        }
    }
}

thread_local! {
    static TRANSFERS: std::cell::RefCell<std::collections::BTreeMap<u32,String>>=const {std::cell::RefCell::new(std::collections::BTreeMap::new())};
}

pub fn download_progress() -> Vec<String> {
    TRANSFERS.with_borrow(|items| items.values().take(4).cloned().collect())
}

wrap_download_handler! {
    struct DesktopDownloads;
    impl DownloadHandler {
        fn on_download_updated(&self,_browser:Option<&mut Browser>,item:Option<&mut DownloadItem>,_cb:Option<&mut DownloadItemCallback>){
            let Some(item)=item else{return};
            TRANSFERS.with_borrow_mut(|items|{
                if item.is_in_progress()==0 {items.remove(&item.id());return;}
                let pct=item.percent_complete();
                let progress=if pct<0 {format!("{} KiB",item.received_bytes()/1024)}else{format!("{pct}%")};
                let name=CefString::from(&item.suggested_file_name()).to_string().chars().take(32).collect::<String>().replace('&',"&&");
                items.insert(item.id(),format!("↓ {progress}   {name}"));
            });
        }
        fn can_download(&self,_browser:Option<&mut Browser>,_url:Option<&CefString>,_method:Option<&CefString>)->i32 {1}
        fn on_before_download(&self,_browser:Option<&mut Browser>,_item:Option<&mut DownloadItem>,_name:Option<&CefString>,callback:Option<&mut BeforeDownloadCallback>)->i32 {
            if let Some(cb)=callback {cb.cont(None,1);}
            1
        }
    }
}
