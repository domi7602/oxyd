use cef::*;
use std::sync::{Arc, Mutex, OnceLock, Weak};

// Chrome-Fenster (z.B. externe Links aus Einstellungen) ignorieren die
// CEF-Hintergrundfarbe. Canvas folgt dem Farbschema des Dokuments.
fn page_background(frame: &Frame) {
    let url = CefString::from(&frame.url()).to_string();
    if !["https://", "http://", "file://"]
        .iter()
        .any(|s| url.starts_with(s))
    {
        return;
    }
    let js = r#"(() => {
        if (!document.body || document.contentType !== 'text/html') return;
        for (const element of [document.documentElement, document.body]) {
            const css = getComputedStyle(element);
            if (css.backgroundColor !== 'rgba(0, 0, 0, 0)' || css.backgroundImage !== 'none') return;
        }
        const sheet = new CSSStyleSheet();
        sheet.replaceSync('@layer oxydFallback { :where(html) { background-color: Canvas; } }');
        document.adoptedStyleSheets.push(sheet);
    })()"#;
    frame.execute_java_script(Some(&CefString::from(js)), None, 0);
}

// Merkt sich die Wiedergabeposition von YouTube-Videos lokal im Profil,
// damit nach F5 / Neuladen oder Neustart exakt an der letzten Stelle
// weitergespielt wird (nur im normalen Desktop-Profil, niemals privat/Tor).
fn video_resume(frame: &Frame) {
    if frame.is_main() == 0
        || super::session::private()
        || super::session::tor()
        || super::headless_active()
    {
        return;
    }
    let url = CefString::from(&frame.url()).to_string();
    let Some(host) = super::adblock::host_of(&url) else {
        return;
    };
    if !matches!(
        host.as_str(),
        "www.youtube.com" | "m.youtube.com" | "youtube.com"
    ) {
        return;
    }
    let js = r#"(() => {
        if (window.__oxydVideoResume) return;
        window.__oxydVideoResume = true;
        const KEY = '__oxyd_yt_pos';
        const MAX_ITEMS = 50;
        const MAX_AGE = 7 * 24 * 3600 * 1000;
        const load = () => {
            try { return JSON.parse(localStorage.getItem(KEY) || '{}') || {}; }
            catch (_) { return {}; }
        };
        const store = (map) => {
            try {
                const now = Date.now();
                const entries = Object.entries(map)
                    .filter(([, v]) => v && typeof v.t === 'number' && (now - (v.ts || 0)) < MAX_AGE)
                    .sort((a, b) => (b[1].ts || 0) - (a[1].ts || 0))
                    .slice(0, MAX_ITEMS);
                localStorage.setItem(KEY, JSON.stringify(Object.fromEntries(entries)));
            } catch (_) {}
        };
        const videoId = () => {
            if (!location.pathname.startsWith('/watch')) return '';
            try { return new URLSearchParams(location.search).get('v') || ''; }
            catch (_) { return ''; }
        };
        const hasExplicitTime = () => {
            try { return new URLSearchParams(location.search).has('t'); }
            catch (_) { return false; }
        };
        let restoredFor = '';
        let boundVideo = null;
        const getVideo = () => document.querySelector('#movie_player video') || document.querySelector('video');
        const saveNow = () => {
            const id = videoId();
            const v = getVideo();
            if (!id || !v || !Number.isFinite(v.duration) || v.duration <= 30) return;
            const t = Math.floor(v.currentTime || 0);
            const map = load();
            if (t >= v.duration - 10) {
                if (id in map) { delete map[id]; store(map); }
                return;
            }
            if (t > 5) {
                map[id] = { t, ts: Date.now() };
                store(map);
            }
        };
        const tryRestore = () => {
            const id = videoId();
            if (!id || restoredFor === id || hasExplicitTime()) return;
            const v = getVideo();
            if (!v || !Number.isFinite(v.duration) || v.duration <= 30) return;
            const saved = load()[id];
            restoredFor = id;
            if (!saved || typeof saved.t !== 'number') return;
            if (saved.t > 5 && saved.t < v.duration - 10 && (v.currentTime || 0) < 3) {
                try { v.currentTime = saved.t; } catch (_) {}
            }
        };
        const bind = () => {
            const v = getVideo();
            if (!v || v === boundVideo) { tryRestore(); return; }
            boundVideo = v;
            v.addEventListener('loadedmetadata', tryRestore);
            v.addEventListener('canplay', tryRestore);
            v.addEventListener('pause', saveNow);
            v.addEventListener('ended', () => {
                const id = videoId();
                if (!id) return;
                const map = load();
                if (id in map) { delete map[id]; store(map); }
            });
            tryRestore();
        };
        document.addEventListener('yt-navigate-start', saveNow);
        document.addEventListener('yt-navigate-finish', () => { restoredFor = ''; bind(); });
        document.addEventListener('visibilitychange', () => { if (document.hidden) saveNow(); });
        window.addEventListener('pagehide', saveNow);
        window.addEventListener('beforeunload', saveNow);
        setInterval(() => {
            bind();
            const v = getVideo();
            if (v && !v.paused && !v.ended) saveNow();
        }, 3000);
        bind();
    })()"#;
    frame.execute_java_script(Some(&CefString::from(js)), None, 0);
}

// Nur die eingebauten Verwaltungsseiten, niemals Webseiten oder Erweiterungsinhalte.
fn brand_manager(frame: &Frame) {
    if frame.is_main() == 0 {
        return;
    }
    let url = CefString::from(&frame.url()).to_string();
    let Some(path) = url.strip_prefix("chrome://") else {
        return;
    };
    if !matches!(
        path.split('/').next(),
        Some("settings" | "extensions" | "password-manager" | "downloads" | "history")
    ) {
        return;
    }
    let script = include_str!("../../../resources/managers.js").replace(
        "OXYD_LOGO",
        &get_data_uri(
            include_bytes!("../../../resources/icons/oxyd.svg"),
            "image/svg+xml",
        ),
    );
    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn percent_encode_utf8(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

fn load_error_data_url(failed_url: &str, error_text: &str, error_code: i32) -> String {
    let failed_url = escape_html(failed_url);
    let error_text = escape_html(error_text);
    let html = format!(
        "<html><body bgcolor=\"white\"><h2>Failed to load URL {failed_url} with error {error_text} ({error_code}).</h2></body></html>"
    );
    format!("data:text/html;charset=utf-8,{}", percent_encode_utf8(&html))
}

fn get_data_uri(data: &[u8], mime_type: &str) -> String {
    let data = CefString::from(&base64_encode(Some(data)));
    let uri = CefString::from(&uriencode(Some(&data), 0)).to_string();
    format!("data:{mime_type};base64,{uri}")
}

mod win;
use win::*;

static SIMPLE_HANDLER_INSTANCE: OnceLock<Weak<Mutex<SimpleHandler>>> = OnceLock::new();

wrap_completion_callback! {
    struct CookiesFlushed;
    impl CompletionCallback {
        fn on_complete(&self) {
            if let Some(handler) = SimpleHandler::instance() {
                let lock = handler.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if !lock.browser_list.is_empty() {
                    return;
                }
            }
            quit_message_loop();
        }
    }
}

fn flush_and_quit() {
    if cookie_manager_get_global_manager(None)
        .is_some_and(|manager| manager.flush_store(Some(&mut CookiesFlushed::new())) != 0)
    {
        return;
    }
    eprintln!("Oxyd: Cookie-Speicher beim Beenden nicht erreichbar.");
    quit_message_loop();
}

// Auch bei leerem Speicher gibt CEF den Visitor frei, ohne visit aufzurufen.
// Erst danach stehen alle Löschaufträge vor dem Flush in der Warteschlange.
struct AfterVisit;
impl Drop for AfterVisit {
    fn drop(&mut self) {
        post_task(ThreadId::UI, Some(&mut FinishClose::new()));
    }
}

wrap_task! {
    struct FinishClose;
    impl Task {
        fn execute(&self) {
            flush_and_quit();
        }
    }
}

wrap_cookie_visitor! {
    struct RemoveSessionCookies { _done: Arc<AfterVisit>, }
    impl CookieVisitor {
        fn visit(&self, cookie: Option<&Cookie>, _count: i32, _total: i32,
                 delete: Option<&mut i32>) -> i32 {
            if let (Some(cookie), Some(delete)) = (cookie, delete) {
                *delete = (cookie.has_expires == 0) as i32;
            }
            1
        }
    }
}

pub struct SimpleHandler {
    is_alloy_style: bool,
    started_with_session_cookies: bool,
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
                started_with_session_cookies: super::chrome::persist_session_cookies(),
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
        if let Some(browser) = browser.as_ref() {
            super::cdp::update_title(browser, &title);
        }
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

        let Some(mut browser) = browser.cloned() else { return };
        super::adblock::prearm_youtube(Some(&mut browser));

        // Add to the list of existing browsers.
        self.browser_list.push(browser.clone());
        super::cdp::register_browser(&browser);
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
        let Some(mut browser) = browser.cloned() else { return };
        super::cdp::unregister_browser(&browser);
        if let Some(index) = self
            .browser_list
            .iter()
            .position(move |elem| elem.is_same(Some(&mut browser)) != 0)
        {
            self.browser_list.remove(index);
        }

        if self.browser_list.is_empty() {
            // CEF bestätigt den Schreibvorgang asynchron auf dem UI-Thread.
            if super::session::profile().is_none() {
                quit_message_loop();
                return;
            }
            // Bei Abwahl würde CEF die zuvor gespeicherten Sitzungscookies
            // beim nächsten Start noch ein letztes Mal wiederherstellen.
            if self.started_with_session_cookies && !super::chrome::persist_session_cookies()
                && let Some(manager) = cookie_manager_get_global_manager(None) {
                    let mut visitor = RemoveSessionCookies::new(Arc::new(AfterVisit));
                    if manager.visit_all_cookies(Some(&mut visitor)) == 0 {
                        eprintln!("Oxyd: Sitzungscookies konnten nicht entfernt werden.");
                    }
                    return;
                }
            flush_and_quit();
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

        let Some(frame) = frame else { return };

        // Display a load error message using a percent-encoded data: URI with HTML escaping.
        let error_text = error_text.map(CefString::to_string).unwrap_or_default();
        let failed_url = failed_url.map(CefString::to_string).unwrap_or_default();
        let uri = load_error_data_url(&failed_url, &error_text, error_code);
        let uri = CefString::from(uri.as_str());
        frame.load_url(Some(&uri));
    }

    pub fn show_main_window(&mut self) {
        let thread_id = ThreadId::UI;
        if currently_on(thread_id) == 0 {
            // Execute on the UI thread.
            let Some(this) = self.weak_self.upgrade() else { return };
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
            let Some(this) = self.weak_self.upgrade() else { return };
            let mut task = CloseAllBrowsers::new(this, force_close);
            post_task(thread_id, Some(&mut task));
            return;
        }

        for browser in self.browser_list.iter() {
            if let Some(browser_host) = browser.host() {
                browser_host.close_browser(force_close.into());
            }
        }
    }

    pub fn is_closing(&self) -> bool {
        self.is_closing
    }

    pub fn prearm_browsers(&mut self) {
        for browser in &mut self.browser_list {
            super::adblock::prearm_youtube(Some(browser));
        }
    }
}

wrap_task! {
    struct PrearmBrowsers;
    impl Task {
        fn execute(&self) {
            if let Some(handler) = SimpleHandler::instance() {
                handler.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).prearm_browsers();
            }
        }
    }
}

pub fn prearm_all_browsers() {
    let mut task = PrearmBrowsers::new();
    post_task(ThreadId::UI, Some(&mut task));
}

wrap_task! {
    struct CloseAllBrowsersRequest;
    impl Task {
        fn execute(&self) {
            if let Some(handler) = SimpleHandler::instance() {
                handler
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .close_all_browsers(true);
            }
        }
    }
}

pub fn close_all_browsers(force: bool) {
    debug_assert!(force);
    let mut task = CloseAllBrowsersRequest::new();
    post_task(ThreadId::UI, Some(&mut task));
}

#[path = "../../../../viewport.rs"]
mod viewport;

fn headless_viewport() -> (i32, i32) {
    let raw = std::env::var("OXYD_VIEWPORT").unwrap_or_default();
    viewport::parse(&raw).unwrap_or((1280, 800))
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
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            super::chrome::pages::persistent().then(super::chrome::research::ResearchMenu::new)
        }

        fn download_handler(&self)->Option<DownloadHandler>{
            if super::headless_active(){return None;}
            Some(DesktopDownloads::new())
        }
        fn jsdialog_handler(&self)->Option<JsdialogHandler>{
            Some(super::win_dialogs::OxydJsDialogs::new())
        }
        fn permission_handler(&self)->Option<PermissionHandler>{
            Some(super::win_dialogs::OxydPermissions::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(super::session::NetworkPolicy::new())
        }

        fn on_process_message_received(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            super::chrome::editor::on_process_message_received(
                browser,
                frame,
                source_process,
                message,
            )
            .into()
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

        fn find_handler(&self) -> Option<FindHandler> {
            (!super::headless_active()).then(SimpleHandlerFindHandler::new)
        }

        fn render_handler(&self) -> Option<RenderHandler> {
            // Nur im windowless Modus relevant; fuer Fenster-Browser None.
            if !super::headless_active() {
                return None;
            }
            let (width, height) = headless_viewport();
            Some(HeadlessRenderHandler::new(width, height))
        }
    }
}

wrap_find_handler! {
    struct SimpleHandlerFindHandler;
    impl FindHandler {
        fn on_find_result(
            &self,
            browser: Option<&mut Browser>,
            _identifier: ::std::os::raw::c_int,
            count: ::std::os::raw::c_int,
            _selection_rect: Option<&Rect>,
            active_match_ordinal: ::std::os::raw::c_int,
            _final_update: ::std::os::raw::c_int,
        ) {
            if let Some(browser) = browser {
                super::chrome::for_browser(browser.identifier(), || {
                    super::chrome::update_find_result(active_match_ordinal, count);
                });
            }
        }
    }
}

wrap_display_handler! {
    struct SimpleHandlerDisplayHandler {
        inner: Arc<Mutex<SimpleHandler>>,
    }

    impl DisplayHandler {
        fn on_loading_progress_change(&self, browser: Option<&mut Browser>, progress: f64) {
            if let Some(browser) = browser {
                super::chrome::for_browser(browser.identifier(), || super::chrome::set_progress(browser, progress));
            }
        }

        fn on_favicon_urlchange(&self, browser: Option<&mut Browser>, urls: Option<&mut CefStringList>) {
            if let (Some(browser), Some(urls)) = (browser, urls) {
                super::chrome::for_browser(browser.identifier(), || super::chrome::tabs::load_icon(browser, urls));
            }
        }

        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            let mut inner = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            inner.on_title_change(browser, title);
        }

        fn on_status_message(&self, browser: Option<&mut Browser>, value: Option<&CefString>) {
            if let Some(browser) = browser {
                let id = browser.identifier();
                let text = value.map(CefString::to_string).unwrap_or_default();
                super::chrome::for_browser(id, || {
                    super::chrome::update_status(id, &text);
                });
            }
        }

        fn on_address_change(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            if let (Some(browser), Some(frame), Some(url)) = (browser, frame, url)
                && frame.is_main() != 0 {
                    super::cdp::update_url(browser, &url.to_string());
                    super::chrome::for_browser(browser.identifier(), || super::chrome::update_address(browser, &url.to_string()));
                }
        }

        fn on_media_access_change(
            &self,
            browser: Option<&mut Browser>,
            has_video_access: ::std::os::raw::c_int,
            has_audio_access: ::std::os::raw::c_int,
        ) {
            if let Some(browser) = browser {
                let active = has_video_access != 0 || has_audio_access != 0;
                super::chrome::for_browser(browser.identifier(), || {
                    super::chrome::set_media_access(browser, active);
                });
            }
        }
    }
}

wrap_life_span_handler! {
    struct SimpleHandlerLifeSpanHandler {
        inner: Arc<Mutex<SimpleHandler>>,
    }

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: i32,
            _target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
            _popup_features: Option<&PopupFeatures>,
            window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            if super::headless_active() {
                let (width, height) = headless_viewport();
                if let Some(info) = window_info {
                    info.windowless_rendering_enabled = 1;
                    info.runtime_style = RuntimeStyle::ALLOY;
                    info.bounds.width = width;
                    info.bounds.height = height;
                }
                if let Some(settings) = settings {
                    settings.windowless_frame_rate = 30;
                    settings.background_color = 0xffff_ffff;
                }
            }
            0
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            let mut inner = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            inner.on_after_created(browser);
        }

        fn do_close(&self, browser: Option<&mut Browser>) -> i32 {
            let mut inner = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if browser.as_ref().is_some_and(|b| super::chrome::for_browser(b.identifier(), || super::chrome::handle_close(b.identifier()))) {
                return 1;
            }
            inner.do_close(browser).into()
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser.as_ref() {
                let mut router_browser = (*browser).clone();
                super::chrome::editor::on_before_close(Some(&mut router_browser));
                super::adblock::forget_browser(browser.identifier());
                super::chrome::forget_sleep_observer(browser.identifier());
                super::chrome::research::forget(browser.identifier());
                super::chrome::editor::forget(browser.identifier());
                super::chrome::editor::closed(browser.identifier());
            }
            let mut inner = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            inner.on_before_close(browser);
        }
    }
}

wrap_load_handler! {
    struct SimpleHandlerLoadHandler {
        inner: Arc<Mutex<SimpleHandler>>,
    }

    impl LoadHandler {
        fn on_load_start(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _transition: TransitionType) {
            if let Some(browser) = browser && let Some(frame) = frame && frame.is_main() != 0 {
                let id = browser.identifier();
                super::chrome::for_browser(id, || super::chrome::tabs::reset_icon(id));
                let url = CefString::from(&frame.url()).to_string();
                super::chrome::editor::started(browser, &url);
                super::adblock::prepare_document(Some(browser), &url);
            }
        }

        fn on_loading_state_change(
            &self,
            browser: Option<&mut Browser>,
            is_loading: ::std::os::raw::c_int,
            _can_go_back: ::std::os::raw::c_int,
            _can_go_forward: ::std::os::raw::c_int,
        ) {
            if let Some(browser) = browser {
                super::chrome::for_browser(browser.identifier(), || {
                    super::chrome::set_loading(browser, is_loading != 0);
                });
            }
        }

        fn on_load_end(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _http_status_code: i32,
        ) {
            // on_load_end fires for each frame, even while others are loading.
            if let Some(frame) = frame.as_ref() {
                if let Some(browser) = browser.as_ref() {
                    super::chrome::pages::loaded(browser, frame);
                    if frame.is_main() != 0 {
                        super::simple_app::home_ready(browser.identifier(), frame);
                    }
                }
                brand_manager(frame);
                video_resume(frame);
                if let Some(host) = browser.as_ref().and_then(|b| b.host())
                    && host.runtime_style() == RuntimeStyle::CHROME && frame.is_main() != 0 {
                        page_background(frame);
                    }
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
            let mut inner = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            inner.on_load_error(browser, frame, error_code, error_text, failed_url);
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

            let mut inner = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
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

            let mut inner = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            inner.close_all_browsers(self.force_close);
        }
    }
}

#[derive(Clone)]
pub struct DownloadEntry {
    pub id: u32,
    pub name: String,
    pub full_path: String,
    pub percent: i32,
    pub received: i64,
    pub in_progress: bool,
    pub complete: bool,
    pub canceled: bool,
}

thread_local! {
    static TRANSFERS: std::cell::RefCell<std::collections::BTreeMap<u32, DownloadEntry>> =
        const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}

pub fn download_entries() -> Vec<DownloadEntry> {
    // Beide Anzeigen verwenden denselben Verlauf. Nur das Menü begrenzt die IDs.
    TRANSFERS.with_borrow(|items| items.values().rev().cloned().collect())
}

pub fn clear_finished_downloads() {
    TRANSFERS.with_borrow_mut(|items| items.retain(|_, entry| entry.in_progress));
}

pub fn download_progress() -> Vec<String> {
    TRANSFERS.with_borrow(|items| {
        items
            .values()
            .filter(|e| e.in_progress)
            .take(4)
            .map(|e| {
                let progress = if e.percent < 0 {
                    format!("{} KiB", e.received / 1024)
                } else {
                    format!("{}%", e.percent)
                };
                format!("↓ {progress}   {}", e.name.replace('&', "&&"))
            })
            .collect()
    })
}

wrap_download_handler! {
    struct DesktopDownloads;
    impl DownloadHandler {
        fn on_download_updated(&self,_browser:Option<&mut Browser>,item:Option<&mut DownloadItem>,_cb:Option<&mut DownloadItemCallback>){
            let Some(item)=item else{return};
            let id = item.id();
            let in_progress = item.is_in_progress() != 0;
            let complete = item.is_complete() != 0;
            let canceled = item.is_canceled() != 0;
            let full_path = CefString::from(&item.full_path()).to_string();
            let raw_name = CefString::from(&item.suggested_file_name()).to_string();
            let fallback_name = std::path::Path::new(&full_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let name: String = if raw_name.is_empty() { fallback_name } else { raw_name }
                .chars()
                .take(40)
                .collect();
            let entry = DownloadEntry {
                id,
                name,
                full_path,
                percent: item.percent_complete(),
                received: item.received_bytes(),
                in_progress,
                complete,
                canceled,
            };
            TRANSFERS.with_borrow_mut(|items|{
                items.insert(id, entry);
                if items.len() > 20
                    && let Some(oldest) = items
                        .iter()
                        .find(|(_, e)| !e.in_progress)
                        .map(|(k, _)| *k)
                {
                    items.remove(&oldest);
                }
            });
            super::chrome::refresh_download_badges();
        }
        fn can_download(&self,_browser:Option<&mut Browser>,_url:Option<&CefString>,_method:Option<&CefString>)->i32 {1}
        fn on_before_download(&self,_browser:Option<&mut Browser>,_item:Option<&mut DownloadItem>,name:Option<&CefString>,callback:Option<&mut BeforeDownloadCallback>)->i32 {
            // Direkt in den Downloads-Ordner speichern statt bei jeder Datei einen
            // Speichern-Dialog aufzuzwingen (und statt CEFs Fallback in %TEMP%).
            // Fortschritt und fertige Dateien zeigt die eigene Download-Anzeige.
            if let Some(cb)=callback {
                let raw = name.map(CefString::to_string).unwrap_or_default();
                let target = super::win_dialogs::download_target_path(&raw);
                if let Some(parent) = target.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let target_str = target.to_string_lossy().to_string();
                let target_cef = CefString::from(target_str.as_str());
                cb.cont(Some(&target_cef), 0);
            }
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{escape_html, load_error_data_url, percent_encode_utf8};

    #[test]
    fn load_error_url_escapes_html_and_percent_encodes_delimiters() {
        let uri = load_error_data_url(
            "https://example.invalid/a?x=1#frag%20<script>alert('x')</script>&\"q\"",
            "ERR_FAILED <b>boom</b>",
            -2,
        );
        assert!(uri.starts_with("data:text/html;charset=utf-8,"));
        let payload = uri.strip_prefix("data:text/html;charset=utf-8,").unwrap();
        assert!(!payload.contains('<'));
        assert!(!payload.contains('>'));
        assert!(!payload.contains('#'));
        assert!(!payload.contains('?'));
        assert!(!payload.contains('"'));
        assert!(!payload.contains('\''));
        let expected_url = escape_html("https://example.invalid/a?x=1#frag%20<script>alert('x')</script>&\"q\"");
        let expected_err = escape_html("ERR_FAILED <b>boom</b>");
        assert!(payload.contains(&percent_encode_utf8(&expected_url)));
        assert!(payload.contains(&percent_encode_utf8(&expected_err)));
        assert!(!expected_url.contains("<script>"));
        assert!(!expected_err.contains("<b>"));
    }
}
