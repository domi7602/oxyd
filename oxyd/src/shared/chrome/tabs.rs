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
    // bookmark just because the user opened a window.
    static ICONS: RefCell<VecDeque<(url::Origin, String)>> = const { RefCell::new(VecDeque::new()) };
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
    let Some((frame, tabs)) = UI.with_borrow(|ui| {
        let ui = ui?;
        let frame = ui.tabstrip.browser()?.main_frame()?;
        let tabs = ui.tabs.iter().enumerate().filter_map(|(i, tab)| {
            let id = tab.view.browser()?.identifier();
            let title = if is_home(&tab.url) {
                "Neuer Tab"
            } else {
                tab.title.strip_suffix(" — Oxyd").unwrap_or(&tab.title)
            };
            Some(json!({
                "id": id, "title": title.chars().take(256).collect::<String>(),
                "active": i == ui.current, "loading": tab.loading,
                "sleeping": tab.sleeping, "icon": tab.favicon, "home": super::pages::identify(&tab.url).is_some()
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
        let tab = ui.tabs.remove(from);
        ui.tabs.insert(to, tab);
        ui.current = reordered_index(ui.current, from, to);
    });
    refresh_tabs();
    recovery::checkpoint();
}

pub(super) fn move_current(right: bool) {
    if let Some((index, len)) = UI.with_borrow(|ui| ui.map(|ui| (ui.current, ui.tabs.len()))) {
        let target = if right {
            (index + 1).min(len - 1)
        } else {
            index.saturating_sub(1)
        };
        reorder(index, target);
    }
}

fn action(raw: &str) {
    if raw == "new" {
        super::command(super::NEW);
        return;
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
        Some("close") => {
            let browser = UI.with_borrow(|ui| ui?.tabs.get(from)?.view.browser());
            if let Some(host) = browser.and_then(|b| b.host()) {
                host.close_browser(0);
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
    let origin = url::Url::parse(url).ok()?.origin();
    ICONS.with_borrow(|icons| {
        icons
            .iter()
            .find(|(key, _)| *key == origin)
            .map(|(_, icon)| icon.clone())
    })
}

pub(crate) fn reset_icon(id: i32) {
    if let Some((index, _, _)) = tab_position(id) {
        UI.with_borrow_mut(|ui| {
            let tab = &mut ui.unwrap().tabs[index];
            tab.icon_request += 1;
            tab.favicon = None;
        });
        refresh_tabs();
    }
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
    let Some(icon) = std::mem::take(urls).into_iter().find(|raw| {
        raw.len() <= 65536
            && (raw.starts_with("data:image/")
                || url::Url::parse(raw)
                    .is_ok_and(|u| matches!(u.scheme(), "https" | "http") && u.origin() == origin))
    }) else {
        return;
    };
    let request = UI.with_borrow_mut(|ui| {
        let tab = &mut ui.unwrap().tabs[index];
        tab.icon_request += 1;
        tab.icon_request
    });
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
                let Some((index, _, _)) = tab_position(self.id) else { return };
                let updated = UI.with_borrow_mut(|ui| {
                    let tab = &mut ui.unwrap().tabs[index];
                    if tab.icon_request != self.request { return false; }
                    tab.favicon = Some(data.clone());
                    true
                });
                if !updated { return; }
                ICONS.with_borrow_mut(|icons| {
                    icons.retain(|(key, _)| *key != self.origin);
                    icons.push_front((self.origin.clone(), data.clone()));
                    icons.truncate(128);
                });
                refresh_tabs();
                super::bookmarks::update_icon(&self.origin, &data);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
