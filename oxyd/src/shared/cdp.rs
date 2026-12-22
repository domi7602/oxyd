//! Privater CDP-Endpunkt auf einem Unix-Socket.
//!
//! CEF 158 bietet keinen Unix-Socket fuer seinen Remote-Debugging-Server. Statt
//! eines ungeschuetzten Loopback-Ports nutzt dieses Modul die in-process
//! DevTools-API von CefBrowserHost. Ein kleiner HTTP-/WebSocket-Server bildet
//! darauf die von oxyd-cli benutzten `/json/*`- und DevTools-Endpunkte ab.

use cef::*;

#[cfg(unix)]
mod unix {
    use super::*;
    use base64::Engine as _;
    use cef::Value as CefValue;
    use serde_json::{Value, json};
    use sha1::{Digest, Sha1};
    use std::collections::{BTreeMap, HashMap};
    use std::fs;
    use std::io::{Read, Write};
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{LazyLock, Mutex};
    use std::time::{Duration, Instant};
    use tungstenite::protocol::Role;
    use tungstenite::{Message, WebSocket};

    static ENABLED: AtomicBool = AtomicBool::new(false);
    static NEXT_CLIENT: AtomicU64 = AtomicU64::new(1);
    static SOCKET_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

    struct BrowserEntry {
        browser: Browser,
        title: String,
        url: String,
        _registration: Option<Registration>,
    }

    struct Client {
        browser_id: i32,
        sender: Sender<Value>,
    }

    static BROWSERS: LazyLock<Mutex<BTreeMap<i32, BrowserEntry>>> =
        LazyLock::new(|| Mutex::new(BTreeMap::new()));
    static CLIENTS: LazyLock<Mutex<HashMap<u64, Client>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    // (browser_id, interne CEF-Message-ID) -> (client_id, externe CDP-ID)
    type PendingMap = HashMap<(i32, i32), (u64, Value)>;

    struct EarlyResult {
        browser_id: i32,
        message_id: i32,
        success: i32,
        result: Option<Vec<u8>>,
        created: Instant,
    }

    #[derive(Default)]
    struct ResultState {
        pending: PendingMap,
        early: Vec<EarlyResult>,
    }

    static RESULTS: LazyLock<Mutex<ResultState>> =
        LazyLock::new(|| Mutex::new(ResultState::default()));
    static EXECUTING: LazyLock<Mutex<HashMap<i32, usize>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn take_pending(browser_id: i32, message_id: i32) -> Option<(u64, Value)> {
        lock(&RESULTS).pending.remove(&(browser_id, message_id))
    }

    fn retain_pending_browser(browser_id: i32) {
        let mut state = lock(&RESULTS);
        state
            .pending
            .retain(|(pending_browser, _), _| *pending_browser != browser_id);
        state.early.retain(|early| early.browser_id != browser_id);
    }

    fn retain_pending_client(client_id: u64) {
        lock(&RESULTS)
            .pending
            .retain(|_, (pending_client, _)| *pending_client != client_id);
    }

    fn buffer_early(result: EarlyResult) {
        let mut state = lock(&RESULTS);
        let now = Instant::now();
        state
            .early
            .retain(|early| now.duration_since(early.created) < Duration::from_secs(30));
        state.early.push(result);
    }

    fn begin_execute(browser_id: i32) {
        *lock(&EXECUTING).entry(browser_id).or_default() += 1;
    }

    fn end_execute(browser_id: i32) {
        let mut executing = lock(&EXECUTING);
        if let Some(count) = executing.get_mut(&browser_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                executing.remove(&browser_id);
            }
        }
    }

    fn is_executing(browser_id: i32) -> bool {
        lock(&EXECUTING)
            .get(&browser_id)
            .is_some_and(|count| *count > 0)
    }

    fn finish_pending(
        browser_id: i32,
        message_id: i32,
        client_id: u64,
        external_id: Value,
    ) -> Option<EarlyResult> {
        let mut state = lock(&RESULTS);
        if let Some(index) = state
            .early
            .iter()
            .position(|early| early.browser_id == browser_id && early.message_id == message_id)
        {
            return Some(state.early.remove(index));
        }
        state
            .pending
            .insert((browser_id, message_id), (client_id, external_id));
        None
    }

    pub fn socket_path(port: u16) -> PathBuf {
        if let Some(path) = std::env::var_os("OXYD_AGENT_SOCKET").filter(|value| !value.is_empty())
        {
            return PathBuf::from(path);
        }
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| PathBuf::from(home).join(".cache"))
                    .unwrap_or_else(std::env::temp_dir)
            });
        base.join("oxyd").join(format!("cdp-{port}.sock"))
    }

    fn requested_port(cl: &CommandLine) -> Option<u16> {
        std::env::var("OXYD_AGENT_PORT")
            .ok()
            .and_then(|value| value.parse::<u16>().ok())
            .or_else(|| {
                let value = CefString::from(&cl.switch_value(Some(&CefString::from("agent-port"))))
                    .to_string();
                value.parse::<u16>().ok()
            })
            .or_else(|| {
                // Legacy: native CEF-Port-Wünsche werden auf den Socket abgebildet.
                let value = CefString::from(
                    &cl.switch_value(Some(&CefString::from("remote-debugging-port"))),
                )
                .to_string();
                value.parse::<u16>().ok()
            })
            .or_else(|| {
                std::env::var_os("OXYD_AGENT_SOCKET")
                    .filter(|value| !value.is_empty())
                    .map(|_| 9222)
            })
    }

    pub fn configure(cl: &mut CommandLine) {
        // Kein TCP-/Pipe-Backend offen lassen, auch wenn native CEF-Switches
        // übergeben wurden. Der öffentliche Agent-Zugriff läuft nur über den Socket.
        cl.remove_switch(Some(&CefString::from("remote-debugging-port")));
        cl.remove_switch(Some(&CefString::from("remote-debugging-pipe")));

        let Some(port) = requested_port(cl) else {
            return;
        };
        if port == 0 {
            eprintln!("Oxyd: Agent-Port 0 ist nicht unterstützt; bitte einen festen Port wählen.");
            return;
        }
        let path = socket_path(port);
        match start(&path) {
            Ok(()) => println!("agent steering active: CDP on unix:{}", path.display()),
            Err(error) => eprintln!(
                "Oxyd: CDP-Socket {} nicht verfügbar: {error}",
                path.display()
            ),
        }
    }

    fn prepare_socket_path(path: &Path, private_parent: bool) -> std::io::Result<()> {
        if path.as_os_str().len() >= 100 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "CDP-Socket-Pfad ist zu lang",
            ));
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
            if private_parent {
                let metadata = fs::metadata(parent)?;
                if metadata.uid() != unsafe { libc::getuid() } {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "CDP-Socket-Verzeichnis gehört einem anderen Benutzer",
                    ));
                }
                fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
            }
        }
        match fs::symlink_metadata(path) {
            Ok(metadata) => {
                if !metadata.file_type().is_socket() || metadata.uid() != unsafe { libc::getuid() }
                {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "bestehender CDP-Pfad ist kein privater Socket",
                    ));
                }
                if UnixStream::connect(path).is_ok() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AddrInUse,
                        "CDP-Socket wird bereits benutzt",
                    ));
                }
                fs::remove_file(path)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(())
    }

    fn start(path: &Path) -> std::io::Result<()> {
        let explicit = std::env::var_os("OXYD_AGENT_SOCKET")
            .filter(|value| !value.is_empty())
            .is_some();
        prepare_socket_path(path, !explicit)?;
        let old_umask = unsafe { libc::umask(0o077) };
        let bind_result = UnixListener::bind(path);
        unsafe { libc::umask(old_umask) };
        let listener = bind_result?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        *lock(&SOCKET_PATH) = Some(path.to_path_buf());
        ENABLED.store(true, Ordering::Release);
        std::thread::Builder::new()
            .name("oxyd-cdp".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { continue };
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                    std::thread::spawn(move || handle_connection(stream));
                }
            })?;
        Ok(())
    }

    pub fn active() -> bool {
        ENABLED.load(Ordering::Acquire)
    }

    pub fn register_browser(browser: &Browser) {
        if !active() {
            return;
        }
        let url = browser
            .main_frame()
            .map(|frame| CefString::from(&frame.url()).to_string())
            .unwrap_or_else(|| "about:blank".into());
        let registration = browser
            .host()
            .and_then(|host| host.add_dev_tools_message_observer(Some(&mut CdpObserver::new())));
        lock(&BROWSERS).insert(
            browser.identifier(),
            BrowserEntry {
                browser: browser.clone(),
                title: "Oxyd".into(),
                url,
                _registration: registration,
            },
        );
    }

    pub fn unregister_browser(browser: &Browser) {
        let id = browser.identifier();
        lock(&BROWSERS).remove(&id);
        let clients: Vec<u64> = lock(&CLIENTS)
            .iter()
            .filter_map(|(client_id, client)| (client.browser_id == id).then_some(*client_id))
            .collect();
        for client_id in clients {
            unregister_client(client_id);
        }
        retain_pending_browser(id);
    }

    pub fn update_url(browser: &Browser, url: &str) {
        if !active() {
            return;
        }
        if let Some(entry) = lock(&BROWSERS).get_mut(&browser.identifier()) {
            entry.url = url.to_owned();
        }
    }

    pub fn update_title(browser: &Browser, title: &str) {
        if !active() {
            return;
        }
        if let Some(entry) = lock(&BROWSERS).get_mut(&browser.identifier()) {
            entry.title = if title.is_empty() { "Oxyd" } else { title }.to_owned();
        }
    }

    fn target_json(id: i32, entry: &BrowserEntry) -> Value {
        json!({
            "id": id.to_string(),
            "type": "page",
            "title": entry.title,
            "url": entry.url,
            "webSocketDebuggerUrl": format!("ws://oxyd/devtools/page/{id}"),
            "devtoolsFrontendUrl": "",
        })
    }

    pub fn targets() -> Vec<Value> {
        lock(&BROWSERS)
            .iter()
            .map(|(id, entry)| target_json(*id, entry))
            .collect()
    }

    fn send_to_client(client_id: u64, message: Value) {
        if let Some(client) = lock(&CLIENTS).get(&client_id) {
            let _ = client.sender.send(message);
        }
    }

    fn register_client(browser_id: i32) -> (u64, Receiver<Value>) {
        let client_id = NEXT_CLIENT.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::channel();
        lock(&CLIENTS).insert(client_id, Client { browser_id, sender });
        (client_id, receiver)
    }

    fn unregister_client(client_id: u64) {
        lock(&CLIENTS).remove(&client_id);
        retain_pending_client(client_id);
    }

    fn send_method_result(client_id: u64, external_id: Value, success: i32, result: Option<&[u8]>) {
        if std::env::var_os("OXYD_CDP_DEBUG").is_some() {
            eprintln!("CDP reply client={client_id} id={external_id} success={success}");
        }
        let value = result
            .and_then(|bytes| serde_json::from_slice(bytes).ok())
            .unwrap_or_else(|| json!({}));
        let response = if success != 0 {
            json!({"id": external_id, "result": value})
        } else {
            json!({
                "id": external_id,
                "error": {
                    "code": -32000,
                    "message": value.get("message").and_then(Value::as_str).unwrap_or("CDP-Methode fehlgeschlagen"),
                }
            })
        };
        send_to_client(client_id, response);
    }

    wrap_dev_tools_message_observer! {
        struct CdpObserver;
        impl DevToolsMessageObserver {
            fn on_dev_tools_method_result(
                &self,
                browser: Option<&mut Browser>,
                message_id: i32,
                success: i32,
                result: Option<&[u8]>,
            ) {
                let Some(browser) = browser else { return };
                if std::env::var_os("OXYD_CDP_DEBUG").is_some() {
                    eprintln!("CDP result browser={} id={message_id} success={success}", browser.identifier());
                }
                if let Some((client_id, external_id)) =
                    take_pending(browser.identifier(), message_id)
                {
                    send_method_result(client_id, external_id, success, result);
                } else if is_executing(browser.identifier()) {
                    // ExecuteDevToolsMethod can invoke the observer before it
                    // returns the assigned ID. Buffer such early results.
                    buffer_early(EarlyResult {
                        browser_id: browser.identifier(),
                        message_id,
                        success,
                        result: result.map(|bytes| bytes.to_vec()),
                        created: Instant::now(),
                    });
                }
            }

            fn on_dev_tools_event(
                &self,
                browser: Option<&mut Browser>,
                method: Option<&CefString>,
                params: Option<&[u8]>,
            ) {
                let (Some(browser), Some(method)) = (browser, method) else { return };
                let params = params
                    .and_then(|bytes| serde_json::from_slice(bytes).ok())
                    .unwrap_or_else(|| json!({}));
                let message = json!({
                    "method": method.to_string(),
                    "params": params,
                });
                let clients: Vec<Sender<Value>> = lock(&CLIENTS)
                    .iter()
                    .filter(|(_, client)| client.browser_id == browser.identifier())
                    .map(|(_, client)| client.sender.clone())
                    .collect();
                for sender in clients {
                    let _ = sender.send(message.clone());
                }
            }
        }
    }

    fn cef_value(value: &Value) -> Option<CefValue> {
        let target = value_create()?;
        match value {
            Value::Null => {
                target.set_null();
            }
            Value::Bool(value) => {
                target.set_bool(i32::from(*value));
            }
            Value::Number(value) => {
                if let Some(value) = value.as_i64().and_then(|value| i32::try_from(value).ok()) {
                    target.set_int(value);
                } else if let Some(value) = value.as_f64() {
                    target.set_double(value);
                } else {
                    target.set_double(0.0);
                }
            }
            Value::String(value) => {
                target.set_string(Some(&CefString::from(value.as_str())));
            }
            Value::Array(values) => {
                let mut list = list_value_create()?;
                for (index, value) in values.iter().enumerate() {
                    list.set_value(index, cef_value(value).as_mut());
                }
                target.set_list(Some(&mut list));
            }
            Value::Object(values) => {
                let mut dictionary = dictionary_value_create()?;
                for (key, value) in values {
                    dictionary.set_value(
                        Some(&CefString::from(key.as_str())),
                        cef_value(value).as_mut(),
                    );
                }
                target.set_dictionary(Some(&mut dictionary));
            }
        }
        Some(target)
    }

    fn cef_params(value: &Value) -> Option<DictionaryValue> {
        let dictionary = dictionary_value_create()?;
        if let Some(values) = value.as_object() {
            for (key, value) in values {
                dictionary.set_value(
                    Some(&CefString::from(key.as_str())),
                    cef_value(value).as_mut(),
                );
            }
        }
        Some(dictionary)
    }

    wrap_task! {
        struct ExecuteMethod {
            browser_id: i32,
            client_id: u64,
            request: Value,
        }
        impl Task {
            fn execute(&self) {
                let Some(browser) = lock(&BROWSERS).get(&self.browser_id).map(|entry| entry.browser.clone()) else {
                    let _ = lock(&CLIENTS).get(&self.client_id).map(|client| {
                        client.sender.send(json!({
                            "id": self.request.get("id").cloned().unwrap_or(Value::Null),
                            "error": {"code": -32000, "message": "Target nicht mehr vorhanden"},
                        }))
                    });
                    return;
                };
                let Some(host) = browser.host() else { return };
                let Some(method) = self.request.get("method").and_then(Value::as_str) else { return };
                let Some(mut params) = cef_params(self.request.get("params").unwrap_or(&json!({}))) else {
                    return;
                };
                let external_id = self.request.get("id").cloned().unwrap_or(Value::Null);
                if std::env::var_os("OXYD_CDP_DEBUG").is_some() {
                    eprintln!("CDP send {method} browser={}", self.browser_id);
                }
                begin_execute(self.browser_id);
                let assigned = host.execute_dev_tools_method(
                    0,
                    Some(&CefString::from(method)),
                    Some(&mut params),
                );
                if std::env::var_os("OXYD_CDP_DEBUG").is_some() {
                    eprintln!("CDP assigned {assigned} ({method})");
                }
                if assigned == 0 {
                    end_execute(self.browser_id);
                    send_to_client(self.client_id, json!({
                        "id": external_id,
                        "error": {"code": -32000, "message": "CDP-Methode wurde abgelehnt"},
                    }));
                    return;
                }
                let early = finish_pending(
                    self.browser_id,
                    assigned,
                    self.client_id,
                    external_id.clone(),
                );
                end_execute(self.browser_id);
                if let Some(early) = early {
                    send_method_result(
                        self.client_id,
                        external_id,
                        early.success,
                        early.result.as_deref(),
                    );
                }
            }
        }
    }

    struct HttpRequest {
        method: String,
        path: String,
        headers: HashMap<String, String>,
    }

    fn read_http_request(stream: &mut UnixStream) -> std::io::Result<HttpRequest> {
        let mut bytes = Vec::new();
        let mut byte = [0u8; 1];
        while bytes.len() < 16 * 1024 {
            let count = stream.read(&mut byte)?;
            if count == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "unvollständiger HTTP-Kopf",
                ));
            }
            bytes.push(byte[0]);
            if bytes.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut lines = text.split("\r\n");
        let request_line = lines.next().unwrap_or_default();
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or_default().to_owned();
        let path = parts.next().unwrap_or_default().to_owned();
        let mut headers = HashMap::new();
        for line in lines {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
        Ok(HttpRequest {
            method,
            path,
            headers,
        })
    }

    fn write_http(
        stream: &mut UnixStream,
        status: u16,
        content_type: &str,
        body: &[u8],
    ) -> std::io::Result<()> {
        let reason = match status {
            200 => "OK",
            400 => "Bad Request",
            404 => "Not Found",
            405 => "Method Not Allowed",
            500 => "Internal Server Error",
            _ => "Error",
        };
        write!(
            stream,
            "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )?;
        stream.write_all(body)?;
        stream.flush()
    }

    fn json_response(stream: &mut UnixStream, status: u16, value: &Value) -> std::io::Result<()> {
        let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
        write_http(stream, status, "application/json; charset=utf-8", &body)
    }

    fn handle_connection(mut stream: UnixStream) {
        let request = match read_http_request(&mut stream) {
            Ok(request) => request,
            Err(_) => return,
        };
        if request
            .headers
            .get("upgrade")
            .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
        {
            if request.path.starts_with("/devtools/page/") {
                handle_page_websocket(stream, request);
            } else if request.path.starts_with("/devtools/browser/") {
                handle_browser_websocket(stream, request);
            }
            return;
        }
        let _ = handle_http(&mut stream, request);
    }

    fn handle_http(stream: &mut UnixStream, request: HttpRequest) -> std::io::Result<()> {
        let path = request.path.split('?').next().unwrap_or(&request.path);
        match (request.method.as_str(), path) {
            ("GET", "/json/version") => {
                let socket = lock(&SOCKET_PATH).clone().unwrap_or_default();
                json_response(
                    stream,
                    200,
                    &json!({
                        "Browser": "Oxyd",
                        "Protocol-Version": "1.3",
                        "webSocketDebuggerUrl": "ws://oxyd/devtools/browser/browser",
                        "oxydSocket": socket.to_string_lossy(),
                    }),
                )
            }
            ("GET", "/json/list") => json_response(stream, 200, &Value::Array(targets())),
            ("PUT", "/json/new") => {
                let before: HashMap<i32, ()> = lock(&BROWSERS).keys().map(|id| (*id, ())).collect();
                if post_task(
                    ThreadId::UI,
                    Some(&mut CreateTargetTask::new("about:blank".into())),
                ) == 0
                {
                    return json_response(stream, 500, &json!({"error": "UI-Task nicht planbar"}));
                }
                let deadline = Instant::now() + Duration::from_secs(3);
                while Instant::now() < deadline {
                    let new_target = lock(&BROWSERS).iter().find_map(|(id, entry)| {
                        (!before.contains_key(id)).then(|| target_json(*id, entry))
                    });
                    if let Some(target) = new_target {
                        return json_response(stream, 200, &target);
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                json_response(
                    stream,
                    500,
                    &json!({"error": "Target wurde nicht angelegt"}),
                )
            }
            ("GET", path) if path.strip_prefix("/json/close/").is_some() => {
                let id = path.strip_prefix("/json/close/").unwrap_or_default();
                if let Ok(id) = id.parse::<i32>() {
                    let browser = lock(&BROWSERS).get(&id).map(|entry| entry.browser.clone());
                    if let Some(browser) = browser {
                        post_task(ThreadId::UI, Some(&mut CloseTargetTask::new(browser)));
                    }
                }
                json_response(stream, 200, &json!({}))
            }
            ("GET", "/json/new") => write_http(
                stream,
                405,
                "text/plain; charset=utf-8",
                b"Method Not Allowed",
            ),
            _ => json_response(stream, 404, &json!({"error": "not found"})),
        }
    }

    wrap_task! {
        struct CreateTargetTask { url: String }
        impl Task {
            fn execute(&self) {
                super::super::chrome::new_tab(&self.url);
            }
        }
    }

    wrap_task! {
        struct CloseTargetTask { browser: Browser }
        impl Task {
            fn execute(&self) {
                if let Some(host) = self.browser.host() {
                    host.close_browser(0);
                }
            }
        }
    }

    wrap_task! {
        struct CloseAllTask;
        impl Task {
            fn execute(&self) {
                super::super::simple_handler::close_all_browsers(true);
            }
        }
    }

    fn websocket_accept(
        stream: &mut UnixStream,
        request: &HttpRequest,
    ) -> std::io::Result<WebSocket<UnixStream>> {
        let key = request.headers.get("sec-websocket-key").ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "WebSocket-Key fehlt")
        })?;
        let mut hash = Sha1::new();
        hash.update(key.as_bytes());
        hash.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
        let accept = base64::engine::general_purpose::STANDARD.encode(hash.finalize());
        write!(
            stream,
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        )?;
        stream.flush()?;
        Ok(WebSocket::from_raw_socket(
            stream.try_clone()?,
            Role::Server,
            None,
        ))
    }

    fn handle_page_websocket(stream: UnixStream, request: HttpRequest) {
        let Some(id) = request
            .path
            .strip_prefix("/devtools/page/")
            .and_then(|value| value.parse::<i32>().ok())
        else {
            return;
        };
        if !lock(&BROWSERS).contains_key(&id) {
            return;
        }
        let mut stream = stream;
        let Ok(mut websocket) = websocket_accept(&mut stream, &request) else {
            return;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
        let (client_id, receiver) = register_client(id);
        loop {
            while let Ok(message) = receiver.try_recv() {
                if websocket.send(Message::Text(message.to_string())).is_err() {
                    unregister_client(client_id);
                    return;
                }
            }
            match websocket.read() {
                Ok(Message::Text(text)) => {
                    let Ok(request) = serde_json::from_str(&text) else {
                        continue;
                    };
                    post_task(
                        ThreadId::UI,
                        Some(&mut ExecuteMethod::new(id, client_id, request)),
                    );
                }
                Ok(Message::Binary(text)) => {
                    let Ok(request) = serde_json::from_slice(&text) else {
                        continue;
                    };
                    post_task(
                        ThreadId::UI,
                        Some(&mut ExecuteMethod::new(id, client_id, request)),
                    );
                }
                Ok(Message::Ping(payload)) => {
                    if websocket.send(Message::Pong(payload)).is_err() {
                        break;
                    }
                }
                Ok(Message::Pong(_)) => {}
                Ok(Message::Close(_)) => break,
                Ok(_) => {}
                Err(tungstenite::Error::Io(error))
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => break,
            }
        }
        unregister_client(client_id);
    }

    fn handle_browser_websocket(stream: UnixStream, request: HttpRequest) {
        let mut stream = stream;
        let Ok(mut websocket) = websocket_accept(&mut stream, &request) else {
            return;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
        loop {
            match websocket.read() {
                Ok(Message::Text(text)) => {
                    let Ok(request) = serde_json::from_str::<Value>(&text) else {
                        continue;
                    };
                    let id = request.get("id").cloned().unwrap_or(Value::Null);
                    let method = request
                        .get("method")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let response = match method {
                        "Browser.getVersion" => json!({
                            "id": id,
                            "result": {
                                "protocolVersion": "1.3",
                                "product": "Oxyd/CEF",
                                "revision": "0",
                                "userAgent": "Oxyd",
                                "jsVersion": "0",
                            }
                        }),
                        "Target.getTargets" => json!({
                            "id": id,
                            "result": {"targetInfos": targets()},
                        }),
                        "Browser.close" => {
                            post_task(ThreadId::UI, Some(&mut CloseAllTask::new()));
                            json!({"id": id, "result": {}})
                        }
                        _ => json!({
                            "id": id,
                            "error": {"code": -32601, "message": "Browser-Methode nicht unterstützt"},
                        }),
                    };
                    if websocket.send(Message::Text(response.to_string())).is_err() {
                        break;
                    }
                }
                Ok(Message::Binary(text)) => {
                    let Ok(request) = serde_json::from_slice::<Value>(&text) else {
                        continue;
                    };
                    let id = request.get("id").cloned().unwrap_or(Value::Null);
                    let method = request
                        .get("method")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let response = match method {
                        "Browser.getVersion" => json!({
                            "id": id,
                            "result": {
                                "protocolVersion": "1.3",
                                "product": "Oxyd/CEF",
                                "revision": "0",
                                "userAgent": "Oxyd",
                                "jsVersion": "0",
                            }
                        }),
                        "Target.getTargets" => json!({
                            "id": id,
                            "result": {"targetInfos": targets()},
                        }),
                        "Browser.close" => {
                            post_task(ThreadId::UI, Some(&mut CloseAllTask::new()));
                            json!({"id": id, "result": {}})
                        }
                        _ => json!({
                            "id": id,
                            "error": {"code": -32601, "message": "Browser-Methode nicht unterstützt"},
                        }),
                    };
                    if websocket.send(Message::Text(response.to_string())).is_err() {
                        break;
                    }
                }
                Ok(Message::Ping(payload)) => {
                    if websocket.send(Message::Pong(payload)).is_err() {
                        break;
                    }
                }
                Ok(Message::Pong(_)) => {}
                Ok(Message::Close(_)) => break,
                Ok(_) => {}
                Err(tungstenite::Error::Io(error))
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => break,
            }
        }
    }
}

#[cfg(unix)]
pub use unix::{active, configure, register_browser, unregister_browser, update_title, update_url};

#[cfg(not(unix))]
pub fn configure(cl: &mut CommandLine) {
    let port = std::env::var("OXYD_AGENT_PORT")
        .ok()
        .filter(|value| value.parse::<u16>().is_ok())
        .or_else(|| {
            let value =
                CefString::from(&cl.switch_value(Some(&CefString::from("agent-port")))).to_string();
            value.parse::<u16>().is_ok().then_some(value)
        });
    if let Some(port) = port {
        if port.parse::<u16>().unwrap_or(0) == 0 {
            eprintln!("Oxyd: Agent-Port 0 ist nicht unterstützt; bitte einen festen Port wählen.");
            return;
        }
        cl.append_switch_with_value(
            Some(&CefString::from("remote-debugging-port")),
            Some(&CefString::from(port.as_str())),
        );
        println!("agent steering active: CDP on 127.0.0.1:{port}");
    }
}

#[cfg(not(unix))]
pub fn active() -> bool {
    false
}

#[cfg(not(unix))]
pub fn register_browser(_browser: &Browser) {}

#[cfg(not(unix))]
pub fn unregister_browser(_browser: &Browser) {}

#[cfg(not(unix))]
pub fn update_url(_browser: &Browser, _url: &str) {}

#[cfg(not(unix))]
pub fn update_title(_browser: &Browser, _title: &str) {}
