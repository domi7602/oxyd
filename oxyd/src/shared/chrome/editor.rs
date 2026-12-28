//! Integrierter Editor für lokale Markdown- und Textdateien.
//!
//! Datei-Navigationen werden vor dem Laden abgefangen und durch eine interne
//! Editor-Seite ersetzt. Der Inhalt wird beim Speichern über den CEF-Message-
//! Router an Rust übergeben. Tokenprüfung und Frame-Prüfung verhindern, dass
//! Webseiten Dateien schreiben können.
use super::dialogs::{self, DialogResult, ModalSpec};
use super::{active, theme};
use cef::wrapper::message_router::{
    BrowserSideCallback, BrowserSideHandler, BrowserSideRouter, MessageRouterBrowserSide,
    MessageRouterBrowserSideHandlerCallbacks, MessageRouterConfig, MessageRouterRendererSide,
    RendererSideRouter,
};
use cef::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static EDITOR: String = super::super::html_data_url(
        &theme::chrome_html(include_str!("../../../resources/editor.html"))
    );
    // Tokens bleiben für die Browser-History erhalten, auch nachdem das
    // zugehörige Dokument den Tab verlassen hat.
    static TOKEN_PATHS: RefCell<HashMap<String, PathBuf>> = RefCell::new(HashMap::new());
    static DOCUMENTS: RefCell<HashMap<i32, Document>> = RefCell::new(HashMap::new());
    static RENDERED: RefCell<HashMap<i32, u64>> = RefCell::new(HashMap::new());
    static NAVIGATION: RefCell<HashMap<i32, u64>> = RefCell::new(HashMap::new());
    static CONFIRMED_NAVIGATION: RefCell<HashMap<i32, (String, Instant)>> = RefCell::new(HashMap::new());
    static CONFIRMED_CLOSE: RefCell<HashSet<i32>> = RefCell::new(HashSet::new());
    static PROMPTING: RefCell<HashSet<i32>> = RefCell::new(HashSet::new());
    static RELOAD_PENDING: RefCell<HashMap<i32, (String, Instant)>> = RefCell::new(HashMap::new());
    static RELOAD_STARTED: RefCell<HashMap<i32, ()>> = RefCell::new(HashMap::new());
    static RELOAD_BROWSING: RefCell<HashMap<i32, ()>> = RefCell::new(HashMap::new());
    static NEXT_TOKEN: Cell<u64> = const { Cell::new(1) };
    static NEXT_INSTANCE: Cell<u64> = const { Cell::new(1) };
    static NEXT_NAVIGATION: Cell<u64> = const { Cell::new(1) };
}

static BROWSER_ROUTER: OnceLock<Arc<BrowserSideRouter>> = OnceLock::new();
static RENDERER_ROUTER: OnceLock<Arc<RendererSideRouter>> = OnceLock::new();

#[derive(Clone)]
struct Document {
    token: String,
    instance: String,
    path: PathBuf,
    content: String,
    saved_hash: Option<[u8; 32]>,
    crlf: bool,
    dirty: bool,
    error: Option<String>,
    revision: u64,
}

#[derive(Debug)]
enum ReadError {
    TooLarge,
    NotRegular,
    Io(io::Error),
}

impl ReadError {
    fn message(&self) -> String {
        match self {
            Self::TooLarge => {
                "Die Datei ist größer als 16 MiB und wird nicht im Editor geöffnet.".to_owned()
            }
            Self::NotRegular => {
                "Die Datei ist keine reguläre Datei und wird nicht im Editor geöffnet.".to_owned()
            }
            Self::Io(error) => format!("Datei konnte nicht gelesen werden: {error}"),
        }
    }
}

fn router_config() -> MessageRouterConfig {
    MessageRouterConfig {
        js_query_function: "oxydEditorQuery".into(),
        js_cancel_function: "oxydEditorQueryCancel".into(),
        ..Default::default()
    }
}

pub(crate) fn browser_router() -> Arc<BrowserSideRouter> {
    BROWSER_ROUTER
        .get_or_init(|| {
            let router = BrowserSideRouter::new(router_config());
            router.add_handler(Arc::new(EditorQueryHandler), false);
            router
        })
        .clone()
}

pub(crate) fn renderer_router() -> Arc<RendererSideRouter> {
    RENDERER_ROUTER
        .get_or_init(|| RendererSideRouter::new(router_config()))
        .clone()
}

pub(crate) fn on_before_browse(browser: Option<&mut Browser>, frame: Option<&mut Frame>) {
    browser_router().on_before_browse(browser.cloned(), frame.cloned());
}

pub(crate) fn on_before_close(browser: Option<&mut Browser>) {
    browser_router().on_before_close(browser.cloned());
}

pub(crate) fn on_render_process_terminated(browser: Option<&mut Browser>) {
    let id = browser.as_ref().map(|browser| browser.identifier());
    browser_router().on_render_process_terminated(browser.cloned());
    if let Some(id) = id {
        RENDERED.with_borrow_mut(|rendered| {
            rendered.remove(&id);
        });
    }
}

pub(crate) fn on_process_message_received(
    browser: Option<&mut Browser>,
    frame: Option<&mut Frame>,
    source_process: ProcessId,
    message: Option<&mut ProcessMessage>,
) -> bool {
    browser_router().on_process_message_received(
        browser.cloned(),
        frame.cloned(),
        source_process,
        message.cloned(),
    )
}

struct EditorQueryHandler;

impl BrowserSideHandler for EditorQueryHandler {
    fn on_query_str(
        &self,
        browser: Option<Browser>,
        frame: Option<Frame>,
        _query_id: i64,
        request: &str,
        _persistent: bool,
        callback: Arc<Mutex<dyn BrowserSideCallback>>,
    ) -> bool {
        let (Some(browser), Some(frame)) = (browser, frame) else {
            return false;
        };
        if frame.is_main() == 0 {
            return false;
        }
        let current = CefString::from(&frame.url()).to_string();
        if identify(&current).is_none() {
            return false;
        }
        let Ok(value) = serde_json::from_str::<Value>(request) else {
            callback
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .failure(1, "Ungültige Editor-Anfrage.");
            return true;
        };
        let Some(token) = value.get("token").and_then(Value::as_str) else {
            callback.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).failure(1, "Editor-Token fehlt.");
            return true;
        };
        if identify(&current).as_deref() != Some(token) {
            callback
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .failure(1, "Editor-Token passt nicht.");
            return true;
        }
        let id = browser.identifier();
        let Some(instance) = value.get("instance").and_then(Value::as_str) else {
            callback.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).failure(1, "Editor-Instanz fehlt.");
            return true;
        };
        let instance_matches = DOCUMENTS.with_borrow(|documents| {
            documents
                .get(&id)
                .is_some_and(|document| document.instance == instance)
        });
        if !instance_matches {
            callback
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .failure(1, "Editor-Instanz passt nicht.");
            return true;
        }
        match value.get("action").and_then(Value::as_str) {
            Some("dirty") => {
                let dirty = value.get("value").and_then(Value::as_bool).unwrap_or(false);
                DOCUMENTS.with_borrow_mut(|documents| {
                    if let Some(document) = documents.get_mut(&id) {
                        document.dirty = dirty;
                    }
                });
                callback.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).success_str("ok");
            }
            Some("reload") => {
                let dirty = value.get("dirty").and_then(Value::as_bool).unwrap_or(false);
                DOCUMENTS.with_borrow_mut(|documents| {
                    if let Some(document) = documents.get_mut(&id) {
                        document.dirty = dirty;
                    }
                });
                let allowed = confirm_reload(&browser);
                callback.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).success_str("ok");
                if allowed {
                    browser.reload();
                }
            }
            Some("save") => {
                let Some(content) = value.get("content").and_then(Value::as_str) else {
                    callback.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).failure(1, "Dateiinhalt fehlt.");
                    return true;
                };
                let path = DOCUMENTS.with_borrow(|documents| {
                    documents.get(&id).map(|document| document.path.clone())
                });
                let Some(path) = path else {
                    callback
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .failure(1, "Editor-Dokument nicht gefunden.");
                    return true;
                };
                match save_document(id, token, &path, content) {
                    Ok(()) => callback.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).success_str("ok"),
                    Err(error) => callback.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).failure(1, &error),
                }
            }
            Some("saveas") => {
                let Some(content) = value.get("content").and_then(Value::as_str) else {
                    callback
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .failure(1, "Dateiinhalt fehlt.");
                    return true;
                };
                let default = DOCUMENTS.with_borrow(|documents| {
                    documents
                        .get(&id)
                        .and_then(|document| document.path.file_name())
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "Notiz.md".to_owned())
                });
                let token = token.to_owned();
                let content = content.to_owned();
                super::for_browser(id, || {
                    dialogs::save_file(
                        "Datei speichern unter",
                        &default,
                        &[".md", ".markdown", ".txt"],
                        move |picked| {
                            let Some(path) = picked else {
                                callback
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                                    .failure(1, "Speichern abgebrochen.");
                                return;
                            };
                            match super::for_browser(id, || {
                                save_document(id, &token, &path, &content)
                            }) {
                                Ok(()) => callback
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                                    .success_str("ok"),
                                Err(error) => callback
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                                    .failure(1, &error),
                            }
                        },
                    );
                });
            }
            _ => callback
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .failure(1, "Unbekannte Editor-Aktion."),
        }
        true
    }
}

fn hash_bytes(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn read_bounded(path: &Path) -> Result<Vec<u8>, ReadError> {
    let metadata = fs::metadata(path).map_err(ReadError::Io)?;
    if !metadata.is_file() {
        return Err(ReadError::NotRegular);
    }
    if metadata.len() > MAX_FILE_BYTES as u64 {
        return Err(ReadError::TooLarge);
    }
    let file = File::open(path).map_err(ReadError::Io)?;
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(ReadError::Io)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(ReadError::TooLarge);
    }
    Ok(bytes)
}

fn read_document(path: &Path) -> Result<String, String> {
    let bytes = read_bounded(path).map_err(|error| error.message())?;
    String::from_utf8(bytes).map_err(|_| "Die Datei ist nicht UTF-8-kodiert.".to_owned())
}

fn replace_file(temp: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    let mut temp: Vec<u16> = temp.as_os_str().encode_wide().collect();
    let mut target: Vec<u16> = target.as_os_str().encode_wide().collect();
    temp.push(0);
    target.push(0);
    const MOVEFILE_REPLACE_EXISTING: u32 = 1;
    // SAFETY: both wide-string buffers remain alive for the call and are NUL terminated.
    let result = unsafe { MoveFileExW(temp.as_ptr(), target.as_ptr(), MOVEFILE_REPLACE_EXISTING) };
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn write_atomic(path: &Path, content: &[u8]) -> io::Result<()> {
    let target = if path.exists() {
        fs::canonicalize(path)?
    } else {
        path.to_owned()
    };
    let parent = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Dateiname fehlt"))?;
    let permissions = fs::metadata(&target)
        .ok()
        .map(|metadata| metadata.permissions());
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();

    for _ in 0..100 {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = parent.join(format!(
            ".{}.oxyd-{nonce}-{counter}.tmp",
            name.to_string_lossy()
        ));
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(mut file) => {
                let result = (|| {
                    file.write_all(content)?;
                    file.sync_all()?;
                    if let Some(permissions) = permissions.as_ref() {
                        file.set_permissions(permissions.clone())?;
                    }
                    drop(file);
                    replace_file(&temp, &target)
                })();
                if let Err(error) = result {
                    let _ = fs::remove_file(&temp);
                    return Err(error);
                }
                return Ok(());
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "Keine temporäre Datei verfügbar",
    ))
}

fn same_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn save_document(id: i32, token: &str, path: &Path, content: &str) -> Result<(), String> {
    if content.len() > MAX_FILE_BYTES {
        return Err("Die Datei ist zu groß, um sie zu speichern.".to_owned());
    }
    let document = DOCUMENTS.with_borrow(|documents| {
        documents.get(&id).map(|document| {
            (
                document.token.clone(),
                document.path.clone(),
                document.saved_hash,
                document.error.is_some(),
            )
        })
    });
    let Some((current_token, current_path, saved_hash, load_error)) = document else {
        return Err("Editor-Dokument nicht gefunden.".to_owned());
    };
    if current_token != token {
        return Err("Editor-Token passt nicht.".to_owned());
    }
    if load_error {
        return Err(
            "Die Datei konnte nicht geladen werden und wird nicht überschrieben.".to_owned(),
        );
    }
    if same_path(&current_path, path) {
        let Some(saved_hash) = saved_hash else {
            return Err("Der ursprüngliche Dateiinhalt ist nicht verfügbar.".to_owned());
        };
        let current = read_bounded(path).map_err(|error| error.message())?;
        if hash_bytes(&current) != saved_hash {
            return Err(
                "Die Datei wurde außerhalb von Oxyd geändert. Bitte neu laden oder „Speichern unter“ verwenden."
                    .to_owned(),
            );
        }
    }
    write_atomic(path, content.as_bytes())
        .map_err(|error| format!("Speichern fehlgeschlagen: {error}"))?;
    let saved_hash = hash_bytes(content.as_bytes());
    DOCUMENTS.with_borrow_mut(|documents| {
        if let Some(document) = documents.get_mut(&id) {
            document.path = path.to_owned();
            document.content = content.to_owned();
            document.saved_hash = Some(saved_hash);
            document.crlf = content.contains("\r\n");
            document.dirty = false;
            document.error = None;
            document.revision = document.revision.saturating_add(1);
        }
    });
    TOKEN_PATHS.with_borrow_mut(|paths| {
        paths.insert(token.to_owned(), path.to_owned());
    });
    refresh(id, false);
    if active()
        .and_then(|view| view.browser())
        .is_some_and(|browser| browser.identifier() == id)
        && let Some(url) = current_editor_url(id)
    {
        super::display_url(&url);
    }
    Ok(())
}

fn instance_for() -> String {
    let next = NEXT_INSTANCE.with(|counter| {
        let value = counter.get();
        counter.set(value + 1);
        value
    });
    format!("{:016x}", RandomState::new().hash_one(next))
}

fn token_for(path: &Path) -> String {
    let next = NEXT_TOKEN.with(|counter| {
        let value = counter.get();
        counter.set(value + 1);
        value
    });
    format!("{:016x}", RandomState::new().hash_one((next, path)))
}

fn editor_url(token: &str) -> String {
    EDITOR.with(|base| format!("{base}#editor-{token}"))
}

fn current_editor_url(id: i32) -> Option<String> {
    DOCUMENTS.with_borrow(|documents| {
        documents
            .get(&id)
            .map(|document| editor_url(&document.token))
    })
}

pub(super) fn identify(url: &str) -> Option<String> {
    let (base, fragment) = url.split_once('#')?;
    if !EDITOR.with(|editor| *editor == base) {
        return None;
    }
    let token = fragment.strip_prefix("editor-")?;
    TOKEN_PATHS.with_borrow(|paths| paths.contains_key(token).then(|| token.to_owned()))
}

pub(super) fn address(url: &str) -> Option<String> {
    let token = identify(url)?;
    TOKEN_PATHS.with_borrow(|paths| paths.get(&token).map(|path| path.display().to_string()))
}

pub(crate) fn path_for_url(url: &str) -> Option<PathBuf> {
    let token = identify(url)?;
    TOKEN_PATHS.with_borrow(|paths| paths.get(&token).cloned())
}

pub(crate) fn editable_path(url: &str) -> Option<PathBuf> {
    let parsed = url::Url::parse(url).ok()?;
    if parsed.scheme() != "file" {
        return None;
    }
    let path = parsed.to_file_path().ok()?;
    let extension = path.extension()?.to_string_lossy().to_ascii_lowercase();
    matches!(extension.as_str(), "md" | "markdown" | "txt").then_some(path)
}

pub(crate) fn should_intercept(url: &str) -> bool {
    !crate::shared::headless_active() && editable_path(url).is_some()
}

pub(crate) fn begin_navigation(browser: &Browser) {
    let next = NEXT_NAVIGATION.with(|counter| {
        let value = counter.get();
        counter.set(value + 1);
        value
    });
    NAVIGATION.with_borrow_mut(|navigation| {
        navigation.insert(browser.identifier(), next);
    });
}

pub(crate) fn intercept(browser: &Browser, url: &str) {
    let Some(path) = editable_path(url) else {
        return;
    };
    let generation =
        NAVIGATION.with_borrow(|navigation| navigation.get(&browser.identifier()).copied());
    let mut task = OpenEditorTask::new(browser.clone(), path, generation);
    post_task(ThreadId::UI, Some(&mut task));
}

fn open_in_browser(browser: &Browser, path: &Path) {
    let id = browser.identifier();
    DOCUMENTS.with_borrow_mut(|documents| {
        documents.remove(&id);
    });
    RENDERED.with_borrow_mut(|rendered| {
        rendered.remove(&id);
    });
    let token = token_for(path);
    TOKEN_PATHS.with_borrow_mut(|paths| {
        paths.insert(token.clone(), path.to_owned());
    });
    if let Some(frame) = browser.main_frame() {
        frame.load_url(Some(&CefString::from(editor_url(&token).as_str())));
    }
}

pub(crate) fn attach(browser: &Browser) {
    let id = browser.identifier();
    let Some(frame) = browser.main_frame() else {
        return;
    };
    let url = CefString::from(&frame.url()).to_string();
    let Some(token) = identify(&url) else {
        return;
    };
    if DOCUMENTS.with_borrow(|documents| {
        documents
            .get(&id)
            .is_some_and(|document| document.token == token)
    }) {
        return;
    }
    let Some(path) = TOKEN_PATHS.with_borrow(|paths| paths.get(&token).cloned()) else {
        return;
    };
    let (content, saved_hash, crlf, error) = match read_document(&path) {
        Ok(content) => {
            let crlf = content.contains("\r\n");
            let saved_hash = hash_bytes(content.as_bytes());
            (content, Some(saved_hash), crlf, None)
        }
        Err(error) => (String::new(), None, false, Some(error)),
    };
    RENDERED.with_borrow_mut(|rendered| {
        rendered.remove(&id);
    });
    DOCUMENTS.with_borrow_mut(|documents| {
        documents.insert(
            id,
            Document {
                token,
                instance: instance_for(),
                path,
                content,
                saved_hash,
                crlf,
                dirty: false,
                error,
                revision: 1,
            },
        );
    });
    refresh(id, false);
}

pub(crate) fn loaded(browser: &Browser) {
    let id = browser.identifier();
    let Some(url) = browser
        .main_frame()
        .map(|frame| CefString::from(&frame.url()).to_string())
    else {
        return;
    };
    let pending = RELOAD_PENDING.with_borrow(|pending| {
        pending
            .get(&id)
            .filter(|(_, at)| at.elapsed().as_secs() < 30)
            .map(|(target, _)| target.clone())
    });
    if let Some(target) = pending {
        if target == url {
            let started = RELOAD_STARTED.with_borrow(|started| started.contains_key(&id));
            if started {
                clear_reload(id);
                forget(id);
                attach(browser);
            }
            // Ein altes OnLoadEnd darf den Reload-Marker nicht verbrauchen.
            return;
        }
        clear_reload(id);
    }
    RELOAD_STARTED.with_borrow_mut(|started| {
        started.remove(&id);
    });
    refresh(id, true);
}

pub(crate) fn refresh_active() {
    if let Some(browser) = active().and_then(|view| view.browser()) {
        refresh(browser.identifier(), false);
    }
}

fn refresh(id: i32, force_content: bool) {
    let Some((state, url, revision)) = DOCUMENTS.with_borrow(|documents| {
        let document = documents.get(&id)?;
        let send_content = force_content
            || RENDERED.with_borrow(|rendered| rendered.get(&id).copied()) != Some(document.revision);
        let mut state = json!({
            "path": document.path.display().to_string(),
            "name": document.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "Unbenannt".into()),
            "markdown": document.path.extension().is_some_and(|extension| {
                matches!(extension.to_string_lossy().to_ascii_lowercase().as_str(), "md" | "markdown")
            }),
            "lineEnding": if document.crlf { "\r\n" } else { "\n" },
            "dirty": document.dirty,
            "error": document.error,
            "token": document.token,
            "instance": document.instance,
        });
        if send_content {
            state["content"] = json!(document.content);
        }
        Some((state, editor_url(&document.token), document.revision))
    }) else {
        return;
    };
    let send_content = state.get("content").is_some();
    let Some(view) = super::for_browser_view(id) else {
        return;
    };
    let Some(frame) = view.browser().and_then(|browser| browser.main_frame()) else {
        return;
    };
    if CefString::from(&frame.url()).to_string() != url {
        return;
    }
    let script = format!(
        "if (location.href === {}) window.renderEditor?.({state});",
        json!(url)
    );
    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
    if send_content {
        RENDERED.with_borrow_mut(|rendered| {
            rendered.insert(id, revision);
        });
    }
}

fn allow_unload(id: i32) {
    let Some(view) = super::for_browser_view(id) else {
        return;
    };
    let Some(frame) = view.browser().and_then(|browser| browser.main_frame()) else {
        return;
    };
    frame.execute_java_script(
        Some(&CefString::from("window.__oxydAllowUnload = true;")),
        None,
        0,
    );
}

#[derive(Clone)]
enum UnsavedAction {
    Close { path: PathBuf },
    Reload { current: String },
    Navigate { target: String },
}

wrap_task! {
    struct OpenEditorConfirmTask {
        id: i32,
        action: UnsavedAction,
    }
    impl Task {
        fn execute(&self) {
            show_unsaved_modal(self.id, self.action.clone());
        }
    }
}

wrap_task! {
    struct ReplayCloseTask {
        id: i32,
    }
    impl Task {
        fn execute(&self) {
            super::for_browser(self.id, || {
                if let Some(browser) = super::for_browser_view(self.id).and_then(|v| v.browser()) {
                    super::close_user_tab(&browser);
                }
            });
        }
    }
}

fn schedule_unsaved_prompt(id: i32, action: UnsavedAction) {
    let inserted = PROMPTING.with_borrow_mut(|prompting| prompting.insert(id));
    if !inserted {
        return;
    }
    let mut task = OpenEditorConfirmTask::new(id, action);
    if post_task(ThreadId::UI, Some(&mut task)) == 0 {
        PROMPTING.with_borrow_mut(|prompting| {
            prompting.remove(&id);
        });
    }
}

fn show_unsaved_modal(id: i32, action: UnsavedAction) {
    let still_pending = PROMPTING.with_borrow(|prompting| prompting.contains(&id))
        && DOCUMENTS.with_borrow(|documents| {
            documents.get(&id).is_some_and(|document| document.dirty)
        })
        && super::for_browser_view(id).is_some();
    if !still_pending {
        PROMPTING.with_borrow_mut(|prompting| {
            prompting.remove(&id);
        });
        return;
    }

    let message = match &action {
        UnsavedAction::Close { path } => format!(
            "„{}“ hat ungespeicherte Änderungen. Trotzdem schließen?",
            path.display()
        ),
        UnsavedAction::Reload { .. } => {
            "Die aktuelle Datei hat ungespeicherte Änderungen. Trotzdem neu laden?".to_owned()
        }
        UnsavedAction::Navigate { .. } => {
            "Die aktuelle Datei hat ungespeicherte Änderungen. Trotzdem fortfahren?".to_owned()
        }
    };
    let spec = ModalSpec::confirm(
        "Ungespeicherte Änderungen",
        message,
        "Verwerfen",
        "Abbrechen",
    );

    dialogs::show_modal(Some(id), spec, move |result| {
        PROMPTING.with_borrow_mut(|prompting| {
            prompting.remove(&id);
        });
        if !matches!(result, DialogResult::Submit(_)) {
            return;
        }
        let Some(view) = super::for_browser_view(id) else {
            return;
        };
        allow_unload(id);
        match action {
            UnsavedAction::Close { .. } => {
                CONFIRMED_CLOSE.with_borrow_mut(|confirmed| {
                    confirmed.insert(id);
                });
                let mut task = ReplayCloseTask::new(id);
                post_task(ThreadId::UI, Some(&mut task));
            }
            UnsavedAction::Reload { current } => {
                mark_reload(id, &current);
                if let Some(browser) = view.browser() {
                    browser.reload();
                }
            }
            UnsavedAction::Navigate { target } => {
                CONFIRMED_NAVIGATION.with_borrow_mut(|confirmed| {
                    confirmed.insert(id, (target.clone(), Instant::now()));
                });
                super::for_browser(id, || {
                    super::navigate(&view, &target);
                });
            }
        }
    });
}

pub(crate) fn confirm_close(id: i32) -> bool {
    if CONFIRMED_CLOSE.with_borrow(|confirmed| confirmed.contains(&id)) {
        return true;
    }
    let document = DOCUMENTS.with_borrow(|documents| {
        documents
            .get(&id)
            .map(|document| (document.dirty, document.path.clone()))
    });
    let Some((true, path)) = document else {
        return true;
    };
    schedule_unsaved_prompt(id, UnsavedAction::Close { path });
    false
}

pub(crate) fn confirm_reload(browser: &Browser) -> bool {
    let Some(frame) = browser.main_frame() else {
        return true;
    };
    // Ein neuer expliziter Reload darf nicht von einem alten, noch nicht
    // abgeschlossenen Reload-Marker übersprungen werden.
    // Ein zweiter expliziter Reload darf einen bereits laufenden Commit nicht
    // abbrechen oder dessen Cleanup-Marker löschen.
    if reload_active(browser.identifier()) {
        return false;
    }
    clear_reload(browser.identifier());
    let current = CefString::from(&frame.url()).to_string();
    confirm_navigation_inner(browser, &current, true)
}

pub(crate) fn confirm_navigation(browser: &Browser, target: &str) -> bool {
    confirm_navigation_inner(browser, target, false)
}

fn confirm_navigation_inner(browser: &Browser, target: &str, reload: bool) -> bool {
    let Some(frame) = browser.main_frame() else {
        return true;
    };
    let current = CefString::from(&frame.url()).to_string();
    let reload = reload || current == target;
    if identify(&current).is_none() {
        return true;
    }
    let id = browser.identifier();
    let already_confirmed = CONFIRMED_NAVIGATION.with_borrow(|confirmed| {
        confirmed
            .get(&id)
            .is_some_and(|(url, at)| url == target && at.elapsed().as_secs() < 5)
    });
    if already_confirmed && !reload {
        return true;
    }
    CONFIRMED_NAVIGATION.with_borrow_mut(|confirmed| {
        confirmed.remove(&id);
    });
    let dirty = DOCUMENTS
        .with_borrow(|documents| documents.get(&id).is_some_and(|document| document.dirty));
    let reload_confirmed = reload
        && RELOAD_PENDING.with_borrow(|pending| {
            pending
                .get(&id)
                .is_some_and(|(url, at)| url == target && at.elapsed().as_secs() < 30)
        });
    if reload_confirmed {
        // Der Reload wurde über den Editor-Router oder die Toolbar bereits
        // bestätigt. on_before_browse sieht denselben Zielaufruf erneut.
        RELOAD_BROWSING.with_borrow_mut(|browsing| {
            browsing.insert(id, ());
        });
        return true;
    }
    if !dirty {
        if reload {
            mark_reload(id, &current);
        }
        return true;
    }
    let action = if reload {
        UnsavedAction::Reload { current }
    } else {
        UnsavedAction::Navigate {
            target: target.to_owned(),
        }
    };
    schedule_unsaved_prompt(id, action);
    false
}

fn mark_reload(id: i32, url: &str) {
    RELOAD_PENDING.with_borrow_mut(|pending| {
        pending.insert(id, (url.to_owned(), Instant::now()));
    });
    RELOAD_STARTED.with_borrow_mut(|started| {
        started.remove(&id);
    });
    RELOAD_BROWSING.with_borrow_mut(|browsing| {
        browsing.remove(&id);
    });
}

fn reload_active(id: i32) -> bool {
    let pending = RELOAD_PENDING.with_borrow(|pending| {
        pending
            .get(&id)
            .is_some_and(|(_, at)| at.elapsed().as_secs() < 30)
    });
    pending
        && (RELOAD_STARTED.with_borrow(|started| started.contains_key(&id))
            || RELOAD_BROWSING.with_borrow(|browsing| browsing.contains_key(&id)))
}

fn clear_reload(id: i32) {
    RELOAD_PENDING.with_borrow_mut(|pending| {
        pending.remove(&id);
    });
    RELOAD_STARTED.with_borrow_mut(|started| {
        started.remove(&id);
    });
    RELOAD_BROWSING.with_borrow_mut(|browsing| {
        browsing.remove(&id);
    });
}

pub(crate) fn started(browser: &Browser, url: &str) {
    let id = browser.identifier();
    let matches = RELOAD_PENDING.with_borrow(|pending| {
        pending
            .get(&id)
            .is_some_and(|(target, at)| target == url && at.elapsed().as_secs() < 30)
    });
    if matches {
        RELOAD_STARTED.with_borrow_mut(|started| {
            started.insert(id, ());
        });
    }
}

pub(crate) fn navigated(browser: &Browser, url: &str) {
    let id = browser.identifier();
    CONFIRMED_NAVIGATION.with_borrow_mut(|confirmed| {
        confirmed.remove(&id);
    });
    let pending = RELOAD_PENDING.with_borrow(|pending| {
        pending
            .get(&id)
            .filter(|(_, at)| at.elapsed().as_secs() < 30)
            .map(|(target, _)| target.clone())
    });
    if let Some(target) = pending {
        if target == url {
            // OnAddressChange kann auch vor dem Reload-Commit auftreten.
            // Das Dokument bleibt bis zum passenden OnLoadStart/OnLoadEnd aktiv.
            return;
        }
        clear_reload(id);
    }
    RELOAD_STARTED.with_borrow_mut(|started| {
        started.remove(&id);
    });
    let same_document = identify(url).is_some_and(|token| {
        DOCUMENTS.with_borrow(|documents| {
            documents
                .get(&id)
                .is_some_and(|document| document.token == token)
        })
    });
    if !same_document {
        // Erst bei einem tatsächlichen URL-Wechsel aufräumen. So bleibt ein
        // blockierter oder verlagerter Navigationsversuch ohne Datenverlust.
        forget(id);
    }
}

pub(crate) fn reload_stopped(id: i32) {
    // Vor OnLoadStart ist das alte Editor-Dokument noch aktiv. Ein hier
    // abgebrochener Reload darf keinen Retry blockieren.
    if !RELOAD_STARTED.with_borrow(|started| started.contains_key(&id)) {
        clear_reload(id);
    }
}

pub(crate) fn forget(id: i32) {
    DOCUMENTS.with_borrow_mut(|documents| {
        documents.remove(&id);
    });
    RENDERED.with_borrow_mut(|rendered| {
        rendered.remove(&id);
    });
    CONFIRMED_CLOSE.with_borrow_mut(|confirmed| {
        confirmed.remove(&id);
    });
    PROMPTING.with_borrow_mut(|prompting| {
        prompting.remove(&id);
    });
}

pub(crate) fn navigation_cancelled(id: i32) {
    CONFIRMED_NAVIGATION.with_borrow_mut(|confirmed| {
        confirmed.remove(&id);
    });
}

pub(crate) fn closed(id: i32) {
    NAVIGATION.with_borrow_mut(|navigation| {
        navigation.remove(&id);
    });
    CONFIRMED_CLOSE.with_borrow_mut(|confirmed| {
        confirmed.remove(&id);
    });
    PROMPTING.with_borrow_mut(|prompting| {
        prompting.remove(&id);
    });
    navigation_cancelled(id);
    clear_reload(id);
}

wrap_task! {
    struct OpenEditorTask { browser: Browser, path: PathBuf, generation: Option<u64>, }
    impl Task {
        fn execute(&self) {
            let id = self.browser.identifier();
            let current = NAVIGATION.with_borrow(|navigation| navigation.get(&id).copied());
            if current == self.generation && super::for_browser_view(id).is_some() {
                open_in_browser(&self.browser, &self.path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editable_extensions_are_case_insensitive_and_file_only() {
        let base = "file:///C:/Temp";
        assert!(editable_path(&format!("{base}/Notiz.MD")).is_some());
        assert!(editable_path(&format!("{base}/Notiz.markdown")).is_some());
        assert!(editable_path(&format!("{base}/Notiz.txt")).is_some());
        assert!(editable_path("https://example.com/Notiz.md").is_none());
        assert!(editable_path(&format!("{base}/video.mp4")).is_none());
    }

    #[test]
    fn oversized_files_are_rejected_before_reading_them() {
        let path = std::env::temp_dir().join(format!(
            "oxyd-editor-oversize-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let file = File::create(&path).unwrap();
        file.set_len(MAX_FILE_BYTES as u64 + 1).unwrap();
        assert!(matches!(read_bounded(&path), Err(ReadError::TooLarge)));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn invalid_utf8_is_reported_without_modifying_the_file() {
        let path = std::env::temp_dir().join(format!(
            "oxyd-editor-utf8-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&path, [0xff, 0xfe]).unwrap();
        assert!(read_document(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), [0xff, 0xfe]);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn atomic_writes_replace_existing_content() {
        let path = std::env::temp_dir().join(format!(
            "oxyd-editor-atomic-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&path, b"alt").unwrap();
        write_atomic(&path, b"neu").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"neu");
        fs::remove_file(path).unwrap();
    }

    fn insert_test_document(id: i32, token: &str, path: &Path, content: &str) {
        TOKEN_PATHS.with_borrow_mut(|paths| {
            paths.insert(token.to_owned(), path.to_owned());
        });
        DOCUMENTS.with_borrow_mut(|documents| {
            documents.insert(
                id,
                Document {
                    token: token.to_owned(),
                    instance: "test-instance".to_owned(),
                    path: path.to_owned(),
                    content: content.to_owned(),
                    saved_hash: Some(hash_bytes(content.as_bytes())),
                    crlf: content.contains("\r\n"),
                    dirty: true,
                    error: None,
                    revision: 1,
                },
            );
        });
    }

    #[test]
    fn stopped_reload_releases_only_not_yet_started_commits() {
        let id = 900_003;
        mark_reload(id, "data:text/html,test");
        RELOAD_BROWSING.with_borrow_mut(|browsing| {
            browsing.insert(id, ());
        });
        assert!(reload_active(id));
        reload_stopped(id);
        assert!(!reload_active(id));

        mark_reload(id, "data:text/html,test");
        RELOAD_STARTED.with_borrow_mut(|started| {
            started.insert(id, ());
        });
        reload_stopped(id);
        assert!(reload_active(id));
        clear_reload(id);
    }

    #[test]
    fn history_tokens_survive_and_save_as_updates_the_path() {
        let id = 900_001;
        let token = "test-history-token";
        let original = std::env::temp_dir().join(format!(
            "oxyd-editor-history-{}-{}.md",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let target = std::env::temp_dir().join(format!(
            "oxyd-editor-copy-{}-{}.md",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&original, "alt").unwrap();
        insert_test_document(id, token, &original, "alt");
        let url = editor_url(token);
        assert_eq!(path_for_url(&url), Some(original.clone()));

        save_document(id, token, &target, "neu").unwrap();
        assert_eq!(path_for_url(&url), Some(target.clone()));
        assert_eq!(fs::read(&target).unwrap(), b"neu");
        forget(id);
        assert!(
            identify(&url).is_some(),
            "History-Eintrag muss weiter funktionieren"
        );

        TOKEN_PATHS.with_borrow_mut(|paths| {
            paths.remove(token);
        });
        fs::remove_file(original).unwrap();
        fs::remove_file(target).unwrap();
    }

    #[test]
    fn external_changes_block_overwriting_the_original() {
        let id = 900_002;
        let token = "test-conflict-token";
        let path = std::env::temp_dir().join(format!(
            "oxyd-editor-conflict-{}-{}.md",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&path, "alt").unwrap();
        insert_test_document(id, token, &path, "alt");
        fs::write(&path, "extern").unwrap();

        assert!(save_document(id, token, &path, "neu").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"extern");

        TOKEN_PATHS.with_borrow_mut(|paths| {
            paths.remove(token);
        });
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn confirmed_close_bypasses_dirty_check_and_cleans_up_state() {
        let id = 900_004;
        let token = "test-close-token";
        let path = std::env::temp_dir().join(format!(
            "oxyd-editor-close-{}-{}.md",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        insert_test_document(id, token, &path, "entwurf");

        CONFIRMED_CLOSE.with_borrow_mut(|confirmed| {
            confirmed.insert(id);
        });
        assert!(confirm_close(id));

        PROMPTING.with_borrow_mut(|prompting| {
            prompting.insert(id);
        });
        forget(id);
        assert!(CONFIRMED_CLOSE.with_borrow(|confirmed| !confirmed.contains(&id)));
        assert!(PROMPTING.with_borrow(|prompting| !prompting.contains(&id)));
        TOKEN_PATHS.with_borrow_mut(|paths| {
            paths.remove(token);
        });
    }
}
