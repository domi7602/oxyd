//! The strip has its own client. Only browser IDs cross the action boundary;
//! dragging changes tab order, never the underlying BrowserViews.
use super::{UI, active, for_browser, in_window, is_home, recovery, switch, tab_position, theme};
use cef::*;
use serde_json::json;
use std::cell::RefCell;
use std::collections::VecDeque;

thread_local! {
    static STRIP: String = {
        let html = theme::chrome_html(include_str!("../../../resources/tabs.html"))
            .replace("__WIDTH__", &theme::TAB_MAX_WIDTH.to_string());
        crate::shared::html_data_url(&html)
    };
    // Cache only decoded, re-encoded icons of visited sites, never fetch a
    // bookmark just because the user opened a window. Persisted per profile
    // (never for private/Tor/headless) so bookmark icons survive restarts.
    static ICONS: RefCell<Option<VecDeque<(url::Origin, String)>>> = const { RefCell::new(None) };
}

const MAX_CACHED_ICONS: usize = 128;
const MAX_ICON_DATA_LEN: usize = 45_000;

fn icons_path() -> Option<std::path::PathBuf> {
    super::pages::persistent()
        .then(super::Preferences::path)
        .flatten()
        .map(|p| p.with_extension("favicons.json"))
}

fn valid_icon_data(data: &str) -> bool {
    data.starts_with("data:image/png;base64,") && data.len() <= MAX_ICON_DATA_LEN
}

fn load_icons_from(path: &std::path::Path) -> VecDeque<(url::Origin, String)> {
    let Some(bytes) = crate::shared::read_bounded(path, 8 * 1024 * 1024) else {
        return VecDeque::new();
    };
    let Ok(entries) = serde_json::from_slice::<Vec<(String, String)>>(&bytes) else {
        return VecDeque::new();
    };
    let mut out = VecDeque::new();
    for (raw_origin, data) in entries {
        if out.len() >= MAX_CACHED_ICONS || !valid_icon_data(&data) {
            continue;
        }
        let Ok(url) = url::Url::parse(&raw_origin) else {
            continue;
        };
        if !matches!(url.scheme(), "http" | "https") {
            continue;
        }
        let origin = url.origin();
        if !out.iter().any(|(existing, _)| *existing == origin) {
            out.push_back((origin, data));
        }
    }
    out
}

fn save_icons_to(path: &std::path::Path, icons: &VecDeque<(url::Origin, String)>) {
    let payload: Vec<(String, &str)> = icons
        .iter()
        .take(MAX_CACHED_ICONS)
        .filter(|(_, data)| valid_icon_data(data))
        .map(|(origin, data)| (origin.ascii_serialization(), data.as_str()))
        .collect();
    if let Ok(bytes) = serde_json::to_vec(&payload) {
        let _ = crate::shared::atomic_write(path, &bytes);
    }
}

fn ensure_icons(slot: &mut Option<VecDeque<(url::Origin, String)>>) -> &mut VecDeque<(url::Origin, String)> {
    slot.get_or_insert_with(|| icons_path().map_or_else(VecDeque::new, |p| load_icons_from(&p)))
}

pub(super) fn same_site_origin(a: &url::Origin, b: &url::Origin) -> bool {
    if a == b {
        return true;
    }
    let (
        url::Origin::Tuple(sa, ha, pa),
        url::Origin::Tuple(sb, hb, pb),
    ) = (a, b)
    else {
        return false;
    };
    let ha = ha.to_string();
    let hb = hb.to_string();
    sa == sb
        && pa == pb
        && ha.strip_prefix("www.").unwrap_or(&ha) == hb.strip_prefix("www.").unwrap_or(&hb)
}

fn find_cached_icon(icons: &VecDeque<(url::Origin, String)>, url: &str) -> Option<String> {
    let origin = url::Url::parse(url).ok()?.origin();
    icons
        .iter()
        .find(|(key, _)| *key == origin)
        .or_else(|| icons.iter().find(|(key, _)| same_site_origin(key, &origin)))
        .map(|(_, icon)| icon.clone())
}

pub(super) fn create(window_id: i32) -> Option<BrowserView> {
    let view = browser_view_create(
        Some(&mut StripClient::new(window_id)),
        Some(&STRIP.with(|url| CefString::from(url.as_str()))),
        Some(&BrowserSettings {
            background_color: theme::palette().tab_strip,
            ..Default::default()
        }),
        None,
        None,
        Some(&mut StripView::new()),
    )?;
    view.set_prefer_accelerators(1);
    Some(view)
}

pub(super) fn refresh_tabs() {
    super::tabs_menu::refresh();
    let Some((frame, tabs)) = UI.with_borrow(|ui| {
        let ui = ui?;
        let frame = ui.tabstrip.browser()?.main_frame()?;
        let tabs = ui.tabs.iter().enumerate().filter_map(|(i, tab)| {
            let browser = tab.view.browser()?;
            let id = browser.identifier();
            let muted = browser.host().is_some_and(|h| h.is_audio_muted() != 0);
            let title = if is_home(&tab.url) {
                "Neuer Tab"
            } else {
                tab.title.strip_suffix(" — Oxyd").unwrap_or(&tab.title)
            };
            Some(json!({
                "id": id,
                "title": title.chars().take(256).collect::<String>(),
                "active": i == ui.current,
                "loading": tab.loading,
                "progress": tab.progress,
                "sleeping": tab.sleeping,
                "pinned": tab.pinned,
                "muted": muted,
                "icon": tab.favicon,
                "home": super::pages::identify(&tab.url).is_some()
            }))
        }).collect::<Vec<_>>();
        Some((frame, tabs))
    }) else {
        return;
    };
    let cool = super::PREFS.with_borrow(|p| p.cool);
    let script = format!("window.renderTabs?.({}, {cool})", json!(tabs));
    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
}

/// Live-Fortschritt eines Tabs in die Leiste schieben. Gilt fuer jeden
/// laufenden Tab, nicht nur den aktiven, und laeuft unabhaengig von
/// `refresh_tabs`, damit Fortschrittsticks kein Rebuild der Leiste ausloesen.
pub(super) fn refresh_progress(id: i32, progress: u8) {
    let Some(frame) = UI.with_borrow(|ui| {
        let ui = ui?;
        ui.tabstrip.browser()?.main_frame()
    }) else {
        return;
    };
    let script = format!("window.renderProgress?.({id}, {progress})");
    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
}

fn reordered_index(current: usize, from: usize, to: usize) -> usize {
    if current == from {
        to
    } else if from < current && current <= to {
        current - 1
    } else if to <= current && current < from {
        current + 1
    } else {
        current
    }
}

fn reorder(from: usize, to: usize) {
    if from == to {
        return;
    }
    UI.with_borrow_mut(|ui| {
        let Some(ui) = ui else { return };
        if from >= ui.tabs.len() || to >= ui.tabs.len() {
            return;
        }
        // Angepinnte und normale Tabs jeweils innerhalb ihrer Gruppe halten.
        let pinned_count = ui.tabs.iter().filter(|t| t.pinned).count();
        let target = if ui.tabs[from].pinned {
            to.min(pinned_count.saturating_sub(1))
        } else {
            to.max(pinned_count)
        };
        if from == target {
            return;
        }
        let tab = ui.tabs.remove(from);
        ui.tabs.insert(target, tab);
        ui.current = reordered_index(ui.current, from, target);
    });
    refresh_tabs();
    recovery::checkpoint();
}

pub(super) fn move_current(right: bool) {
    if let Some((index, len)) = UI.with_borrow(|ui| ui.map(|ui| (ui.current, ui.tabs.len())))
        && len > 0
    {
        let target = if right {
            (index + 1).min(len - 1)
        } else {
            index.saturating_sub(1)
        };
        reorder(index, target);
    }
}

/// Zielindex beim Wechsel um `delta` Tabs mit Umlauf – nie ausserhalb der
/// Liste, auch nicht bei leerer oder inkonsistenter Tab-Liste.
fn cycle_index(current: usize, len: usize, delta: isize) -> Option<usize> {
    if len == 0 || current >= len {
        return None;
    }
    Some(((current as isize + delta).rem_euclid(len as isize)) as usize)
}

/// Wechselt relativ zum aktiven Tab um `delta` Positionen (Mausrad ueber der
/// Tab-Leiste, Strg+Tab / Strg+Umschalt+Tab).
pub(super) fn cycle(delta: isize) {
    let target = UI.with_borrow(|ui| {
        let ui = ui?;
        cycle_index(ui.current, ui.tabs.len(), delta)
    });
    if let Some(index) = target {
        switch(index);
    }
}

fn action(raw: &str) {
    match raw {
        "new" => {
            super::command(super::NEW);
            return;
        }
        "next" => {
            cycle(1);
            return;
        }
        "prev" => {
            cycle(-1);
            return;
        }
        _ => {}
    }
    let mut parts = raw.split('/');
    let op = parts.next();
    let Some((from, _, _)) = parts
        .next()
        .and_then(|s| s.parse().ok())
        .and_then(tab_position)
    else {
        return;
    };
    match op {
        Some("switch") => switch(from),
        Some("mute") => super::toggle_mute_tab(from),
        Some("pin") => super::toggle_pin_tab(from),
        Some("context") => {
            let x = parts.next().and_then(|s| s.parse::<i32>().ok());
            show_context_menu(from, x);
        }
        Some("close") => {
            let (pinned, browser) = UI.with_borrow(|ui| {
                let Some(tab) = ui.as_ref().and_then(|u| u.tabs.get(from)) else {
                    return (false, None);
                };
                (tab.pinned, tab.view.browser())
            });
            if !pinned && let Some(browser) = browser {
                super::close_user_tab(&browser);
            }
        }
        Some("move") => {
            if let Some((to, _, _)) = parts
                .next()
                .and_then(|s| s.parse().ok())
                .and_then(tab_position)
            {
                reorder(from, to);
                if let Some(view) = active() {
                    view.request_focus();
                }
            }
        }
        _ => {}
    }
}

const TAB_MENU_DUPLICATE: i32 = 1;
const TAB_MENU_PIN: i32 = 2;
const TAB_MENU_MUTE: i32 = 3;
const TAB_MENU_RELOAD: i32 = 4;
const TAB_MENU_CLOSE_OTHERS: i32 = 5;
const TAB_MENU_CLOSE_RIGHT: i32 = 6;
const TAB_MENU_WORKSPACE: i32 = 7;
const TAB_MENU_CLOSE: i32 = 8;

wrap_menu_model_delegate! {
    struct TabMenuActions { window_id: i32, browser_id: i32, }
    impl MenuModelDelegate {
        fn execute_command(&self, _model: Option<&mut MenuModel>, command_id: i32, _flags: EventFlags) {
            in_window(self.window_id, || handle_context_command(self.window_id, self.browser_id, command_id));
        }
    }
}

fn handle_context_command(window_id: i32, browser_id: i32, cmd: i32) {
    let Some((index, _, _)) = tab_position(browser_id) else {
        return;
    };
    match cmd {
        TAB_MENU_DUPLICATE => super::duplicate_tab(index),
        TAB_MENU_PIN => super::toggle_pin_tab(index),
        TAB_MENU_MUTE => super::toggle_mute_tab(index),
        TAB_MENU_RELOAD => super::reload_tab(index),
        TAB_MENU_CLOSE_OTHERS => super::close_other_tabs(index),
        TAB_MENU_CLOSE_RIGHT => super::close_tabs_right(index),
        TAB_MENU_WORKSPACE => prompt_save_workspace(window_id),
        TAB_MENU_CLOSE => {
            if let Some(browser) = UI.with_borrow(|ui| ui?.tabs.get(index)?.view.browser()) {
                super::close_user_tab(&browser);
            }
        }
        _ => {}
    }
}

fn prompt_save_workspace(window_id: i32) {
    if !super::pages::persistent() {
        return;
    }
    super::dialogs::show_workspace_prompt("Recherche", move |result| {
        let super::dialogs::DialogResult::Submit(fields) = result else {
            return;
        };
        let name = fields.get("value").map(|v| v.trim()).unwrap_or_default();
        if name.is_empty() {
            return;
        }
        in_window(window_id, || match super::pages::save_workspace(name) {
            Ok(()) => {
                super::dialogs::show_toast(
                    "check",
                    "Arbeitsbereich gespeichert",
                    &format!("„{name}“ wurde gespeichert."),
                    None,
                    4000,
                    None,
                );
            }
            Err(e) => {
                eprintln!("Oxyd: Arbeitsbereich speichern: {e}");
                super::dialogs::show_toast(
                    "warning",
                    "Arbeitsbereich nicht gespeichert",
                    &e.to_string(),
                    None,
                    6000,
                    None,
                );
            }
        });
    });
}

fn show_context_menu(index: usize, click_x: Option<i32>) {
    let Some((window_id, browser_id, pinned, muted, has_others, has_right, tabstrip)) =
        UI.with_borrow(|ui| {
            let ui = ui?;
            let tab = ui.tabs.get(index)?;
            let browser = tab.view.browser()?;
            let browser_id = browser.identifier();
            let window_id = ui.tabstrip.window()?.id();
            let muted = browser.host().is_some_and(|h| h.is_audio_muted() != 0);
            let has_others = ui
                .tabs
                .iter()
                .enumerate()
                .any(|(i, t)| i != index && !t.pinned);
            let has_right = ui.tabs.iter().skip(index + 1).any(|t| !t.pinned);
            Some((
                window_id,
                browser_id,
                tab.pinned,
                muted,
                has_others,
                has_right,
                ui.tabstrip.clone(),
            ))
        })
    else {
        return;
    };
    let Some(mut model) = menu_model_create(Some(&mut TabMenuActions::new(window_id, browser_id)))
    else {
        return;
    };
    let item = |model: &mut MenuModel, id: i32, label: &str, enabled: bool| {
        model.add_item(id, Some(&CefString::from(label)));
        model.set_enabled(id, enabled as i32);
    };
    item(&mut model, TAB_MENU_DUPLICATE, "Tab duplizieren", true);
    item(
        &mut model,
        TAB_MENU_PIN,
        if pinned {
            "Tab loslösen"
        } else {
            "Tab anpinnen"
        },
        true,
    );
    item(
        &mut model,
        TAB_MENU_MUTE,
        if muted {
            "Ton aktivieren"
        } else {
            "Tab stummschalten"
        },
        true,
    );
    item(&mut model, TAB_MENU_RELOAD, "Tab neu laden", true);
    model.add_separator();
    item(
        &mut model,
        TAB_MENU_CLOSE_OTHERS,
        "Alle anderen Tabs schließen",
        has_others,
    );
    item(
        &mut model,
        TAB_MENU_CLOSE_RIGHT,
        "Tabs rechts schließen",
        has_right,
    );
    if super::pages::persistent() {
        model.add_separator();
        item(
            &mut model,
            TAB_MENU_WORKSPACE,
            "In Arbeitsbereich speichern…",
            true,
        );
    }
    model.add_separator();
    item(&mut model, TAB_MENU_CLOSE, "Tab schließen", true);
    for (kind, color) in super::theme::menu_colors() {
        model.set_color_at(-1, kind, color);
    }
    if let Some(window) = tabstrip.window() {
        let mut cursor = Point::default();
        let bounds = tabstrip.bounds_in_screen();
        cursor.x = bounds.x + click_x.unwrap_or(120).clamp(0, bounds.width.max(1));
        cursor.y = bounds.y + bounds.height;
        window.show_menu(
            Some(&mut model),
            Some(&cursor),
            MenuAnchorPosition::TOPLEFT,
        );
    }
}

wrap_context_menu_handler! {
    struct StripContextMenu {}
    impl ContextMenuHandler {
        fn on_before_context_menu(&self, _b: Option<&mut Browser>, _f: Option<&mut Frame>,
            _p: Option<&mut ContextMenuParams>, model: Option<&mut MenuModel>) {
            if let Some(model) = model {
                model.clear();
            }
        }
        fn run_context_menu(&self, _b: Option<&mut Browser>, _f: Option<&mut Frame>,
            _p: Option<&mut ContextMenuParams>, _m: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>) -> i32 {
            if let Some(cb) = callback {
                cb.cancel();
            }
            1
        }
    }
}

wrap_task! {
    struct StripAction { window_id: i32, action: String, }
    impl Task {
        fn execute(&self) {
            in_window(self.window_id, || action(&self.action));
        }
    }
}

wrap_request_handler! {
    struct StripRequests { window_id: i32, }
    impl RequestHandler {
        fn on_before_browse(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>,
            request: Option<&mut Request>, _gesture: i32, _redirect: i32) -> i32 {
            let Some(request) = request else { return 1 };
            let url = CefString::from(&request.url()).to_string();
            if STRIP.with(|strip| *strip == url) { return 0; }
            if let Some(op) = url.strip_prefix("oxyd-tab:")
                && frame.is_some_and(|f| f.is_main() != 0)
            {
                post_task(ThreadId::UI, Some(&mut StripAction::new(self.window_id, op.to_owned())));
            }
            1
        }
    }
}

wrap_load_handler! {
    struct StripLoad { window_id: i32, }
    impl LoadHandler {
        fn on_load_end(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _status: i32) {
            in_window(self.window_id, refresh_tabs);
        }
    }
}

wrap_client! {
    struct StripClient { window_id: i32, }
    impl Client {
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(StripRequests::new(self.window_id))
        }
        fn load_handler(&self) -> Option<LoadHandler> {
            Some(StripLoad::new(self.window_id))
        }
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(StripContextMenu::new())
        }
    }
}

wrap_browser_view_delegate! {
    struct StripView {}
    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 1, height: theme::TAB_HEIGHT + theme::SPACE_SM }
        }
        fn maximum_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: i32::MAX, height: theme::TAB_HEIGHT + theme::SPACE_SM }
        }
    }
    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle { RuntimeStyle::ALLOY }
    }
}

pub(super) fn cached_icon(url: &str) -> Option<String> {
    ICONS.with_borrow_mut(|slot| {
        let icons = ensure_icons(slot);
        find_cached_icon(icons, url)
    })
}

pub(crate) fn reset_icon(id: i32) {
    if let Some((index, current, _)) = tab_position(id) {
        let updated = UI.with_borrow_mut(|mut ui| {
            let Some(tab) = ui.as_mut().and_then(|ui| ui.tabs.get_mut(index)) else {
                return false;
            };
            tab.icon_request += 1;
            tab.favicon = None;
            tab.favicon_png = None;
            true
        });
        if !updated {
            return;
        }
        refresh_tabs();
        if index == current {
            super::sync_window_icon();
        }
    }
}

fn is_local_host(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.eq_ignore_ascii_case("localhost") || host.ends_with(".localhost") {
        return true;
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => {
                v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified()
            }
            std::net::IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || (v6.segments()[0] & 0xfe00) == 0xfc00
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        };
    }
    false
}

fn pick_favicon_url(
    urls: impl IntoIterator<Item = String>,
    page_origin: &url::Origin,
) -> Option<String> {
    let mut fallback = None;
    for raw in urls {
        if raw.len() > 65_536 {
            continue;
        }
        if raw.starts_with("data:image/") {
            return Some(raw);
        }
        let Ok(parsed) = url::Url::parse(&raw) else {
            continue;
        };
        if !matches!(parsed.scheme(), "https" | "http") {
            continue;
        }
        if same_site_origin(&parsed.origin(), page_origin) {
            return Some(raw);
        }
        // Many sites (e.g. Netflix, GitHub, X) serve favicons from a static CDN.
        // Allow cross-origin http(s) icons, but never let a public site probe
        // local/LAN addresses via <link rel="icon">.
        if fallback.is_none()
            && parsed.host_str().is_some_and(|h| !is_local_host(h))
        {
            fallback = Some(raw);
        }
    }
    fallback
}

pub(crate) fn load_icon(browser: &Browser, urls: &mut CefStringList) {
    let id = browser.identifier();
    let Some((index, _, _)) = tab_position(id) else {
        return;
    };
    let Some(frame) = browser.main_frame() else {
        return;
    };
    let Ok(page) = url::Url::parse(&CefString::from(&frame.url()).to_string()) else {
        return;
    };
    if !matches!(page.scheme(), "http" | "https") || crate::shared::session::tor() {
        return;
    }
    let origin = page.origin();
    // Cloning a borrowed CEF list drops its mutable handle, so the iterator
    // must consume the callback's original wrapper.
    let Some(icon) = pick_favicon_url(std::mem::take(urls), &origin) else {
        return;
    };
    let Some(request) = UI.with_borrow_mut(|mut ui| {
        let tab = ui.as_mut()?.tabs.get_mut(index)?;
        tab.icon_request += 1;
        Some(tab.icon_request)
    }) else {
        return;
    };
    if let Some(host) = browser.host() {
        host.download_image(
            Some(&CefString::from(icon.as_str())),
            1,
            32,
            0,
            Some(&mut Favicon::new(id, request, origin)),
        );
    }
}

wrap_download_image_callback! {
    struct Favicon { id: i32, request: u64, origin: url::Origin, }
    impl DownloadImageCallback {
        fn on_download_image_finished(&self, _url: Option<&CefString>, _status: i32, image: Option<&mut Image>) {
            let (mut width, mut height) = (0, 0);
            let Some(png) = image.and_then(|i| i.as_png(1., 1, Some(&mut width), Some(&mut height))) else { return };
            if !(1..=32768).contains(&png.size()) { return; }
            let mut bytes = vec![0; png.size()];
            if png.data(Some(&mut bytes), 0) != bytes.len() { return; }
            let data = format!("data:image/png;base64,{}", CefString::from(&base64_encode(Some(&bytes))));
            for_browser(self.id, || {
                let Some((index, current, _)) = tab_position(self.id) else { return };
                let updated = UI.with_borrow_mut(|mut ui| {
                    let Some(tab) = ui.as_mut().and_then(|ui| ui.tabs.get_mut(index)) else {
                        return false;
                    };
                    if tab.icon_request != self.request { return false; }
                    tab.favicon = Some(data.clone());
                    tab.favicon_png = Some(bytes.clone());
                    true
                });
                if !updated { return; }
                ICONS.with_borrow_mut(|slot| {
                    let icons = ensure_icons(slot);
                    icons.retain(|(key, _)| *key != self.origin);
                    icons.push_front((self.origin.clone(), data.clone()));
                    icons.truncate(MAX_CACHED_ICONS);
                    if let Some(path) = icons_path() {
                        save_icons_to(&path, icons);
                    }
                });
                refresh_tabs();
                if index == current {
                    super::sync_window_icon();
                }
                super::bookmarks::update_icon(&self.origin, &data);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favicon_picker_allows_public_cdn_and_prefers_same_origin() {
        let netflix = url::Url::parse("https://www.netflix.com/browse/genre/83")
            .unwrap()
            .origin();
        assert_eq!(
            pick_favicon_url(
                vec!["https://assets.nflxext.com/us/ffe/siteui/common/icons/nficon2023.ico".into()],
                &netflix
            )
            .as_deref(),
            Some("https://assets.nflxext.com/us/ffe/siteui/common/icons/nficon2023.ico")
        );
        assert_eq!(
            pick_favicon_url(
                vec![
                    "https://cdn.example/icon.png".into(),
                    "https://www.netflix.com/favicon.ico".into(),
                ],
                &netflix
            )
            .as_deref(),
            Some("https://www.netflix.com/favicon.ico")
        );
        assert!(
            pick_favicon_url(
                vec![
                    "file:///etc/passwd".into(),
                    "javascript:alert(1)".into(),
                    "http://127.0.0.1:8080/favicon.ico".into(),
                    "http://localhost/favicon.ico".into(),
                    "http://192.168.1.1/favicon.ico".into(),
                ],
                &netflix
            )
            .is_none()
        );
    }

    #[test]
    fn icons_round_trip_and_reject_invalid_entries() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("oxyd-favicons-{}-{unique}", std::process::id()));
        let path = dir.join("default.favicons.json");
        let origin = url::Url::parse("https://www.youtube.com/watch?v=1")
            .unwrap()
            .origin();
        let icon = "data:image/png;base64,iVBORw0KGgo=".to_owned();
        let mut icons = VecDeque::new();
        icons.push_front((origin.clone(), icon.clone()));
        icons.push_back((
            url::Url::parse("https://evil.example/").unwrap().origin(),
            "javascript:alert(1)".to_owned(),
        ));
        save_icons_to(&path, &icons);
        let loaded = load_icons_from(&path);
        std::fs::remove_dir_all(dir).unwrap();

        assert_eq!(loaded.len(), 1);
        assert_eq!(find_cached_icon(&loaded, "https://www.youtube.com/").as_deref(), Some(icon.as_str()));
        assert_eq!(find_cached_icon(&loaded, "https://youtube.com/").as_deref(), Some(icon.as_str()));
        assert!(find_cached_icon(&loaded, "https://music.youtube.com/").is_none());
        assert!(find_cached_icon(&loaded, "https://evil.example/").is_none());
    }

    #[test]
    fn cycling_tabs_wraps_around_both_directions() {
        assert_eq!(cycle_index(2, 3, 1), Some(0));
        assert_eq!(cycle_index(0, 3, -1), Some(2));
        assert_eq!(cycle_index(1, 3, 1), Some(2));
        assert_eq!(cycle_index(1, 3, -1), Some(0));
        assert_eq!(cycle_index(0, 1, 1), Some(0));
        assert_eq!(cycle_index(0, 3, 3), Some(0));
        assert_eq!(cycle_index(0, 3, -4), Some(2));
        assert_eq!(cycle_index(0, 0, 1), None);
        assert_eq!(cycle_index(5, 3, 1), None);
    }

    #[test]
    fn moving_tabs_keeps_the_same_browser_selected() {
        for current in 0..5 {
            for from in 0..5 {
                for to in 0..5 {
                    let mut tabs = vec![0, 1, 2, 3, 4];
                    let moved = tabs.remove(from);
                    tabs.insert(to, moved);
                    assert_eq!(tabs[reordered_index(current, from, to)], current);
                }
            }
        }
    }
}
