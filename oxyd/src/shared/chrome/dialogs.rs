//! Reusable, non-blocking, DPI-aware frameless child `CefWindow` host for
//! modern Chrome-style bubbles and tab-modal sheets, plus native Windows 11
//! in-process file dialogs (`BrowserHost::run_file_dialog`) and external
//! default-browser launch (`ShellExecuteW`).
//!
//! All dialog UI calls run on the CEF browser process UI thread. Callers passing
//! non-`Send` closures (`impl FnOnce(...) + 'static`) must invoke them on the
//! CEF UI thread; lifecycle hooks and pure-`Send` control functions marshal to
//! `ThreadId::UI` automatically if called from another thread.

use super::{PREFS, theme};
use crate::shared::{mods, session};
use cef::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::hash::{BuildHasher, RandomState};
use std::iter;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const MIN_DIALOG_WIDTH: i32 = 200;
const MAX_DIALOG_WIDTH: i32 = 640;
const MIN_DIALOG_HEIGHT: i32 = 64;
const MAX_DIALOG_HEIGHT: i32 = 640;
const EDGE_MARGIN: i32 = 8;
const ANCHOR_GAP: i32 = 6;
const BLUR_GRACE: Duration = Duration::from_millis(200);
const BLUR_RECHECK_MS: i64 = 40;
const READY_FALLBACK_MS: i64 = 80;
const SHOW_FAILSAFE_MS: i64 = 600;
/// Obergrenze fuer `oxyd-dialog:`-Aktions-URLs. Muss groesser sein als die
/// laengste per HTML-`maxlength` moegliche URL-codierte Formulareingabe.
const MAX_DIALOG_URL_LEN: usize = 256 * 1024;

const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWCP_ROUND: u32 = 2;

static NEXT_DIALOG_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static DIALOG_URL: String = crate::shared::html_data_url(
        &theme::chrome_html(include_str!("../../../resources/dialog.html"))
    );
    static DIALOGS: RefCell<HashMap<u64, DialogEntry>> = RefCell::new(HashMap::new());
    static PENDING_WINDOW_CLOSE: RefCell<HashSet<i32>> = RefCell::new(HashSet::new());
    static MODAL_QUEUE: RefCell<VecDeque<QueuedModal>> = const { RefCell::new(VecDeque::new()) };
}

/// Outcome delivered at most once to a dialog callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DialogResult {
    Submit(HashMap<String, String>),
    Secondary,
    Dismiss,
    Danger,
    Action,
}

/// Positioning anchor for Chrome-style bubbles (DIP screen coordinates).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Anchor {
    /// Top-left below the address bar / security lock icon.
    Permission,
    /// Below the bookmark star button.
    Bookmark,
    /// Custom DIP screen coordinate `(x_dip, y_dip)` (e.g. bookmark bar item).
    Point(i32, i32),
    /// Top-right below the tab strip / tabs button.
    TabStrip,
    /// Top-right below the downloads/menu toolbar area.
    Toast,
}

/// Presentation style of a hosted HTML dialog window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DisplayMode {
    /// Tab-modal sheet via `Window::show_as_browser_modal_dialog` when
    /// `browser_id` resolves to a `BrowserView`, or centered window-modal child
    /// on the active Oxyd `Window` when `browser_id` is `None`.
    TabModal { browser_id: Option<i32> },
    /// Frameless owned child `CefWindow` anchored in DIP screen coordinates.
    Bubble {
        anchor: Anchor,
        browser_id: Option<i32>,
        dismiss_on_blur: bool,
    },
}

/// Dialog kind for [`ModalSpec`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModalKind {
    Alert,
    Confirm,
    Prompt,
    BeforeUnload,
    Auth,
    Error,
}

impl ModalKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Alert => "alert",
            Self::Confirm => "confirm",
            Self::Prompt => "prompt",
            Self::BeforeUnload => "beforeunload",
            Self::Auth => "auth",
            Self::Error => "error",
        }
    }
}

/// Specification for tab-modal and window-modal dialogs.
#[derive(Clone, Debug)]
pub(crate) struct ModalSpec {
    pub(crate) kind: ModalKind,
    pub(crate) title: String,
    pub(crate) subtitle: String,
    pub(crate) message: String,
    pub(crate) icon: String,
    pub(crate) primary_label: String,
    pub(crate) secondary_label: Option<String>,
    pub(crate) show_close: bool,
    pub(crate) default_value: String,
    pub(crate) placeholder: String,
    pub(crate) field_label: String,
    pub(crate) username: String,
}

impl ModalSpec {
    #[allow(dead_code)]
    pub(crate) fn alert(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: ModalKind::Alert,
            title: title.into(),
            subtitle: String::new(),
            message: message.into(),
            icon: "info".into(),
            primary_label: "OK".into(),
            secondary_label: None,
            show_close: true,
            default_value: String::new(),
            placeholder: String::new(),
            field_label: String::new(),
            username: String::new(),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn error(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: ModalKind::Error,
            title: title.into(),
            subtitle: String::new(),
            message: message.into(),
            icon: "warning".into(),
            primary_label: "OK".into(),
            secondary_label: None,
            show_close: true,
            default_value: String::new(),
            placeholder: String::new(),
            field_label: String::new(),
            username: String::new(),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn confirm(
        title: impl Into<String>,
        message: impl Into<String>,
        ok_label: impl Into<String>,
        cancel_label: impl Into<String>,
    ) -> Self {
        Self {
            kind: ModalKind::Confirm,
            title: title.into(),
            subtitle: String::new(),
            message: message.into(),
            icon: "info".into(),
            primary_label: ok_label.into(),
            secondary_label: Some(cancel_label.into()),
            show_close: true,
            default_value: String::new(),
            placeholder: String::new(),
            field_label: String::new(),
            username: String::new(),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn before_unload(message: impl Into<String>) -> Self {
        Self {
            kind: ModalKind::BeforeUnload,
            title: "Seite verlassen?".into(),
            subtitle: String::new(),
            message: message.into(),
            icon: "warning".into(),
            primary_label: "Verlassen".into(),
            secondary_label: Some("Bleiben".into()),
            show_close: true,
            default_value: String::new(),
            placeholder: String::new(),
            field_label: String::new(),
            username: String::new(),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn prompt(
        title: impl Into<String>,
        message: impl Into<String>,
        default_value: impl Into<String>,
    ) -> Self {
        Self {
            kind: ModalKind::Prompt,
            title: title.into(),
            subtitle: String::new(),
            message: message.into(),
            icon: "info".into(),
            primary_label: "OK".into(),
            secondary_label: Some("Abbrechen".into()),
            show_close: true,
            default_value: default_value.into(),
            placeholder: String::new(),
            field_label: String::new(),
            username: String::new(),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn auth(host: impl Into<String>, realm: impl Into<String>) -> Self {
        let host = host.into();
        let realm = realm.into();
        Self {
            kind: ModalKind::Auth,
            title: format!("Anmeldung bei {host}"),
            subtitle: realm,
            message: String::new(),
            icon: "lock".into(),
            primary_label: "Anmelden".into(),
            secondary_label: Some("Abbrechen".into()),
            show_close: true,
            default_value: String::new(),
            placeholder: String::new(),
            field_label: String::new(),
            username: String::new(),
        }
    }
}

struct DialogEntry {
    key: String,
    kind: &'static str,
    mode: DisplayMode,
    parent_window_id: i32,
    browser_id: Option<i32>,
    prompt_id: Option<u64>,
    is_toast: bool,
    payload_json: Value,
    window: Option<Window>,
    browser_view: Option<BrowserView>,
    target_browser_view: Option<BrowserView>,
    shown: bool,
    shown_at: Option<Instant>,
    hidden_for_tab_switch: bool,
    measured_size: Option<(i32, i32)>,
    resolved_size: Option<(i32, i32)>,
    on_done: Option<Box<dyn FnOnce(DialogResult)>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DialogAction {
    Ready { width: i32, height: i32 },
    Submit(HashMap<String, String>),
    Secondary,
    Dismiss,
    Danger,
    Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BubbleAlign {
    Left,
    Right,
}

// ---------------------------------------------------------------------------
// Win32 helpers (Win11 rounded corners + ShellExecuteW)
// ---------------------------------------------------------------------------

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(iter::once(0)).collect()
}

type DwmSetWindowAttributeFn =
    unsafe extern "system" fn(HWND, u32, *const c_void, u32) -> i32;

fn dwm_set_window_attribute() -> Option<DwmSetWindowAttributeFn> {
    static FN: OnceLock<Option<DwmSetWindowAttributeFn>> = OnceLock::new();
    *FN.get_or_init(|| unsafe {
        let lib = wide("dwmapi.dll");
        let module = LoadLibraryW(lib.as_ptr());
        if module.is_null() {
            return None;
        }
        let proc = GetProcAddress(module, c"DwmSetWindowAttribute".as_ptr().cast());
        proc.map(|p| std::mem::transmute::<_, DwmSetWindowAttributeFn>(p))
    })
}

fn apply_win11_rounded_corners(window: &Window) {
    let hwnd: HWND = window.window_handle().0.cast();
    if hwnd.is_null() {
        return;
    }
    let Some(set_attr) = dwm_set_window_attribute() else {
        return;
    };
    let preference = DWMWCP_ROUND;
    let dark: u32 = u32::from(theme::mode() == theme::Mode::Dark);
    unsafe {
        let _ = set_attr(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            std::ptr::from_ref(&preference).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        let _ = set_attr(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            std::ptr::from_ref(&dark).cast(),
            std::mem::size_of::<u32>() as u32,
        );
    }
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(
        hwnd: HWND,
        lp_operation: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show_cmd: i32,
    ) -> isize;
}

/// Strictly validates that `raw` is a safe `http://` or `https://` URL with a host.
pub(crate) fn validate_external_browser_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 8192 || trimmed.chars().any(char::is_control) {
        return None;
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
        return None;
    }
    Some(parsed.to_string())
}

/// Returns `true` when `url` is eligible for [`open_in_default_browser`].
pub(crate) fn is_external_browser_url(url: &str) -> bool {
    validate_external_browser_url(url).is_some()
}

/// Launches `url` in the system default browser via Win32 `ShellExecuteW`.
/// Strictly permits only `http://` and `https://` URLs with a valid host.
pub(crate) fn open_in_default_browser(url: &str) -> bool {
    let Some(validated) = validate_external_browser_url(url) else {
        return false;
    };
    let owner: HWND = if currently_on(ThreadId::UI) != 0 {
        super::active_window()
            .map(|w| w.window_handle().0.cast())
            .unwrap_or(std::ptr::null_mut())
    } else {
        std::ptr::null_mut()
    };
    let op = wide("open");
    let target = wide(&validated);
    let result = unsafe {
        ShellExecuteW(
            owner,
            op.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    result > 32
}

// ---------------------------------------------------------------------------
// Wire contract & geometry helpers (pure Rust, unit-tested)
// ---------------------------------------------------------------------------

fn next_dialog_key(dialog_id: u64) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let a = RandomState::new().hash_one(("oxyd-dialog-a", dialog_id, nanos));
    let b = RandomState::new().hash_one(("oxyd-dialog-b", dialog_id, nanos));
    format!("{a:016x}{b:016x}")
}

fn default_card_size(kind: &str) -> (i32, i32) {
    match kind {
        "permission" => (368, 170),
        "bookmark" => (384, 290),
        "folder" | "workspace" => (376, 196),
        "auth" => (400, 268),
        "toast" => (368, 96),
        _ => (420, 180),
    }
}

fn parse_dialog_action(raw_url: &str, expected_key: &str) -> Option<DialogAction> {
    if expected_key.is_empty() || raw_url.len() > MAX_DIALOG_URL_LEN {
        return None;
    }
    let rest = raw_url.strip_prefix("oxyd-dialog:")?;
    let (key, tail) = rest.split_once('/')?;
    if key != expected_key {
        return None;
    }
    let (verb, query) = tail.split_once('?').unwrap_or((tail, ""));
    match verb {
        "ready" => {
            let mut width = None;
            let mut height = None;
            for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
                if k == "w" {
                    width = v.parse::<i32>().ok();
                } else if k == "h" {
                    height = v.parse::<i32>().ok();
                }
            }
            let w = width.filter(|&v| v > 0)?;
            let h = height.filter(|&v| v > 0)?;
            Some(DialogAction::Ready {
                width: w.clamp(MIN_DIALOG_WIDTH, MAX_DIALOG_WIDTH),
                height: h.clamp(MIN_DIALOG_HEIGHT, MAX_DIALOG_HEIGHT),
            })
        }
        "submit" => {
            let fields: HashMap<String, String> = url::form_urlencoded::parse(query.as_bytes())
                .into_owned()
                .collect();
            Some(DialogAction::Submit(fields))
        }
        "secondary" => Some(DialogAction::Secondary),
        "dismiss" => Some(DialogAction::Dismiss),
        "danger" => Some(DialogAction::Danger),
        "action" => Some(DialogAction::Action),
        _ => None,
    }
}

/// Clamps and positions an anchored bubble in DIP screen coordinates so it
/// remains fully visible across 100%, 125%, and 150% Windows DPI scales,
/// narrow windows, and multi-monitor layouts.
fn compute_bubble_bounds(
    anchor: &Rect,
    align: BubbleAlign,
    desired: (i32, i32),
    parent_bounds: &Rect,
    work_area: &Rect,
) -> Rect {
    let area = if work_area.width > 0 && work_area.height > 0 {
        work_area.clone()
    } else if parent_bounds.width > 0 && parent_bounds.height > 0 {
        parent_bounds.clone()
    } else {
        Rect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        }
    };

    let max_w = (area.width - 2 * EDGE_MARGIN).max(MIN_DIALOG_WIDTH.min(area.width.max(1)));
    let max_h = (area.height - 2 * EDGE_MARGIN).max(MIN_DIALOG_HEIGHT.min(area.height.max(1)));
    let width = desired.0.clamp(MIN_DIALOG_WIDTH.min(max_w), max_w);
    let height = desired.1.clamp(MIN_DIALOG_HEIGHT.min(max_h), max_h);

    let raw_x = match align {
        BubbleAlign::Left => anchor.x,
        BubbleAlign::Right => anchor.x + anchor.width - width,
    };

    // Keep inside the visible intersection of parent_bounds and work_area when
    // wide enough; always clamp strictly to work_area so nothing clips off-screen.
    let area_min_x = area.x + EDGE_MARGIN;
    let area_max_x = (area.x + area.width - width - EDGE_MARGIN).max(area_min_x);
    let x = if parent_bounds.width >= width + 2 * EDGE_MARGIN {
        let p_min = (parent_bounds.x + EDGE_MARGIN).max(area_min_x);
        let p_max = (parent_bounds.x + parent_bounds.width - width - EDGE_MARGIN).min(area_max_x);
        if p_min <= p_max {
            raw_x.clamp(p_min, p_max)
        } else {
            raw_x.clamp(area_min_x, area_max_x)
        }
    } else {
        raw_x.clamp(area_min_x, area_max_x)
    };

    let below_y = anchor.y + anchor.height + ANCHOR_GAP;
    let above_y = anchor.y - height - ANCHOR_GAP;
    let area_min_y = area.y + EDGE_MARGIN;
    let area_max_y = (area.y + area.height - height - EDGE_MARGIN).max(area_min_y);
    let y = if below_y + height <= area.y + area.height - EDGE_MARGIN {
        below_y.clamp(area_min_y, area_max_y)
    } else if above_y >= area_min_y {
        above_y.clamp(area_min_y, area_max_y)
    } else {
        below_y.clamp(area_min_y, area_max_y)
    };

    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Centers a dialog inside `parent_bounds` (in DIP screen coordinates), clamped
/// to `work_area`.
fn compute_centered_bounds(desired: (i32, i32), parent_bounds: &Rect, work_area: &Rect) -> Rect {
    let area = if work_area.width > 0 && work_area.height > 0 {
        work_area.clone()
    } else if parent_bounds.width > 0 && parent_bounds.height > 0 {
        parent_bounds.clone()
    } else {
        Rect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        }
    };
    let max_w = (area.width - 2 * EDGE_MARGIN).max(MIN_DIALOG_WIDTH.min(area.width.max(1)));
    let max_h = (area.height - 2 * EDGE_MARGIN).max(MIN_DIALOG_HEIGHT.min(area.height.max(1)));
    let width = desired.0.clamp(MIN_DIALOG_WIDTH.min(max_w), max_w);
    let height = desired.1.clamp(MIN_DIALOG_HEIGHT.min(max_h), max_h);

    let ref_rect = if parent_bounds.width > 0 && parent_bounds.height > 0 {
        parent_bounds
    } else {
        &area
    };
    let raw_x = ref_rect.x + (ref_rect.width - width) / 2;
    let raw_y = ref_rect.y + (ref_rect.height - height) / 3;
    let min_x = area.x + EDGE_MARGIN;
    let max_x = (area.x + area.width - width - EDGE_MARGIN).max(min_x);
    let min_y = area.y + EDGE_MARGIN;
    let max_y = (area.y + area.height - height - EDGE_MARGIN).max(min_y);

    Rect {
        x: raw_x.clamp(min_x, max_x),
        y: raw_y.clamp(min_y, max_y),
        width,
        height,
    }
}

fn current_theme_fields() -> (&'static str, bool, bool, Value) {
    let mode = theme::mode();
    let cool = PREFS.with_borrow(|p| p.cool);
    let tor = session::tor();
    let mod_theme = mods::active_theme_colors(mode)
        .map(|m| {
            json!({
                "accent": m.accent,
                "bright": m.bright,
                "on_accent": m.on_accent,
                "secondary_base": m.secondary_base,
            })
        })
        .unwrap_or(Value::Null);
    (mode.class(), cool, tor, mod_theme)
}

fn resolve_anchor_rect(window_id: i32, parent: &Window, anchor: Anchor) -> (Rect, BubbleAlign) {
    let client = parent.client_area_bounds_in_screen();
    let fallback_left = Rect {
        x: client.x + 12,
        y: client.y + 76,
        width: 28,
        height: 4,
    };
    let fallback_right = Rect {
        x: client.x + client.width - 12,
        y: client.y + 76,
        width: 0,
        height: 4,
    };
    match anchor {
        Anchor::Permission => {
            let rect = super::permission_anchor(window_id)
                .filter(|r| r.width > 0 && r.height > 0)
                .unwrap_or(fallback_left);
            (rect, BubbleAlign::Left)
        }
        Anchor::Bookmark => {
            let rect = super::bookmark_anchor(window_id)
                .filter(|r| r.width > 0 && r.height > 0)
                .unwrap_or(fallback_left);
            let center = rect.x + rect.width / 2;
            let parent_center = client.x + client.width / 2;
            let align = if center > parent_center {
                BubbleAlign::Right
            } else {
                BubbleAlign::Left
            };
            (rect, align)
        }
        Anchor::Point(x, y) => (
            Rect {
                x,
                y,
                width: 1,
                height: 1,
            },
            BubbleAlign::Left,
        ),
        Anchor::TabStrip => {
            let rect = super::tabstrip_anchor(window_id)
                .filter(|r| r.width > 0 && r.height > 0)
                .unwrap_or(fallback_right);
            (rect, BubbleAlign::Right)
        }
        Anchor::Toast => {
            let rect = super::toast_anchor(window_id)
                .filter(|r| r.width > 0 && r.height > 0)
                .unwrap_or(fallback_right);
            (rect, BubbleAlign::Right)
        }
    }
}

fn compute_dialog_bounds(
    mode: DisplayMode,
    parent_window_id: i32,
    parent: &Window,
    desired: (i32, i32),
) -> Rect {
    let parent_bounds = parent.bounds();
    let work_area = parent
        .display()
        .map(|d| d.work_area())
        .unwrap_or_else(|| parent_bounds.clone());
    match mode {
        DisplayMode::TabModal { .. } => {
            compute_centered_bounds(desired, &parent_bounds, &work_area)
        }
        DisplayMode::Bubble { anchor, .. } => {
            let (anchor_rect, align) = resolve_anchor_rect(parent_window_id, parent, anchor);
            compute_bubble_bounds(&anchor_rect, align, desired, &parent_bounds, &work_area)
        }
    }
}

// ---------------------------------------------------------------------------
// Core dialog host & lifecycle management
// ---------------------------------------------------------------------------

fn purge_queued_modals_where(pred: impl Fn(&QueuedModal) -> bool) {
    let dropped = MODAL_QUEUE.with_borrow_mut(|q| drain_queued_modals_matching(q, pred));
    for item in dropped {
        (item.on_done)(DialogResult::Dismiss);
    }
}

/// Laesst nach Abschluss eines Tab-Modals den naechsten wartenden Tab-Modal im
/// selben Fenster aufsteigen (FIFO). Wird das Fenster geschlossen bzw. laeuft
/// ein fortgesetzter Fenster-Close (`allow_next == false`), werden wartende
/// Modale sauber mit `Dismiss` beendet statt neu geoeffnet.
fn advance_modal_queue(parent_window_id: i32, allow_next: bool) {
    loop {
        let parent_alive = super::window_by_id(parent_window_id).is_some();
        if !allow_next || !parent_alive {
            purge_queued_modals_where(|m| m.parent_window_id == parent_window_id);
            return;
        }
        let modal_already_open = DIALOGS.with_borrow(|map| {
            map.values().any(|e| {
                e.parent_window_id == parent_window_id
                    && matches!(e.mode, DisplayMode::TabModal { .. })
            })
        });
        if modal_already_open {
            return;
        }
        let next = MODAL_QUEUE.with_borrow_mut(|q| pop_queued_modal_for_window(q, parent_window_id));
        let Some(item) = next else {
            return;
        };
        // Gepoppte Items muessen die Queue-Pruefung umgehen (bypass_queue = true):
        // Sonst landet Q1 bei noch wartendem Q2 wieder hinten in der Queue und
        // kein offenes Modal holt die Queue je wieder ab (Deadlock). Endet das
        // oeffnen frueh mit Dismiss ohne neuen DIALOGS-Eintrag, laeuft die
        // Schleife einfach mit dem naechsten wartenden Item weiter.
        open_dialog_impl(item.params, item.on_done, true);
    }
}

fn complete_dialog(dialog_id: u64, result: DialogResult, close_window: bool) {
    let Some(mut entry) = DIALOGS.with_borrow_mut(|map| map.remove(&dialog_id)) else {
        return;
    };
    let parent_window_id = entry.parent_window_id;
    let was_modal = matches!(entry.mode, DisplayMode::TabModal { .. });
    let on_done = entry.on_done.take();
    if close_window
        && let Some(win) = entry.window.take()
        && win.is_closed() == 0
    {
        win.close();
    }
    drop(entry);
    if let Some(cb) = on_done {
        cb(result);
    }
    if was_modal {
        // Unbedingt konsumieren (nicht per Short-Circuit liegen lassen), damit kein
        // veralteter Close-Marker spaeter einen unbeteiligten Dialog mitschliessst.
        let close_pending =
            PENDING_WINDOW_CLOSE.with_borrow_mut(|set| set.remove(&parent_window_id));
        let no_modal_open = DIALOGS.with_borrow(|map| {
            !map.values().any(|e| {
                e.parent_window_id == parent_window_id
                    && matches!(e.mode, DisplayMode::TabModal { .. })
            })
        });
        let should_resume_close = close_pending && no_modal_open;
        if should_resume_close {
            post_task(
                ThreadId::UI,
                Some(&mut DeferredWindowCloseTask::new(parent_window_id)),
            );
        }
        advance_modal_queue(parent_window_id, !should_resume_close);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloseDeferral {
    AllowClose,
    DeferAndResumeAfterModal,
    DeferWithoutResume,
}

fn classify_window_close<'a>(open_modal_kinds: impl IntoIterator<Item = &'a str>) -> CloseDeferral {
    let mut has_modal = false;
    let mut has_before_unload = false;
    for kind in open_modal_kinds {
        has_modal = true;
        if kind == "beforeunload" {
            has_before_unload = true;
        }
    }
    if !has_modal {
        CloseDeferral::AllowClose
    } else if has_before_unload {
        CloseDeferral::DeferWithoutResume
    } else {
        CloseDeferral::DeferAndResumeAfterModal
    }
}

/// Checks whether closing `window_id` must wait for an open tab-modal dialog.
/// Returns `true` when `can_close()` should return `0` and keep the modal open.
/// For non-`beforeunload` modals, remembers the close request and automatically
/// resumes `window.close()` once the modal finishes.
pub(crate) fn defer_window_close(window_id: i32) -> bool {
    let (decision, modal_window, hidden_dialog_id) = DIALOGS.with_borrow(|map| {
        let decision = classify_window_close(map.values().filter_map(|e| {
            (e.parent_window_id == window_id && matches!(e.mode, DisplayMode::TabModal { .. }))
                .then_some(e.kind)
        }));
        let found = map.iter().find(|(_, e)| {
            e.parent_window_id == window_id && matches!(e.mode, DisplayMode::TabModal { .. })
        });
        let modal_window = found.and_then(|(_, e)| e.window.clone());
        let hidden_dialog_id = found.filter(|(_, e)| e.hidden_for_tab_switch).map(|(id, _)| *id);
        (decision, modal_window, hidden_dialog_id)
    });
    match decision {
        CloseDeferral::AllowClose => false,
        CloseDeferral::DeferAndResumeAfterModal | CloseDeferral::DeferWithoutResume => {
            if decision == CloseDeferral::DeferAndResumeAfterModal {
                PENDING_WINDOW_CLOSE.with_borrow_mut(|set| {
                    set.insert(window_id);
                });
            }
            if let Some(did) = hidden_dialog_id {
                // Ein verborgenes Hintergrund-Modal wuerde das Fenster-Close sonst
                // unsichtbar blockieren (activate() auf verstecktem HWND ist
                // wirkungslos). Als UI-Task auf seinen Tab holen und zeigen.
                post_task(
                    ThreadId::UI,
                    Some(&mut SurfaceHiddenModalTask::new(did, window_id)),
                );
            } else if let Some(win) = modal_window
                && win.is_closed() == 0
            {
                win.activate();
            }
            true
        }
    }
}

fn close_matching_dialogs(predicate: impl Fn(&DialogEntry) -> bool) {
    let ids: Vec<u64> = DIALOGS.with_borrow(|map| {
        map.iter()
            .filter(|(_, entry)| predicate(entry))
            .map(|(&id, _)| id)
            .collect()
    });
    for id in ids {
        complete_dialog(id, DialogResult::Dismiss, true);
    }
}

struct OpenParams {
    kind: &'static str,
    mode: DisplayMode,
    prompt_id: Option<u64>,
    is_toast: bool,
    target_window_id: Option<i32>,
    title: String,
    subtitle: String,
    message: String,
    icon: String,
    primary_label: Option<String>,
    secondary_label: Option<String>,
    danger_label: Option<String>,
    action_label: Option<String>,
    show_close: bool,
    fields: Value,
    auto_dismiss_ms: u32,
}

struct QueuedModal {
    parent_window_id: i32,
    browser_id: Option<i32>,
    kind: &'static str,
    params: OpenParams,
    on_done: Box<dyn FnOnce(DialogResult)>,
}

/// Reine FIFO-/Purge-Operationen auf der Modal-Warteschlange (in Unit-Tests ohne
/// CEF-Handles pruefbar). Callbacks werden von den Aufrufern stets ausserhalb des
/// `MODAL_QUEUE`-Borrows aufgerufen.
fn pop_queued_modal_for_window(q: &mut VecDeque<QueuedModal>, parent_window_id: i32) -> Option<QueuedModal> {
    let index = q.iter().position(|m| m.parent_window_id == parent_window_id)?;
    q.remove(index)
}

fn drain_queued_modals_matching(
    q: &mut VecDeque<QueuedModal>,
    pred: impl Fn(&QueuedModal) -> bool,
) -> Vec<QueuedModal> {
    let mut removed = Vec::new();
    let mut index = 0;
    while index < q.len() {
        if pred(&q[index]) {
            if let Some(item) = q.remove(index) {
                removed.push(item);
            }
        } else {
            index += 1;
        }
    }
    removed
}

/// Normal-FIFO fuer wartende Tab-Modals; `beforeunload` wird vor anderen
/// wartenden Modals einsortiert (FIFO unter `beforeunload`), damit ein
/// Fenster-/Tab-Close nicht hinter beliebigen Prompts verhungert.
fn push_queued_modal(q: &mut VecDeque<QueuedModal>, item: QueuedModal) {
    if item.kind == "beforeunload" {
        let pos = q
            .iter()
            .position(|m| m.kind != "beforeunload")
            .unwrap_or(q.len());
        q.insert(pos, item);
    } else {
        q.push_back(item);
    }
}

/// Tabspezifische Bubbles (ohne Blur-Dismiss) und Tab-Modals mit bekanntem
/// Eigentuemer-Tab gehoeren genau diesem Tab und werden im Hintergrund-Tab
/// verborgen. Ausnahmen bleiben fensterbezogen sichtbar: Toasts, `beforeunload`
/// (Close-/Navigationsentscheidung des Nutzers) und fensterzentrierte Dialoge.
fn owner_tab_for_tab_visibility(mode: DisplayMode, kind: &str, is_toast: bool) -> Option<i32> {
    if is_toast || kind == "beforeunload" {
        return None;
    }
    match mode {
        DisplayMode::Bubble {
            browser_id: Some(bid),
            dismiss_on_blur: false,
            ..
        } => Some(bid),
        DisplayMode::TabModal {
            browser_id: Some(bid),
        } => Some(bid),
        _ => None,
    }
}

fn log_dialog_fallback(kind: &str, title: &str, message: &str) {
    if matches!(kind, "error" | "alert" | "toast") {
        if message.is_empty() {
            eprintln!("Oxyd: {title}");
        } else {
            eprintln!("Oxyd: {title}: {message}");
        }
    }
}

fn open_dialog(params: OpenParams, on_done: impl FnOnce(DialogResult) + 'static) {
    open_dialog_impl(params, Box::new(on_done), false);
}

fn open_dialog_impl(
    params: OpenParams,
    on_done: Box<dyn FnOnce(DialogResult)>,
    bypass_queue: bool,
) {
    if currently_on(ThreadId::UI) == 0 {
        eprintln!(
            "Oxyd: dialogs::open_dialog muss auf dem CEF-UI-Thread aufgerufen werden ({})",
            params.kind
        );
        log_dialog_fallback(params.kind, &params.title, &params.message);
        on_done(DialogResult::Dismiss);
        return;
    }
    if crate::shared::headless_active() {
        log_dialog_fallback(params.kind, &params.title, &params.message);
        on_done(DialogResult::Dismiss);
        return;
    }

    let (mut parent_window, target_browser_view, browser_id) = match params.mode {
        DisplayMode::TabModal {
            browser_id: Some(bid),
        } => {
            let view = super::for_browser_view(bid);
            let win = view.as_ref().and_then(|v| v.window());
            (win, view, Some(bid))
        }
        DisplayMode::TabModal { browser_id: None } => (super::active_window(), None, None),
        DisplayMode::Bubble {
            browser_id: Some(bid),
            ..
        } => {
            let win = super::for_browser_view(bid)
                .and_then(|v| v.window())
                .or_else(super::active_window);
            (win, None, Some(bid))
        }
        DisplayMode::Bubble {
            browser_id: None, ..
        } => (super::active_window(), None, None),
    };
    if let Some(wid) = params.target_window_id
        && let Some(w) = super::window_by_id(wid).filter(|w| w.is_closed() == 0)
    {
        parent_window = Some(w);
    }

    let Some(parent_window) = parent_window.filter(|w| w.is_closed() == 0) else {
        log_dialog_fallback(params.kind, &params.title, &params.message);
        on_done(DialogResult::Dismiss);
        return;
    };
    let parent_window_id = parent_window.id();

    // README-Garantie: Es werden nie mehrere modale Dialoge uebereinandergestapelt.
    // Zusaetzliche Tab-Modale im selben Fenster warten FIFO in MODAL_QUEUE, bis der
    // aktuelle Tab-Modal beantwortet ist (Bubbles und Toasts bleiben unabhaengig).
    if !bypass_queue && matches!(params.mode, DisplayMode::TabModal { .. }) {
        let modal_already_open = DIALOGS.with_borrow(|map| {
            map.values().any(|e| {
                e.parent_window_id == parent_window_id
                    && matches!(e.mode, DisplayMode::TabModal { .. })
            })
        });
        let queued_for_window = MODAL_QUEUE.with_borrow(|q| {
            q.iter().any(|m| m.parent_window_id == parent_window_id)
        });
        if modal_already_open || queued_for_window {
            let item = QueuedModal {
                parent_window_id,
                browser_id,
                kind: params.kind,
                params,
                on_done,
            };
            MODAL_QUEUE.with_borrow_mut(|q| push_queued_modal(q, item));
            return;
        }
    }

    if matches!(
        params.mode,
        DisplayMode::Bubble {
            dismiss_on_blur: true,
            ..
        }
    ) {
        close_matching_dialogs(|e| {
            e.parent_window_id == parent_window_id
                && matches!(
                    e.mode,
                    DisplayMode::Bubble {
                        dismiss_on_blur: true,
                        ..
                    }
                )
        });
    }
    if params.is_toast {
        close_matching_dialogs(|e| e.is_toast && e.parent_window_id == parent_window_id);
    }
    if let Some(pid) = params.prompt_id {
        close_matching_dialogs(|e| e.browser_id == browser_id && e.prompt_id == Some(pid));
    }

    let dialog_id = NEXT_DIALOG_ID.fetch_add(1, Ordering::Relaxed);
    let key = next_dialog_key(dialog_id);
    let (theme_name, cool, tor, mod_theme) = current_theme_fields();
    let payload_json = json!({
        "key": key,
        "kind": params.kind,
        "theme": theme_name,
        "cool": cool,
        "tor": tor,
        "mod_theme": mod_theme,
        "title": params.title,
        "subtitle": params.subtitle,
        "message": params.message,
        "icon": params.icon,
        "primary_label": params.primary_label,
        "secondary_label": params.secondary_label,
        "danger_label": params.danger_label,
        "action_label": params.action_label,
        "show_close": params.show_close,
        "fields": params.fields,
        "auto_dismiss_ms": params.auto_dismiss_ms,
    });

    let initial_size = default_card_size(params.kind);
    let initial_bounds =
        compute_dialog_bounds(params.mode, parent_window_id, &parent_window, initial_size);

    let mut client = DialogClient::new(dialog_id, key.clone());
    let mut bv_delegate = DialogBrowserViewDelegate::new(
        dialog_id,
        Size {
            width: initial_bounds.width,
            height: initial_bounds.height,
        },
    );
    let settings = BrowserSettings {
        background_color: theme::palette().surface,
        ..Default::default()
    };
    let Some(browser_view) = browser_view_create(
        Some(&mut client),
        Some(&DIALOG_URL.with(|url| CefString::from(url.as_str()))),
        Some(&settings),
        None,
        None,
        Some(&mut bv_delegate),
    ) else {
        log_dialog_fallback(params.kind, &params.title, &params.message);
        on_done(DialogResult::Dismiss);
        return;
    };
    browser_view.set_prefer_accelerators(0);
    browser_view.set_visible(1);

    let is_window_modal =
        matches!(params.mode, DisplayMode::TabModal { .. }) && target_browser_view.is_none();

    DIALOGS.with_borrow_mut(|map| {
        map.insert(
            dialog_id,
            DialogEntry {
                key,
                kind: params.kind,
                mode: params.mode,
                parent_window_id,
                browser_id,
                prompt_id: params.prompt_id,
                is_toast: params.is_toast,
                payload_json,
                window: None,
                browser_view: Some(browser_view),
                target_browser_view,
                shown: false,
                shown_at: None,
                hidden_for_tab_switch: false,
                measured_size: None,
                resolved_size: None,
                on_done: Some(on_done),
            },
        );
    });

    let mut win_delegate = DialogWindowDelegate::new(
        dialog_id,
        parent_window,
        initial_bounds,
        is_window_modal,
    );
    if window_create_top_level(Some(&mut win_delegate)).is_none() {
        complete_dialog(dialog_id, DialogResult::Dismiss, false);
    }
}

fn handle_dialog_action(dialog_id: u64, action: DialogAction) {
    match action {
        DialogAction::Ready { width, height } => show_or_resize_dialog(dialog_id, (width, height)),
        DialogAction::Submit(fields) => {
            complete_dialog(dialog_id, DialogResult::Submit(fields), true);
        }
        DialogAction::Secondary => complete_dialog(dialog_id, DialogResult::Secondary, true),
        DialogAction::Dismiss => complete_dialog(dialog_id, DialogResult::Dismiss, true),
        DialogAction::Danger => complete_dialog(dialog_id, DialogResult::Danger, true),
        DialogAction::Action => complete_dialog(dialog_id, DialogResult::Action, true),
    }
}

fn show_or_resize_dialog(dialog_id: u64, measured: (i32, i32)) {
    enum RevealPlan {
        None,
        HideForBackgroundTab {
            window: Window,
            rect: Rect,
        },
        ShowBrowserModal {
            window: Window,
            browser_view: BrowserView,
            target_browser_view: BrowserView,
            size: Size,
        },
        ShowWindow {
            window: Window,
            browser_view: BrowserView,
            rect: Rect,
            activate: bool,
        },
        ResizeBrowserModal {
            window: Window,
            browser_view: Option<BrowserView>,
            size: Size,
        },
        ResizeWindow {
            window: Window,
            rect: Rect,
        },
    }

    let plan = DIALOGS.with_borrow_mut(|map| {
        let Some(entry) = map.get_mut(&dialog_id) else {
            return RevealPlan::None;
        };
        let Some(window) = entry.window.clone() else {
            return RevealPlan::None;
        };
        if window.is_closed() != 0 {
            return RevealPlan::None;
        }
        let Some(parent) = super::window_by_id(entry.parent_window_id)
            .or_else(super::active_window)
        else {
            return RevealPlan::None;
        };

        let prev_size = entry.measured_size;
        entry.measured_size = Some(measured);
        let rect = compute_dialog_bounds(entry.mode, entry.parent_window_id, &parent, measured);
        entry.resolved_size = Some((rect.width, rect.height));

        // Tab-gebundene Oberflaechen (Permission-Bubbles und Tab-Modals ausser
        // beforeunload) bleiben verborgen, wenn ihr Tab im Hintergrund ist.
        let is_background_tab_item = owner_tab_for_tab_visibility(entry.mode, entry.kind, entry.is_toast).is_some()
            && super::active_browser_id(entry.parent_window_id) != entry.browser_id;

        if !entry.shown {
            if is_background_tab_item {
                entry.hidden_for_tab_switch = true;
                return RevealPlan::HideForBackgroundTab { window, rect };
            }
            entry.shown = true;
            entry.shown_at = Some(Instant::now());
            entry.hidden_for_tab_switch = false;
            let Some(browser_view) = entry.browser_view.clone() else {
                return RevealPlan::None;
            };
            if let Some(target_browser_view) = entry.target_browser_view.clone() {
                RevealPlan::ShowBrowserModal {
                    window,
                    browser_view,
                    target_browser_view,
                    size: Size {
                        width: rect.width,
                        height: rect.height,
                    },
                }
            } else {
                RevealPlan::ShowWindow {
                    window,
                    browser_view,
                    rect,
                    activate: !entry.is_toast,
                }
            }
        } else if prev_size != Some(measured) && !entry.hidden_for_tab_switch {
            if entry.target_browser_view.is_some() {
                RevealPlan::ResizeBrowserModal {
                    window,
                    browser_view: entry.browser_view.clone(),
                    size: Size {
                        width: rect.width,
                        height: rect.height,
                    },
                }
            } else {
                RevealPlan::ResizeWindow { window, rect }
            }
        } else {
            RevealPlan::None
        }
    });

    match plan {
        RevealPlan::None => {}
        RevealPlan::HideForBackgroundTab { window, rect } => {
            window.set_bounds(Some(&rect));
            window.layout();
        }
        RevealPlan::ShowBrowserModal {
            window,
            browser_view,
            target_browser_view,
            size,
        } => {
            present_browser_modal(&window, &browser_view, &target_browser_view, &size, true);
        }
        RevealPlan::ShowWindow {
            window,
            browser_view,
            rect,
            activate,
        } => {
            window.set_bounds(Some(&rect));
            window.layout();
            window.show();
            apply_win11_rounded_corners(&window);
            if activate {
                window.activate();
                browser_view.request_focus();
            }
        }
        RevealPlan::ResizeBrowserModal {
            window,
            browser_view,
            size,
        } => {
            if let Some(browser_view) = browser_view {
                browser_view.invalidate_layout();
            }
            window.size_to_preferred_size();
            window.set_size(Some(&size));
            window.layout();
        }
        RevealPlan::ResizeWindow { window, rect } => {
            window.set_bounds(Some(&rect));
            window.layout();
        }
    }
}

/// Praesentiert ein Tab-Modal als Browser-Modal-Dialog in der richtigen Groesse.
/// Bei `activate == false` (Nachzeigen nach Tab-Wechsel auf den Eigentuemer-Tab)
/// wird kein zusaetzlicher Fensterfokus erzwungen.
fn present_browser_modal(
    window: &Window,
    browser_view: &BrowserView,
    target_browser_view: &BrowserView,
    size: &Size,
    activate: bool,
) {
    let window = window.clone();
    let browser_view = browser_view.clone();
    let mut target_browser_view = target_browser_view.clone();
    browser_view.invalidate_layout();
    window.size_to_preferred_size();
    window.set_size(Some(size));
    window.layout();
    // Erst Show() (macht HWND sichtbar), dann ShowAsBrowserModalDialog (setzt
    // shown_as_browser_modal_ wieder auf true und bindet Modal). Umgekehrt reicht
    // nach Hide() nicht aus, weil ShowAsBrowserModalDialog selbst kein Show()
    // aufruft und Show() allein das Modal-Flag zuruecksetzen wuerde.
    window.show();
    window.show_as_browser_modal_dialog(Some(&mut target_browser_view));
    window.size_to_preferred_size();
    window.set_size(Some(size));
    window.layout();
    apply_win11_rounded_corners(&window);
    if activate {
        window.activate();
        browser_view.request_focus();
    }
}

fn send_initial_render(dialog_id: u64, frame: &Frame) {
    let payload = DIALOGS.with_borrow(|map| map.get(&dialog_id).map(|e| e.payload_json.clone()));
    let Some(payload) = payload else {
        return;
    };
    let script = format!("window.renderOxydDialog?.({payload});");
    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
    post_delayed_task(
        ThreadId::UI,
        Some(&mut ReadyFallbackTask::new(dialog_id)),
        READY_FALLBACK_MS,
    );
    post_delayed_task(
        ThreadId::UI,
        Some(&mut ShowFailsafeTask::new(dialog_id)),
        SHOW_FAILSAFE_MS,
    );
}

fn run_ready_fallback(dialog_id: u64) {
    let target = DIALOGS.with_borrow(|map| {
        let entry = map.get(&dialog_id)?;
        if entry.shown || entry.hidden_for_tab_switch {
            return None;
        }
        let frame = entry
            .browser_view
            .as_ref()?
            .browser()?
            .main_frame()?;
        Some((frame, entry.key.clone()))
    });
    let Some((frame, key)) = target else {
        return;
    };
    // Chromium may throttle requestAnimationFrame while a child CefWindow is
    // not yet visible. Force a synchronous layout measurement of #card here.
    let script = format!(
        "(()=>{{const c=document.getElementById('card');if(!c)return;\
         const r=c.getBoundingClientRect();\
         const w=Math.max(1,Math.ceil(r.width)),h=Math.max(1,Math.ceil(r.height));\
         location.href='oxyd-dialog:'+encodeURIComponent({})+'/ready?w='+w+'&h='+h;}})()",
        json!(key)
    );
    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
}

fn run_show_failsafe(dialog_id: u64) {
    let fallback_size = DIALOGS.with_borrow(|map| {
        let entry = map.get(&dialog_id)?;
        if entry.shown || entry.hidden_for_tab_switch {
            return None;
        }
        Some(entry.measured_size.unwrap_or_else(|| default_card_size(entry.kind)))
    });
    if let Some(size) = fallback_size {
        show_or_resize_dialog(dialog_id, size);
    }
}

fn check_blur_dismiss(dialog_id: u64) {
    let should_dismiss = DIALOGS.with_borrow(|map| {
        let Some(entry) = map.get(&dialog_id) else {
            return false;
        };
        if !matches!(
            entry.mode,
            DisplayMode::Bubble {
                dismiss_on_blur: true,
                ..
            }
        ) {
            return false;
        }
        let past_grace = entry.shown_at.is_some_and(|t| t.elapsed() >= BLUR_GRACE);
        if !past_grace {
            return false;
        }
        entry
            .window
            .as_ref()
            .is_some_and(|w| w.is_closed() == 0 && w.is_active() == 0)
    });
    if should_dismiss {
        complete_dialog(dialog_id, DialogResult::Dismiss, true);
    }
}

// ---------------------------------------------------------------------------
// CEF wrappers (WindowDelegate, Client, RequestHandler, LoadHandler, Tasks)
// ---------------------------------------------------------------------------

wrap_task! {
    struct DialogActionTask {
        dialog_id: u64,
        action: DialogAction,
    }
    impl Task {
        fn execute(&self) {
            handle_dialog_action(self.dialog_id, self.action.clone());
        }
    }
}

wrap_task! {
    struct ReadyFallbackTask {
        dialog_id: u64,
    }
    impl Task {
        fn execute(&self) {
            run_ready_fallback(self.dialog_id);
        }
    }
}

wrap_task! {
    struct ShowFailsafeTask {
        dialog_id: u64,
    }
    impl Task {
        fn execute(&self) {
            run_show_failsafe(self.dialog_id);
        }
    }
}

wrap_task! {
    struct BlurDismissTask {
        dialog_id: u64,
    }
    impl Task {
        fn execute(&self) {
            check_blur_dismiss(self.dialog_id);
        }
    }
}

wrap_task! {
    struct DismissPermissionTask {
        prompt_id: u64,
        browser_id: i32,
    }
    impl Task {
        fn execute(&self) {
            dismiss_permission(self.prompt_id, self.browser_id);
        }
    }
}

wrap_task! {
    struct ResetTabTask {
        browser_id: i32,
        only_js: bool,
    }
    impl Task {
        fn execute(&self) {
            if self.only_js {
                reset_js_dialogs(self.browser_id);
            } else {
                reset_tab(self.browser_id);
            }
        }
    }
}

wrap_task! {
    struct TabActivatedTask {
        window_id: i32,
        browser_id: i32,
    }
    impl Task {
        fn execute(&self) {
            on_tab_activated(self.window_id, self.browser_id);
        }
    }
}

wrap_task! {
    struct BoundsChangedTask {
        window_id: i32,
    }
    impl Task {
        fn execute(&self) {
            on_window_bounds_changed(self.window_id);
        }
    }
}

wrap_task! {
    struct WindowClosedTask {
        window_id: i32,
    }
    impl Task {
        fn execute(&self) {
            on_window_closed(self.window_id);
        }
    }
}

wrap_task! {
    struct DeferredWindowCloseTask {
        window_id: i32,
    }
    impl Task {
        fn execute(&self) {
            if let Some(window) = super::window_by_id(self.window_id)
                && window.is_closed() == 0
            {
                window.close();
            }
        }
    }
}

/// Zeigt ein per Tab-Wechsel verborgenes Modal wieder an (idempotent gegen
/// bereits sichtbare Fenster). Tab-Modals laufen IMMER ueber `present_browser_modal`
/// (`show_as_browser_modal_dialog`), niemals ueber `Window::show()` (das wuerde in
/// CEF `shown_as_browser_modal_` auf false setzen und die Modal-Sperre aufheben).
fn present_dialog_entry_now(dialog_id: u64, activate: bool) {
    enum Plan {
        RevealFresh((i32, i32)),
        ShowAgain {
            win: Window,
            browser_view: Option<BrowserView>,
            target: Option<BrowserView>,
            mode: DisplayMode,
            parent_window_id: i32,
            size: (i32, i32),
        },
    }
    let plan = DIALOGS.with_borrow_mut(|map| {
        let e = map.get_mut(&dialog_id)?;
        e.hidden_for_tab_switch = false;
        let size = e.measured_size.unwrap_or_else(|| default_card_size(e.kind));
        if !e.shown {
            return Some(Plan::RevealFresh(size));
        }
        Some(Plan::ShowAgain {
            win: e.window.clone()?,
            browser_view: e.browser_view.clone(),
            target: e.target_browser_view.clone(),
            mode: e.mode,
            parent_window_id: e.parent_window_id,
            size,
        })
    });
    match plan {
        Some(Plan::RevealFresh(size)) => show_or_resize_dialog(dialog_id, size),
        Some(Plan::ShowAgain {
            win,
            browser_view,
            target,
            mode,
            parent_window_id,
            size,
        }) => {
            if win.is_closed() != 0 {
                return;
            }
            if let (Some(bv), Some(target)) = (browser_view.as_ref(), target) {
                let s = Size {
                    width: size.0,
                    height: size.1,
                };
                present_browser_modal(&win, bv, &target, &s, activate);
            } else {
                let rect = super::window_by_id(parent_window_id)
                    .map(|p| compute_dialog_bounds(mode, parent_window_id, &p, size))
                    .unwrap_or_else(|| win.bounds());
                win.set_bounds(Some(&rect));
                win.layout();
                win.show();
                apply_win11_rounded_corners(&win);
                if activate {
                    win.activate();
                    if let Some(bv) = browser_view {
                        bv.request_focus();
                    }
                }
            }
        }
        None => {}
    }
}

fn surface_modal_for_close(dialog_id: u64, window_id: i32) {
    let owner = DIALOGS.with_borrow(|map| {
        map.get(&dialog_id)
            .and_then(|e| owner_tab_for_tab_visibility(e.mode, e.kind, e.is_toast))
    });
    if let Some(bid) = owner
        && super::active_browser_id(window_id) != Some(bid)
    {
        super::in_window(window_id, || super::activate_tab_by_browser_id(bid));
    }
    // Als Task nach dem Tab-Wechsel zeigen (laeuft dann auch nach view.request_focus()
    // aus switch()). Idempotent, falls on_tab_activated bereits einen Task plante.
    let mut task = PresentDialogEntryTask::new(dialog_id);
    post_task(ThreadId::UI, Some(&mut task));
}

wrap_task! {
    struct PresentDialogEntryTask {
        dialog_id: u64,
    }
    impl Task {
        fn execute(&self) {
            present_dialog_entry_now(self.dialog_id, true);
        }
    }
}

wrap_task! {
    struct SurfaceHiddenModalTask {
        dialog_id: u64,
        window_id: i32,
    }
    impl Task {
        fn execute(&self) {
            surface_modal_for_close(self.dialog_id, self.window_id);
        }
    }
}

wrap_task! {
    struct RefreshThemeTask;
    impl Task {
        fn execute(&self) {
            refresh_theme();
        }
    }
}

wrap_request_handler! {
    struct DialogRequestHandler {
        dialog_id: u64,
        key: String,
    }
    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: i32,
            _is_redirect: i32,
        ) -> i32 {
            if frame.is_none_or(|f| f.is_main() == 0) {
                return 1;
            }
            let Some(request) = request else {
                return 1;
            };
            let url = CefString::from(&request.url()).to_string();
            if DIALOG_URL.with(|expected| *expected == url) {
                return 0;
            }
            if let Some(action) = parse_dialog_action(&url, &self.key) {
                let mut task = DialogActionTask::new(self.dialog_id, action);
                post_task(ThreadId::UI, Some(&mut task));
            }
            1
        }
    }
}

wrap_load_handler! {
    struct DialogLoadHandler {
        dialog_id: u64,
    }
    impl LoadHandler {
        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _http_status_code: i32,
        ) {
            let Some(frame) = frame else { return };
            if frame.is_main() == 0 {
                return;
            }
            let url = CefString::from(&frame.url()).to_string();
            if DIALOG_URL.with(|expected| *expected == url) {
                send_initial_render(self.dialog_id, frame);
            }
        }
    }
}

wrap_context_menu_handler! {
    struct DialogContextMenu;
    impl ContextMenuHandler {
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            if let Some(model) = model {
                model.clear();
            }
        }
        fn run_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> i32 {
            if let Some(callback) = callback {
                callback.cancel();
            }
            1
        }
    }
}

wrap_client! {
    struct DialogClient {
        dialog_id: u64,
        key: String,
    }
    impl Client {
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(DialogRequestHandler::new(self.dialog_id, self.key.clone()))
        }
        fn load_handler(&self) -> Option<LoadHandler> {
            Some(DialogLoadHandler::new(self.dialog_id))
        }
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(DialogContextMenu::new())
        }
    }
}

fn preferred_dialog_size(dialog_id: u64, fallback: &Size) -> Size {
    DIALOGS
        .with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|map| {
                    map.get(&dialog_id)
                        .and_then(|entry| entry.resolved_size.or(entry.measured_size))
                })
        })
        .map(|(width, height)| Size { width, height })
        .unwrap_or_else(|| fallback.clone())
}

wrap_browser_view_delegate! {
    struct DialogBrowserViewDelegate {
        dialog_id: u64,
        preferred: Size,
    }
    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            preferred_dialog_size(self.dialog_id, &self.preferred)
        }
    }
    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_window_delegate! {
    struct DialogWindowDelegate {
        dialog_id: u64,
        parent: Window,
        initial: Rect,
        window_modal: bool,
    }
    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            let fallback = Size {
                width: self.initial.width,
                height: self.initial.height,
            };
            preferred_dialog_size(self.dialog_id, &fallback)
        }
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(theme::palette().surface);
            }
        }
    }
    impl PanelDelegate {}
    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let Some(window) = window else { return };
            window.set_background_color(theme::palette().surface);
            let _ = window.set_to_fill_layout();
            let browser_view = DIALOGS.with_borrow_mut(|map| {
                let entry = map.get_mut(&self.dialog_id)?;
                entry.window = Some(window.clone());
                entry.browser_view.clone()
            });
            if let Some(browser_view) = browser_view {
                window.add_child_view(Some(&mut View::from(&browser_view)));
                window.layout();
            }
            apply_win11_rounded_corners(window);
        }

        fn on_window_closing(&self, _window: Option<&mut Window>) {
            complete_dialog(self.dialog_id, DialogResult::Dismiss, false);
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            complete_dialog(self.dialog_id, DialogResult::Dismiss, false);
        }

        fn on_window_activation_changed(&self, _window: Option<&mut Window>, active: i32) {
            if active != 0 {
                return;
            }
            let schedule = DIALOGS.with_borrow(|map| {
                let Some(entry) = map.get(&self.dialog_id) else {
                    return false;
                };
                matches!(
                    entry.mode,
                    DisplayMode::Bubble {
                        dismiss_on_blur: true,
                        ..
                    }
                ) && entry.shown_at.is_some_and(|t| t.elapsed() >= BLUR_GRACE)
            });
            if schedule {
                post_delayed_task(
                    ThreadId::UI,
                    Some(&mut BlurDismissTask::new(self.dialog_id)),
                    BLUR_RECHECK_MS,
                );
            }
        }

        fn on_key_event(&self, _window: Option<&mut Window>, event: Option<&KeyEvent>) -> i32 {
            let Some(event) = event else { return 0 };
            if (event.type_ == KeyEventType::RAWKEYDOWN || event.type_ == KeyEventType::KEYDOWN)
                && event.windows_key_code == 27
            {
                let mut task = DialogActionTask::new(self.dialog_id, DialogAction::Dismiss);
                post_task(ThreadId::UI, Some(&mut task));
                return 1;
            }
            0
        }

        fn parent_window(
            &self,
            _window: Option<&mut Window>,
            is_menu: Option<&mut ::std::os::raw::c_int>,
            can_activate_menu: Option<&mut ::std::os::raw::c_int>,
        ) -> Option<Window> {
            if let Some(flag) = is_menu {
                *flag = 0;
            }
            if let Some(flag) = can_activate_menu {
                *flag = 0;
            }
            Some(self.parent.clone())
        }

        fn is_window_modal_dialog(&self, _window: Option<&mut Window>) -> i32 {
            i32::from(self.window_modal)
        }

        fn initial_bounds(&self, _window: Option<&mut Window>) -> Rect {
            self.initial.clone()
        }

        fn is_frameless(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_resize(&self, _window: Option<&mut Window>) -> i32 {
            0
        }

        fn can_maximize(&self, _window: Option<&mut Window>) -> i32 {
            0
        }

        fn can_minimize(&self, _window: Option<&mut Window>) -> i32 {
            0
        }

        fn can_close(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn window_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

// ---------------------------------------------------------------------------
// Native Windows 11 File Dialogs via BrowserHost::run_file_dialog
// ---------------------------------------------------------------------------

struct OnceFileCallback {
    cb: Option<Box<dyn FnOnce(Option<PathBuf>)>>,
}

impl OnceFileCallback {
    #[cfg(test)]
    fn invoke(&mut self, path: Option<PathBuf>) {
        if let Some(cb) = self.cb.take() {
            cb(path);
        }
    }
}

impl Drop for OnceFileCallback {
    fn drop(&mut self) {
        if let Some(cb) = self.cb.take() {
            cb(None);
        }
    }
}

wrap_run_file_dialog_callback! {
    struct FileDialogCallback {
        slot: Rc<RefCell<OnceFileCallback>>,
    }
    impl RunFileDialogCallback {
        fn on_file_dialog_dismissed(&self, file_paths: Option<&mut CefStringList>) {
            let picked = file_paths
                .and_then(|list| std::mem::take(list).into_iter().next())
                .filter(|path| !path.is_empty())
                .map(PathBuf::from);
            let cb = self.slot.borrow_mut().cb.take();
            if let Some(cb) = cb {
                cb(picked);
            }
        }
    }
}

fn run_native_file_dialog(
    mode: FileDialogMode,
    title: &str,
    default_path: &str,
    accept_filters: &[&str],
    on_done: impl FnOnce(Option<PathBuf>) + 'static,
) {
    if currently_on(ThreadId::UI) == 0 || crate::shared::headless_active() {
        on_done(None);
        return;
    }
    let Some(host) = super::active_browser_host() else {
        on_done(None);
        return;
    };
    let slot = Rc::new(RefCell::new(OnceFileCallback {
        cb: Some(Box::new(on_done)),
    }));
    let title_cef = (!title.is_empty()).then(|| CefString::from(title));
    let default_cef = (!default_path.is_empty()).then(|| CefString::from(default_path));
    let mut filters = CefStringList::new();
    for filter in accept_filters {
        if !filter.is_empty() {
            filters.append(filter);
        }
    }
    let mut callback = FileDialogCallback::new(slot);
    host.run_file_dialog(
        mode,
        title_cef.as_ref(),
        default_cef.as_ref(),
        (!accept_filters.is_empty()).then_some(&mut filters),
        Some(&mut callback),
    );
}

// ---------------------------------------------------------------------------
// Public high-level API (UI thread)
// ---------------------------------------------------------------------------

/// Shows an anchored Chrome-style permission bubble for `browser_id`.
/// Automatically hides on tab switch and restores when switching back.
#[allow(dead_code)]
pub(crate) fn show_permission(
    browser_id: i32,
    prompt_id: Option<u64>,
    icon: &str,
    title: &str,
    message: &str,
    on_done: impl FnOnce(DialogResult) + 'static,
) {
    open_dialog(
        OpenParams {
            kind: "permission",
            mode: DisplayMode::Bubble {
                anchor: Anchor::Permission,
                browser_id: Some(browser_id),
                dismiss_on_blur: false,
            },
            prompt_id,
            is_toast: false,
            target_window_id: None,
            title: title.to_owned(),
            subtitle: String::new(),
            message: message.to_owned(),
            icon: icon.to_owned(),
            primary_label: Some("Zulassen".into()),
            secondary_label: Some("Blockieren".into()),
            danger_label: None,
            action_label: None,
            show_close: true,
            fields: json!({}),
            auto_dismiss_ms: 0,
        },
        on_done,
    );
}

/// Closes an open permission bubble identified by (`prompt_id`, `browser_id`)
/// and resolves its pending callback with `DialogResult::Dismiss`. Prompt-IDs
/// sind nur innerhalb eines WebContents eindeutig (Tab A und Tab B koennen beide
/// `prompt_id == 1` haben), daher immer mit `browser_id` filtern.
#[allow(dead_code)]
pub(crate) fn dismiss_permission(prompt_id: u64, browser_id: i32) {
    if currently_on(ThreadId::UI) == 0 {
        post_task(
            ThreadId::UI,
            Some(&mut DismissPermissionTask::new(prompt_id, browser_id)),
        );
        return;
    }
    close_matching_dialogs(|e| e.browser_id == Some(browser_id) && e.prompt_id == Some(prompt_id));
}

/// Shows a tab-modal (`browser_id: Some(id)`) or centered window-modal
/// (`browser_id: None`) sheet covering alert, confirm, prompt, beforeunload,
/// HTTP auth, and error dialogs.
#[allow(dead_code)]
pub(crate) fn show_modal(
    browser_id: Option<i32>,
    spec: ModalSpec,
    on_done: impl FnOnce(DialogResult) + 'static,
) {
    let fields = match spec.kind {
        ModalKind::Prompt => json!({
            "value": spec.default_value,
            "placeholder": spec.placeholder,
            "label": spec.field_label,
        }),
        ModalKind::Auth => json!({
            "username": spec.username,
            "password": "",
        }),
        _ => json!({}),
    };
    open_dialog(
        OpenParams {
            kind: spec.kind.as_str(),
            mode: DisplayMode::TabModal { browser_id },
            prompt_id: None,
            target_window_id: None,
            is_toast: false,
            title: spec.title,
            subtitle: spec.subtitle,
            message: spec.message,
            icon: spec.icon,
            primary_label: (!spec.primary_label.is_empty()).then_some(spec.primary_label),
            secondary_label: spec.secondary_label,
            danger_label: None,
            action_label: None,
            show_close: spec.show_close,
            fields,
            auto_dismiss_ms: 0,
        },
        on_done,
    );
}

fn is_js_dialog_kind(kind: &str) -> bool {
    matches!(kind, "alert" | "confirm" | "prompt" | "beforeunload")
}

/// Closes all open dialogs belonging to `browser_id` (tab close) and invokes
/// pending callbacks with `DialogResult::Dismiss`.
pub(crate) fn reset_tab(browser_id: i32) {
    if currently_on(ThreadId::UI) == 0 {
        post_task(ThreadId::UI, Some(&mut ResetTabTask::new(browser_id, false)));
        return;
    }
    // Zuerst wartende Modale dieses Tabs entfernen, damit complete_dialog beim
    // Schliessen offener Modale keinen neuen Modal dieses Tabs mehr hochholt.
    purge_queued_modals_where(|m| m.browser_id == Some(browser_id));
    close_matching_dialogs(|e| e.browser_id == Some(browser_id));
}

/// Closes only open JavaScript dialogs (`alert`/`confirm`/`prompt`/`beforeunload`)
/// of `browser_id` after CEF's `on_reset_dialog_state`. HTTP-Auth, Berechtigungen,
/// Editor- und Lesezeichen-Rueckfragen desselben Tabs duerfen von einem JS-Dialog
/// (bzw. dessen `cont()`) nicht mitgeschlossen werden.
pub(crate) fn reset_js_dialogs(browser_id: i32) {
    if currently_on(ThreadId::UI) == 0 {
        post_task(ThreadId::UI, Some(&mut ResetTabTask::new(browser_id, true)));
        return;
    }
    purge_queued_modals_where(|m| {
        m.browser_id == Some(browser_id) && is_js_dialog_kind(m.kind)
    });
    close_matching_dialogs(|e| e.browser_id == Some(browser_id) && is_js_dialog_kind(e.kind));
}

/// Shows the unified Chrome-style Bookmark Editor bubble.
#[allow(dead_code)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn show_bookmark_editor(
    anchor: Anchor,
    title_header: &str,
    initial_title: &str,
    initial_url: Option<&str>,
    current_folder: &str,
    folders: Vec<String>,
    can_remove: bool,
    on_done: impl FnOnce(DialogResult) + 'static,
) {
    open_dialog(
        OpenParams {
            kind: "bookmark",
            mode: DisplayMode::Bubble {
                anchor,
                browser_id: None,
                dismiss_on_blur: true,
            },
            prompt_id: None,
            target_window_id: None,
            is_toast: false,
            title: title_header.to_owned(),
            subtitle: String::new(),
            message: String::new(),
            icon: "bookmark".into(),
            primary_label: Some("Fertig".into()),
            secondary_label: Some("Abbrechen".into()),
            danger_label: can_remove.then(|| "Entfernen".into()),
            action_label: None,
            show_close: true,
            fields: json!({
                "title": initial_title,
                "url": initial_url,
                "folder": current_folder,
                "folders": folders,
            }),
            auto_dismiss_ms: 0,
        },
        on_done,
    );
}

/// Shows an anchored single-field prompt bubble for bookmark folders.
#[allow(dead_code)]
pub(crate) fn show_folder_prompt(
    anchor: Anchor,
    title_header: &str,
    initial_name: &str,
    on_done: impl FnOnce(DialogResult) + 'static,
) {
    open_dialog(
        OpenParams {
            kind: "folder",
            mode: DisplayMode::Bubble {
                anchor,
                browser_id: None,
                dismiss_on_blur: true,
            },
            prompt_id: None,
            target_window_id: None,
            is_toast: false,
            title: title_header.to_owned(),
            subtitle: String::new(),
            message: String::new(),
            icon: "folder".into(),
            primary_label: Some("Speichern".into()),
            secondary_label: Some("Abbrechen".into()),
            danger_label: None,
            action_label: None,
            show_close: true,
            fields: json!({
                "value": initial_name,
                "label": "Ordnername",
                "placeholder": "Ordnername eingeben",
            }),
            auto_dismiss_ms: 0,
        },
        on_done,
    );
}

/// Shows an anchored single-field prompt bubble under the tab strip to save the
/// current window's tabs as a workspace.
#[allow(dead_code)]
pub(crate) fn show_workspace_prompt(
    initial_name: &str,
    on_done: impl FnOnce(DialogResult) + 'static,
) {
    open_dialog(
        OpenParams {
            kind: "workspace",
            mode: DisplayMode::Bubble {
                anchor: Anchor::TabStrip,
                browser_id: None,
                dismiss_on_blur: true,
            },
            prompt_id: None,
            target_window_id: None,
            is_toast: false,
            title: "In Arbeitsbereich speichern".into(),
            subtitle: String::new(),
            message: String::new(),
            icon: "workspace".into(),
            primary_label: Some("Speichern".into()),
            secondary_label: Some("Abbrechen".into()),
            danger_label: None,
            action_label: None,
            show_close: true,
            fields: json!({
                "value": initial_name,
                "label": "Name des Arbeitsbereichs",
                "placeholder": "z. B. Recherche",
            }),
            auto_dismiss_ms: 0,
        },
        on_done,
    );
}

/// Shows a compact, non-blocking toast bubble anchored below the toolbar.
#[allow(dead_code)]
pub(crate) fn show_toast(
    icon: &str,
    title: &str,
    message: &str,
    action_label: Option<&str>,
    auto_dismiss_ms: u32,
    on_action: Option<Box<dyn FnOnce()>>,
) {
    show_toast_targeted(None, icon, title, message, action_label, auto_dismiss_ms, on_action);
}

/// Shows a toast in a specific target window (`None` = currently active window).
#[allow(clippy::too_many_arguments)]
pub(crate) fn show_toast_targeted(
    target_window_id: Option<i32>,
    icon: &str,
    title: &str,
    message: &str,
    action_label: Option<&str>,
    auto_dismiss_ms: u32,
    on_action: Option<Box<dyn FnOnce()>>,
) {
    open_dialog(
        OpenParams {
            kind: "toast",
            mode: DisplayMode::Bubble {
                anchor: Anchor::Toast,
                browser_id: None,
                dismiss_on_blur: false,
            },
            prompt_id: None,
            is_toast: true,
            target_window_id,
            title: title.to_owned(),
            subtitle: String::new(),
            message: message.to_owned(),
            icon: icon.to_owned(),
            primary_label: None,
            secondary_label: None,
            danger_label: None,
            action_label: action_label.map(str::to_owned),
            show_close: true,
            fields: json!({}),
            auto_dismiss_ms,
        },
        move |result| {
            if matches!(result, DialogResult::Action)
                && let Some(action) = on_action
            {
                action();
            }
        },
    );
}

/// Opens a native Windows 11 in-process file open dialog via CEF
/// `BrowserHost::run_file_dialog`.
#[allow(dead_code)]
pub(crate) fn open_file(
    title: &str,
    default_path: &str,
    accept_filters: &[&str],
    on_done: impl FnOnce(Option<PathBuf>) + 'static,
) {
    run_native_file_dialog(
        FileDialogMode::OPEN,
        title,
        default_path,
        accept_filters,
        on_done,
    );
}

/// Opens a native Windows 11 in-process file save dialog via CEF
/// `BrowserHost::run_file_dialog`.
#[allow(dead_code)]
pub(crate) fn save_file(
    title: &str,
    default_path: &str,
    accept_filters: &[&str],
    on_done: impl FnOnce(Option<PathBuf>) + 'static,
) {
    run_native_file_dialog(
        FileDialogMode::SAVE,
        title,
        default_path,
        accept_filters,
        on_done,
    );
}

// ---------------------------------------------------------------------------
// Lifecycle hooks invoked from chrome.rs
// ---------------------------------------------------------------------------

/// Updates per-tab bubble and tab-modal visibility and dismisses transient
/// bubbles when the user switches tabs in `window_id`.
pub(crate) fn on_tab_activated(window_id: i32, browser_id: i32) {
    if currently_on(ThreadId::UI) == 0 {
        post_task(
            ThreadId::UI,
            Some(&mut TabActivatedTask::new(window_id, browser_id)),
        );
        return;
    }
    // Switching tabs closes transient dismiss-on-blur popups on this window.
    close_matching_dialogs(|e| {
        e.parent_window_id == window_id
            && matches!(
                e.mode,
                DisplayMode::Bubble {
                    dismiss_on_blur: true,
                    ..
                }
            )
    });

    let mut to_hide = Vec::new();
    let mut to_present_ids = Vec::new();

    DIALOGS.with_borrow_mut(|map| {
        for (dialog_id, entry) in map.iter_mut() {
            if entry.parent_window_id != window_id {
                continue;
            }
            let Some(owner_bid) =
                owner_tab_for_tab_visibility(entry.mode, entry.kind, entry.is_toast)
            else {
                continue;
            };
            let Some(win) = entry.window.clone() else {
                continue;
            };
            if win.is_closed() != 0 {
                continue;
            }
            if owner_bid != browser_id {
                if !entry.hidden_for_tab_switch {
                    entry.hidden_for_tab_switch = true;
                    to_hide.push(win);
                }
            } else if entry.hidden_for_tab_switch {
                entry.hidden_for_tab_switch = false;
                // entry.shown bleibt unveraendert: present_dialog_entry_now laeuft
                // als UI-Task nach switch() und zeigt den Modal entweder zum ersten
                // Mal ueber show_or_resize_dialog oder als Browser-Modal erneut an.
                to_present_ids.push(*dialog_id);
            }
        }
    });

    for win in to_hide {
        if win.is_closed() == 0 {
            win.hide();
        }
    }
    for id in to_present_ids {
        post_task(ThreadId::UI, Some(&mut PresentDialogEntryTask::new(id)));
    }
}

/// Repositions visible anchored bubbles and window-centered modals when the
/// parent window moves, resizes, or changes DPI.
pub(crate) fn on_window_bounds_changed(window_id: i32) {
    if window_id == 0 {
        return;
    }
    if currently_on(ThreadId::UI) == 0 {
        post_task(ThreadId::UI, Some(&mut BoundsChangedTask::new(window_id)));
        return;
    }
    let Some(parent) = super::window_by_id(window_id) else {
        return;
    };
    let updates: Vec<(Window, Rect)> = DIALOGS.with_borrow(|map| {
        map.values()
            .filter_map(|entry| {
                if entry.parent_window_id != window_id
                    || !entry.shown
                    || entry.hidden_for_tab_switch
                    || entry.target_browser_view.is_some()
                {
                    return None;
                }
                let win = entry.window.clone()?;
                if win.is_closed() != 0 {
                    return None;
                }
                let size = entry
                    .measured_size
                    .unwrap_or_else(|| default_card_size(entry.kind));
                let rect = compute_dialog_bounds(entry.mode, window_id, &parent, size);
                Some((win, rect))
            })
            .collect()
    });
    for (win, rect) in updates {
        if win.is_closed() == 0 {
            win.set_bounds(Some(&rect));
        }
    }
}

/// Closes all dialogs owned by `window_id` and invokes pending callbacks with
/// `DialogResult::Dismiss`.
pub(crate) fn on_window_closed(window_id: i32) {
    if currently_on(ThreadId::UI) == 0 {
        post_task(ThreadId::UI, Some(&mut WindowClosedTask::new(window_id)));
        return;
    }
    PENDING_WINDOW_CLOSE.with_borrow_mut(|set| {
        set.remove(&window_id);
    });
    purge_queued_modals_where(|m| m.parent_window_id == window_id);
    close_matching_dialogs(|e| e.parent_window_id == window_id);
}

/// Live-updates theme classes and accent overrides on all currently open
/// dialogs without resetting user form inputs.
pub(crate) fn refresh_theme() {
    if currently_on(ThreadId::UI) == 0 {
        post_task(ThreadId::UI, Some(&mut RefreshThemeTask::new()));
        return;
    }
    let (theme_name, cool, tor, mod_theme) = current_theme_fields();
    let is_light = theme_name == "light";
    let surface = theme::palette().surface;
    let accent = mod_theme
        .get("accent")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let on_accent = mod_theme
        .get("on_accent")
        .and_then(Value::as_str)
        .map(str::to_owned);

    let targets: Vec<(Option<Window>, Option<Frame>)> = DIALOGS.with_borrow(|map| {
        map.values()
            .map(|entry| {
                let win = entry.window.clone();
                let frame = entry
                    .browser_view
                    .as_ref()
                    .and_then(|bv| bv.browser())
                    .and_then(|b| b.main_frame());
                (win, frame)
            })
            .collect()
    });

    let script = format!(
        "(()=>{{const r=document.documentElement;\
         r.classList.toggle('light',{is_light});\
         r.classList.toggle('dark',{is_dark});\
         r.classList.toggle('cool',{cool});\
         r.classList.toggle('tor',{tor});\
         const a={accent_json},oa={on_accent_json};\
         if(a)r.style.setProperty('--accent',a);else r.style.removeProperty('--accent');\
         if(oa)r.style.setProperty('--on-accent',oa);else r.style.removeProperty('--on-accent');}})()",
        is_dark = !is_light,
        accent_json = json!(accent),
        on_accent_json = json!(on_accent),
    );
    let js = CefString::from(script.as_str());

    for (win, frame) in targets {
        if let Some(win) = win
            && win.is_closed() == 0
        {
            win.set_background_color(surface);
            apply_win11_rounded_corners(&win);
        }
        if let Some(frame) = frame {
            frame.execute_java_script(Some(&js), None, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_browser_url_validation_allows_only_http_and_https_with_host() {
        assert_eq!(
            validate_external_browser_url("https://www.netflix.com/watch/123?t=5"),
            Some("https://www.netflix.com/watch/123?t=5".to_owned())
        );
        assert_eq!(
            validate_external_browser_url("  http://localhost:8080/page  "),
            Some("http://localhost:8080/page".to_owned())
        );
        assert!(is_external_browser_url("https://example.org/"));

        for rejected in [
            "",
            "   ",
            "file:///C:/Windows/System32/cmd.exe",
            "javascript:alert(1)",
            "data:text/html,<h1>x</h1>",
            "chrome://settings",
            "oxyd://settings",
            "about:blank",
            "ftp://example.com/file",
            "ms-msdt:/id PCWDiagnostic",
            "cmd.exe",
            "\\\\server\\share\\file.exe",
            "https://example.com/\r\ncalc.exe",
            "https://example.com/\0bad",
            "http://",
        ] {
            assert_eq!(
                validate_external_browser_url(rejected),
                None,
                "URL should have been rejected: {rejected:?}"
            );
            assert!(!is_external_browser_url(rejected));
        }
    }

    #[test]
    fn query_and_action_parsing_validates_key_verb_and_parameters() {
        let key = "0123456789abcdef0123456789abcdef";

        assert_eq!(
            parse_dialog_action(&format!("oxyd-dialog:{key}/ready?w=368&h=214"), key),
            Some(DialogAction::Ready {
                width: 368,
                height: 214,
            })
        );
        // Oversized / undersized ready dimensions are clamped safely.
        assert_eq!(
            parse_dialog_action(&format!("oxyd-dialog:{key}/ready?w=50&h=9999"), key),
            Some(DialogAction::Ready {
                width: MIN_DIALOG_WIDTH,
                height: MAX_DIALOG_HEIGHT,
            })
        );
        assert_eq!(
            parse_dialog_action(&format!("oxyd-dialog:{key}/ready?w=0&h=100"), key),
            None
        );

        let submit = parse_dialog_action(
            &format!(
                "oxyd-dialog:{key}/submit?title=Hallo%20Welt&url=https%3A%2F%2Fexample.com%2F%3Fa%3D1&folder=Arbeit&new_folder="
            ),
            key,
        );
        match submit {
            Some(DialogAction::Submit(map)) => {
                assert_eq!(map.get("title").map(String::as_str), Some("Hallo Welt"));
                assert_eq!(
                    map.get("url").map(String::as_str),
                    Some("https://example.com/?a=1")
                );
                assert_eq!(map.get("folder").map(String::as_str), Some("Arbeit"));
                assert_eq!(map.get("new_folder").map(String::as_str), Some(""));
            }
            other => panic!("expected Submit, got {other:?}"),
        }

        assert_eq!(
            parse_dialog_action(&format!("oxyd-dialog:{key}/secondary"), key),
            Some(DialogAction::Secondary)
        );
        assert_eq!(
            parse_dialog_action(&format!("oxyd-dialog:{key}/dismiss"), key),
            Some(DialogAction::Dismiss)
        );
        assert_eq!(
            parse_dialog_action(&format!("oxyd-dialog:{key}/danger"), key),
            Some(DialogAction::Danger)
        );
        assert_eq!(
            parse_dialog_action(&format!("oxyd-dialog:{key}/action"), key),
            Some(DialogAction::Action)
        );

        // Wrong key, wrong scheme, unknown verb, or empty expected key must fail.
        assert_eq!(
            parse_dialog_action("oxyd-dialog:deadbeef/dismiss", key),
            None
        );
        assert_eq!(
            parse_dialog_action(&format!("https://evil.test/oxyd-dialog:{key}/dismiss"), key),
            None
        );
        assert_eq!(
            parse_dialog_action(&format!("oxyd-dialog:{key}/unknown"), key),
            None
        );
        assert_eq!(parse_dialog_action("oxyd-dialog:/dismiss", ""), None);
    }

    #[test]
    fn bubble_clamping_stays_visible_at_100_125_and_150_percent_dpi() {
        // Simulated 1920x1080 monitor work area in DIP at 100%, 125%, and 150% DPI.
        let dpi_work_areas = [
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1040,
            }, // 100%
            Rect {
                x: 0,
                y: 0,
                width: 1536,
                height: 832,
            }, // 125%
            Rect {
                x: 0,
                y: 0,
                width: 1280,
                height: 693,
            }, // 150%
        ];

        for work in dpi_work_areas {
            // Window positioned near right/bottom edge (even partially off-screen).
            let parent = Rect {
                x: work.width - 700,
                y: 40,
                width: 820,
                height: work.height - 20,
            };
            // Permission bubble anchored top-left.
            let perm_anchor = Rect {
                x: parent.x + 120,
                y: parent.y + 84,
                width: 28,
                height: 30,
            };
            let perm = compute_bubble_bounds(
                &perm_anchor,
                BubbleAlign::Left,
                (368, 190),
                &parent,
                &work,
            );
            assert!(perm.x >= work.x + EDGE_MARGIN);
            assert!(perm.x + perm.width <= work.x + work.width - EDGE_MARGIN);
            assert!(perm.y >= work.y + EDGE_MARGIN);
            assert!(perm.y + perm.height <= work.y + work.height - EDGE_MARGIN);

            // Toast bubble anchored top-right (near overflowing right window edge).
            let toast_anchor = Rect {
                x: parent.x + parent.width - 44,
                y: parent.y + 84,
                width: 34,
                height: 36,
            };
            let toast = compute_bubble_bounds(
                &toast_anchor,
                BubbleAlign::Right,
                (368, 110),
                &parent,
                &work,
            );
            assert!(toast.x >= work.x + EDGE_MARGIN);
            assert!(toast.x + toast.width <= work.x + work.width - EDGE_MARGIN);
            assert!(toast.y >= work.y + EDGE_MARGIN);
            assert!(toast.y + toast.height <= work.y + work.height - EDGE_MARGIN);

            // Anchor near bottom of screen flips cleanly above the anchor.
            let low_anchor = Rect {
                x: parent.x + 60,
                y: work.height - 40,
                width: 32,
                height: 28,
            };
            let flipped = compute_bubble_bounds(
                &low_anchor,
                BubbleAlign::Left,
                (384, 280),
                &parent,
                &work,
            );
            assert!(flipped.y + flipped.height <= low_anchor.y);
            assert!(flipped.y >= work.y + EDGE_MARGIN);
        }
    }

    #[test]
    fn bubble_and_centered_bounds_handle_negative_multimonitor_coordinates() {
        let left_monitor = Rect {
            x: -1280,
            y: 0,
            width: 1280,
            height: 720,
        };
        let parent = Rect {
            x: -1200,
            y: 20,
            width: 1000,
            height: 660,
        };
        let anchor = Rect {
            x: -260,
            y: 96,
            width: 34,
            height: 36,
        };
        let bubble = compute_bubble_bounds(
            &anchor,
            BubbleAlign::Right,
            (384, 260),
            &parent,
            &left_monitor,
        );
        assert!(bubble.x >= left_monitor.x + EDGE_MARGIN);
        assert!(bubble.x + bubble.width <= left_monitor.x + left_monitor.width - EDGE_MARGIN);

        let modal = compute_centered_bounds((420, 220), &parent, &left_monitor);
        assert_eq!(modal.width, 420);
        assert_eq!(modal.height, 220);
        assert!(modal.x >= left_monitor.x + EDGE_MARGIN);
        assert!(modal.x + modal.width <= left_monitor.x + left_monitor.width - EDGE_MARGIN);
        assert!(modal.y >= left_monitor.y + EDGE_MARGIN);
        assert!(modal.y + modal.height <= left_monitor.y + left_monitor.height - EDGE_MARGIN);
    }

    #[test]
    fn once_file_callback_fires_at_most_once_and_defaults_to_none_on_drop() {
        let count = Rc::new(RefCell::new(Vec::<Option<PathBuf>>::new()));
        {
            let log = count.clone();
            let mut slot = OnceFileCallback {
                cb: Some(Box::new(move |p| log.borrow_mut().push(p))),
            };
            slot.invoke(Some(PathBuf::from("test.html")));
            slot.invoke(Some(PathBuf::from("second.html")));
        }
        assert_eq!(*count.borrow(), vec![Some(PathBuf::from("test.html"))]);

        let dropped = Rc::new(RefCell::new(Vec::<Option<PathBuf>>::new()));
        {
            let log = dropped.clone();
            let _slot = OnceFileCallback {
                cb: Some(Box::new(move |p| log.borrow_mut().push(p))),
            };
        }
        assert_eq!(*dropped.borrow(), vec![None]);
    }

    #[test]
    fn window_close_deferral_distinguishes_modals_and_beforeunload() {
        assert_eq!(classify_window_close(std::iter::empty()), CloseDeferral::AllowClose);
        assert_eq!(
            classify_window_close(["alert"]),
            CloseDeferral::DeferAndResumeAfterModal
        );
        assert_eq!(
            classify_window_close(["confirm", "auth"]),
            CloseDeferral::DeferAndResumeAfterModal
        );
        assert_eq!(
            classify_window_close(["beforeunload"]),
            CloseDeferral::DeferWithoutResume
        );
        assert_eq!(
            classify_window_close(["alert", "beforeunload"]),
            CloseDeferral::DeferWithoutResume
        );
    }

    #[test]
    fn js_dialog_reset_filter_schuetzt_andere_dialogarten() {
        for kind in ["alert", "confirm", "prompt", "beforeunload"] {
            assert!(is_js_dialog_kind(kind), "{kind} ist ein JS-Dialog");
        }
        for kind in ["auth", "permission", "bookmark", "editor", "toast"] {
            assert!(!is_js_dialog_kind(kind), "{kind} darf nicht per JS-Reset sterben");
        }
    }

    fn test_modal_item(
        parent_window_id: i32,
        browser_id: Option<i32>,
        kind: &'static str,
        mode: DisplayMode,
    ) -> QueuedModal {
        let params = OpenParams {
            kind,
            mode,
            prompt_id: None,
            target_window_id: None,
            is_toast: false,
            title: String::new(),
            subtitle: String::new(),
            message: String::new(),
            icon: String::new(),
            primary_label: None,
            secondary_label: None,
            danger_label: None,
            action_label: None,
            show_close: true,
            fields: json!({}),
            auto_dismiss_ms: 0,
        };
        QueuedModal {
            parent_window_id,
            browser_id,
            kind,
            params,
            on_done: Box::new(|_| {}),
        }
    }

    #[test]
    fn modal_queue_ist_fifo_pro_fenster_und_nicht_fensteruebergreifend() {
        let mut q = VecDeque::new();
        let m = DisplayMode::TabModal { browser_id: Some(10) };
        q.push_back(test_modal_item(1, Some(10), "alert", m));
        q.push_back(test_modal_item(2, Some(20), "confirm", m));
        q.push_back(test_modal_item(1, Some(10), "auth", m));
        q.push_back(test_modal_item(1, Some(11), "prompt", m));

        // Fenster 1 liefert nur eigene Modale in FIFO-Reihenfolge; Fenster 2 bleibt liegen.
        let first = pop_queued_modal_for_window(&mut q, 1).expect("erstes Modal");
        assert_eq!(first.kind, "alert");
        let second = pop_queued_modal_for_window(&mut q, 1).expect("zweites Modal");
        assert_eq!(second.kind, "auth");
        assert!(pop_queued_modal_for_window(&mut q, 99).is_none());
        assert_eq!(q.len(), 2);
        assert_eq!(q.front().map(|m| m.kind), Some("confirm"));
        assert_eq!(q.get(1).map(|m| m.kind), Some("prompt"));
    }

    #[test]
    fn modal_queue_purge_sammelt_treffer_und_loest_callbacks_mit_dismiss() {
        let mut q = VecDeque::new();
        let m = DisplayMode::TabModal { browser_id: Some(10) };
        q.push_back(test_modal_item(1, Some(10), "alert", m));
        q.push_back(test_modal_item(1, Some(20), "auth", m));
        q.push_back(test_modal_item(1, Some(10), "prompt", m));

        let mut drained = drain_queued_modals_matching(&mut q, |m| m.browser_id == Some(10));
        assert_eq!(q.len(), 1);
        assert_eq!(q.front().map(|m| m.kind), Some("auth"));
        assert_eq!(drained.len(), 2);

        // Callbacks erst nach dem Queue-Borrow aufrufen (kein RefCell-Panic).
        let seen = Rc::new(RefCell::new(Vec::new()));
        for (idx, item) in drained.iter_mut().enumerate() {
            let sink = seen.clone();
            item.on_done = Box::new(move |r| sink.borrow_mut().push((idx, r)));
        }
        assert!(seen.borrow().is_empty());
        for item in drained {
            (item.on_done)(DialogResult::Dismiss);
        }
        assert_eq!(
            *seen.borrow(),
            vec![(0, DialogResult::Dismiss), (1, DialogResult::Dismiss)]
        );
    }

    #[test]
    fn tab_sichtbarkeit_gehoert_zu_bubbles_und_modals_nicht_zu_toasts() {
        let bid_tab_modal = DisplayMode::TabModal { browser_id: Some(7) };
        let win_modal = DisplayMode::TabModal { browser_id: None };
        let perm_bubble = DisplayMode::Bubble {
            anchor: Anchor::Permission,
            browser_id: Some(7),
            dismiss_on_blur: false,
        };
        let popover = DisplayMode::Bubble {
            anchor: Anchor::Bookmark,
            browser_id: Some(7),
            dismiss_on_blur: true,
        };
        assert_eq!(owner_tab_for_tab_visibility(bid_tab_modal, "alert", false), Some(7));
        assert_eq!(owner_tab_for_tab_visibility(perm_bubble, "permission", false), Some(7));
        assert_eq!(owner_tab_for_tab_visibility(win_modal, "alert", false), None);
        assert_eq!(owner_tab_for_tab_visibility(popover, "bookmark", false), None);
        // Toasts und beforeunload werden beim Tab-Wechsel nicht im Hintergrund verborgen.
        assert_eq!(owner_tab_for_tab_visibility(bid_tab_modal, "alert", true), None);
        assert_eq!(owner_tab_for_tab_visibility(perm_bubble, "permission", true), None);
        assert_eq!(owner_tab_for_tab_visibility(bid_tab_modal, "beforeunload", false), None);
    }

    #[test]
    fn modal_queue_bevorzugt_beforeunload_und_legt_mehrere_fair_ab() {
        let m = DisplayMode::TabModal { browser_id: Some(10) };
        let mut q = VecDeque::new();
        push_queued_modal(&mut q, test_modal_item(1, Some(10), "auth", m));
        push_queued_modal(&mut q, test_modal_item(1, Some(10), "alert", m));
        push_queued_modal(&mut q, test_modal_item(1, Some(10), "beforeunload", m));
        push_queued_modal(&mut q, test_modal_item(1, Some(10), "beforeunload", m));

        // Beide beforeunload stehen vorn (FIFO untereinander), danach auth und alert in FIFO.
        assert_eq!(q[0].kind, "beforeunload");
        assert_eq!(q[1].kind, "beforeunload");
        assert_eq!(q[2].kind, "auth");
        assert_eq!(q[3].kind, "alert");
        assert_eq!(q.len(), 4);
    }

    #[test]
    fn lange_dialogaktion_bleibt_innerhalb_des_url_limits() {
        let key = "0123456789abcdef";
        // ~20 KiB Nutzdaten: frueher (> 16 KiB) verworfen, jetzt unter 256 KiB gueltig.
        let big_value = "x".repeat(20 * 1024);
        let url = format!("oxyd-dialog:{key}/submit?value={big_value}");
        assert!(matches!(
            parse_dialog_action(&url, key),
            Some(DialogAction::Submit(_))
        ));
        assert!(parse_dialog_action(&url, "falscher-key").is_none());
        let too_big = format!("oxyd-dialog:{key}/submit?value={}", "y".repeat(MAX_DIALOG_URL_LEN));
        assert!(parse_dialog_action(&too_big, key).is_none());
    }
}
