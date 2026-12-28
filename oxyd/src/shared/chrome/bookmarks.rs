//! Per-profile bookmarks for the desktop toolbar.
//!
//! Die Lesezeichenleiste ist eine kleine interne CEF-BrowserView. Damit
//! unterstuetzt sie natives Drag-and-drop; das Rechtsklick-Menü wird ueber eine
//! interne Aktion an Rust gemeldet und native gezeichnet.
use super::dialogs::{self, Anchor, DialogResult};
use super::theme;
use super::{PREFS, Preferences, UI, active, current_url, navigate};
use cef::*;
use std::collections::HashMap;
use std::io;

type Entries = Vec<(String, String)>; // (title, URL)

thread_local! {
    // Keep profile data and the (possibly large) set of icons out of data: URLs.
    static BAR: String = super::super::html_data_url(
        &theme::chrome_html(include_str!("../../../resources/bookmarks.html"))
    );
    static STAR: String = star_html_url();
}

#[derive(Clone)]
pub(super) struct Bar {
    pub panel: Panel,
    pub star: LabelButton,
    view: BrowserView,
    overlay: OverlayController,
    star_view: BrowserView,
    star_overlay: Option<OverlayController>,
    entries: Entries,
    dirty: bool,
}

fn path() -> io::Result<std::path::PathBuf> {
    Preferences::path()
        .map(|p| p.with_extension("bookmarks.json"))
        .ok_or_else(|| io::Error::other("Konfigurationsverzeichnis fehlt"))
}

fn load() -> io::Result<Entries> {
    let path = path()?;
    match crate::shared::read_bounded(&path, 16 * 1024 * 1024) {
        Some(bytes) => Ok(serde_json::from_slice(&bytes)?),
        None if !path.exists() => Ok(Vec::new()),
        None => Err(io::Error::other(
            "Lesezeichen-Datei ist zu gross oder nicht lesbar",
        )),
    }
}

fn folders_path() -> io::Result<std::path::PathBuf> {
    Preferences::path()
        .map(|p| p.with_extension("bookmark-folders.json"))
        .ok_or_else(|| io::Error::other("Konfigurationsverzeichnis fehlt"))
}

pub(super) fn load_folders() -> HashMap<String, String> {
    let Ok(path) = folders_path() else {
        return HashMap::new();
    };
    let Some(bytes) = crate::shared::read_bounded(&path, 1024 * 1024) else {
        return HashMap::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn folders_lock_path() -> io::Result<std::path::PathBuf> {
    Preferences::path()
        .map(|p| p.with_extension("bookmark-folders.lock"))
        .ok_or_else(|| io::Error::other("Konfigurationsverzeichnis fehlt"))
}

fn mutate_folders(edit: impl FnOnce(&mut HashMap<String, String>) -> bool) -> io::Result<bool> {
    let path = folders_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(folders_lock_path()?)?;
    lock.lock()?;
    let mut map = load_folders();
    if !edit(&mut map) {
        return Ok(false);
    }
    let data = serde_json::to_vec(&map)?;
    crate::shared::atomic_write(&path, &data)?;
    drop(lock);
    Ok(true)
}

fn is_reserved_folder_name(name: &str) -> bool {
    name == "__new__"
}

pub(super) fn set_folder(url: &str, folder: &str) {
    if !super::pages::persistent() {
        return;
    }
    let trimmed = folder.trim();
    if is_reserved_folder_name(trimmed) {
        return;
    }
    if let Err(e) = mutate_folders(|map| {
        if trimmed.is_empty() {
            map.remove(url).is_some()
        } else {
            let value: String = trimmed.chars().take(64).collect();
            map.insert(url.to_owned(), value.clone()).as_deref() != Some(value.as_str())
        }
    }) {
        eprintln!("Oxyd: Lesezeichen-Ordner: {e}");
    }
}

fn cleanup_folder_key(map: &mut HashMap<String, String>, old_url: &str, new_url: Option<&str>) -> bool {
    let Some(folder) = map.remove(old_url) else {
        return false;
    };
    if let Some(new_url) = new_url
        && !new_url.is_empty()
    {
        map.insert(new_url.to_owned(), folder);
    }
    true
}

fn existing_folders_for(
    entries: &[(String, String)],
    folders: &HashMap<String, String>,
) -> Vec<String> {
    let mut names: Vec<String> = entries
        .iter()
        .filter_map(|(_, url)| folders.get(url))
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty() && !is_reserved_folder_name(name))
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

fn resolve_submitted_folder(fields: &HashMap<String, String>) -> String {
    let raw_folder = fields.get("folder").map(String::as_str).unwrap_or("");
    let raw_new = fields
        .get("new_folder")
        .map(String::as_str)
        .unwrap_or("")
        .trim();
    let chosen = if raw_folder == "__new__" || !raw_new.is_empty() {
        raw_new
    } else {
        raw_folder.trim()
    };
    if chosen == "__new__" {
        String::new()
    } else {
        chosen.chars().take(64).collect()
    }
}

fn rename_folder_entries(
    map: &mut HashMap<String, String>,
    old_name: &str,
    new_name: &str,
) -> bool {
    let trimmed: String = new_name.trim().chars().take(64).collect();
    if trimmed.is_empty() || trimmed == "__new__" || trimmed == old_name {
        return false;
    }
    let mut changed = false;
    for value in map.values_mut() {
        if value == old_name {
            value.clone_from(&trimmed);
            changed = true;
        }
    }
    changed
}

fn apply_bookmark_edit(
    entries: &mut Entries,
    original_url: &str,
    new_title: Option<&str>,
    new_url: Option<&str>,
) -> Option<String> {
    let pos = entries.iter().position(|(_, link)| link == original_url)?;
    let final_url = match new_url.map(str::trim) {
        Some(candidate)
            if !candidate.is_empty()
                && allowed(candidate)
                && !candidate.chars().any(char::is_control) =>
        {
            match url::Url::parse(candidate) {
                Ok(parsed) => {
                    let normalized = parsed.to_string();
                    let duplicate = normalized != original_url
                        && entries
                            .iter()
                            .enumerate()
                            .any(|(i, (_, link))| i != pos && link == &normalized);
                    if duplicate {
                        original_url.to_owned()
                    } else {
                        normalized
                    }
                }
                Err(_) => original_url.to_owned(),
            }
        }
        _ => original_url.to_owned(),
    };
    if let Some(title) = new_title.map(str::trim)
        && !title.is_empty()
    {
        entries[pos].0 = title.to_owned();
    } else if entries[pos].0.trim().is_empty() {
        entries[pos].0 = final_url.clone();
    }
    if final_url != original_url {
        entries[pos].1 = final_url.clone();
    }
    Some(final_url)
}

fn update_folder_key(old_url: &str, new_url: Option<&str>) {
    if !super::pages::persistent() {
        return;
    }
    if let Err(e) = mutate_folders(|map| cleanup_folder_key(map, old_url, new_url)) {
        eprintln!("Oxyd: Lesezeichen-Ordner: {e}");
    }
}

fn refresh_all_bars() {
    let current = super::CURRENT.get();
    let bars = super::WINDOWS.with_borrow_mut(|windows| {
        windows
            .iter_mut()
            .filter_map(|(&id, ui)| {
                if id == current {
                    Some((id, ui.bookmarks.clone()))
                } else {
                    ui.bookmarks.dirty = true;
                    None
                }
            })
            .collect::<Vec<_>>()
    });
    for (id, bar) in bars {
        super::in_window(id, || {
            bar.rebuild();
        });
    }
    super::pages::refresh_all();
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn unescape_html(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

pub(super) fn export_netscape_html(
    items: &[(String, String)],
    folders: &HashMap<String, String>,
) -> String {
    let mut out = String::from(
        "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n\
         <!-- Oxyd Lesezeichen-Export -->\n\
         <META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n\
         <TITLE>Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n<DL><p>\n",
    );
    let mut grouped: std::collections::BTreeMap<String, Vec<&(String, String)>> =
        std::collections::BTreeMap::new();
    let mut root = Vec::new();
    for item in items {
        if let Some(folder) = folders.get(&item.1)
            && !folder.is_empty()
        {
            grouped.entry(folder.clone()).or_default().push(item);
        } else {
            root.push(item);
        }
    }
    for (title, url) in root {
        out.push_str(&format!(
            "    <DT><A HREF=\"{}\">{}</A>\n",
            escape_html(url),
            escape_html(title)
        ));
    }
    for (folder, members) in grouped {
        out.push_str(&format!(
            "    <DT><H3>{}</H3>\n    <DL><p>\n",
            escape_html(&folder)
        ));
        for (title, url) in members {
            out.push_str(&format!(
                "        <DT><A HREF=\"{}\">{}</A>\n",
                escape_html(url),
                escape_html(title)
            ));
        }
        out.push_str("    </DL><p>\n");
    }
    out.push_str("</DL><p>\n");
    out
}

fn find_ascii_ci(haystack: &str, needle: &str, from: usize) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || from + n.len() > h.len() {
        return None;
    }
    (from..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

fn starts_with_ascii_ci(s: &str, prefix: &str) -> bool {
    let sb = s.as_bytes();
    let pb = prefix.as_bytes();
    sb.len() >= pb.len() && sb[..pb.len()].eq_ignore_ascii_case(pb)
}

fn extract_href(tag: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let mut i = 0;
    while i + 5 <= bytes.len() {
        let at_boundary = i == 0 || bytes[i - 1].is_ascii_whitespace();
        if at_boundary && bytes[i..i + 4].eq_ignore_ascii_case(b"href") {
            let mut j = i + 4;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let quote = bytes[j];
                    let start = j + 1;
                    if let Some(rel_end) = bytes[start..].iter().position(|&b| b == quote) {
                        return Some(unescape_html(&tag[start..start + rel_end]));
                    }
                }
            }
        }
        i += 1;
    }
    None
}

pub(super) fn parse_netscape_html(html: &str) -> Vec<(String, String, Option<String>)> {
    let mut out = Vec::new();
    let mut folder_stack: Vec<String> = Vec::new();
    let mut pos = 0;
    while let Some(rel_lt) = html[pos..].find('<') {
        let start = pos + rel_lt;
        let Some(rel_gt) = html[start..].find('>') else {
            break;
        };
        let end = start + rel_gt;
        let raw_tag = &html[start + 1..end];
        if starts_with_ascii_ci(raw_tag, "h3")
            && raw_tag
                .as_bytes()
                .get(2)
                .is_none_or(|b| b.is_ascii_whitespace())
        {
            let content_start = end + 1;
            if let Some(close) = find_ascii_ci(html, "</h3>", content_start) {
                let name = unescape_html(html[content_start..close].trim());
                if !name.is_empty() {
                    folder_stack.push(name);
                }
                pos = close + 5;
                continue;
            }
        } else if starts_with_ascii_ci(raw_tag, "/dl") {
            folder_stack.pop();
        } else if starts_with_ascii_ci(raw_tag, "a")
            && raw_tag
                .as_bytes()
                .get(1)
                .is_some_and(|b| b.is_ascii_whitespace())
            && let Some(url) = extract_href(raw_tag)
        {
            let content_start = end + 1;
            let title = find_ascii_ci(html, "</a>", content_start)
                .map(|close| unescape_html(html[content_start..close].trim()))
                .unwrap_or_default();
            if allowed(&url) {
                let title = if title.is_empty() { url.clone() } else { title };
                let folder = folder_stack.last().cloned();
                out.push((title, url, folder));
            }
        }
        pos = end + 1;
    }
    out
}

pub(super) fn prompt_import_html(window_id: i32) {
    if !super::pages::persistent() {
        return;
    }
    dialogs::open_file(
        "Lesezeichen importieren (HTML)",
        "",
        &[".html", ".htm"],
        move |picked| {
            let Some(file) = picked else {
                return;
            };
            std::thread::spawn(move || {
                let Some(bytes) = crate::shared::read_bounded(&file, 32 * 1024 * 1024) else {
                    eprintln!(
                        "Oxyd: Konnte Lesezeichen-Datei nicht lesen: {}",
                        file.display()
                    );
                    return;
                };
                let Ok(content) = String::from_utf8(bytes) else {
                    eprintln!("Oxyd: Lesezeichen-Datei ist kein UTF-8: {}", file.display());
                    return;
                };
                let parsed = parse_netscape_html(&content);
                if parsed.is_empty() {
                    return;
                }
                post_task(
                    ThreadId::UI,
                    Some(&mut ImportBookmarksTask::new(window_id, parsed)),
                );
            });
        },
    );
}

wrap_task! {
    struct ImportBookmarksTask {
        window_id: i32,
        items: Vec<(String, String, Option<String>)>,
    }
    impl Task {
        fn execute(&self) {
            let items = self.items.clone();
            let mut folders_to_set = Vec::new();
            let _ = change(|entries| {
                for (title, url, folder) in items {
                    if !entries.iter().any(|(_, existing)| existing == &url) {
                        entries.push((title, url.clone()));
                    }
                    if let Some(name) = folder {
                        folders_to_set.push((url, name));
                    }
                }
            });
            if !folders_to_set.is_empty() {
                let _ = mutate_folders(|folders| {
                    for (url, name) in folders_to_set {
                        folders.insert(url, name);
                    }
                    true
                });
            }
            super::in_window(self.window_id, || {
                refresh_all_bars();
            });
        }
    }
}

pub(super) fn prompt_export_html() {
    if !super::pages::persistent() {
        return;
    }
    dialogs::save_file(
        "Lesezeichen exportieren (HTML)",
        "oxyd-lesezeichen.html",
        &[".html", ".htm"],
        |picked| {
            let Some(file) = picked else {
                return;
            };
            let items = entries();
            let folders = load_folders();
            std::thread::spawn(move || {
                let html = export_netscape_html(&items, &folders);
                if let Err(e) = std::fs::write(&file, html) {
                    eprintln!("Oxyd: Lesezeichen-Export fehlgeschlagen: {e}");
                }
            });
        },
    );
}

pub(super) fn entries() -> Vec<(String, String)> {
    load().unwrap_or_default()
}

fn allowed(url: &str) -> bool {
    ["https://", "http://", "file://"]
        .iter()
        .any(|prefix| url.starts_with(prefix))
}

pub(super) fn update_icon(origin: &url::Origin, icon: &str) {
    let views = super::WINDOWS.with_borrow(|windows| {
        windows
            .values()
            .filter(|ui| {
                ui.bookmarks
                    .entries
                    .iter()
                    .any(|(_, link)| {
                        url::Url::parse(link)
                            .is_ok_and(|url| super::tabs::same_site_origin(&url.origin(), origin))
                    })
            })
            .map(|ui| ui.bookmarks.view.clone())
            .collect::<Vec<_>>()
    });
    let script = format!(
        "window.setIcon?.({}, {})",
        serde_json::json!(origin.ascii_serialization()),
        serde_json::json!(icon)
    );
    for view in views {
        if let Some(frame) = view.browser().and_then(|b| b.main_frame()) {
            frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
        }
    }
}

fn star_state(url: &str, saved: bool, allowed: bool, cool: bool) -> String {
    serde_json::json!({
        "url": url,
        "saved": saved,
        "allowed": allowed,
        "cool": cool,
    })
    .to_string()
}

fn star_html_url() -> String {
    let state = star_state("", false, false, false);
    let html = theme::chrome_html(include_str!("../../../resources/star.html"))
        .replace("__STAR_STATE__", &state);
    super::super::html_data_url(&html)
}

impl Bar {
    pub fn new(star: LabelButton, window: &Window) -> Option<Self> {
        let entries = load().unwrap_or_else(|e| {
            eprintln!("Lesezeichen: {e}");
            Vec::new()
        });
        let mut client = BookmarkClient::new(window.id());
        let mut delegate = BookmarkBrowserViewDelegate::new();
        let settings = BrowserSettings {
            background_color: theme::palette().toolbar,
            ..Default::default()
        };
        let view = browser_view_create(
            Some(&mut client),
            Some(&BAR.with(|url| CefString::from(url.as_str()))),
            Some(&settings),
            None,
            None,
            Some(&mut delegate),
        )?;
        view.set_prefer_accelerators(1);
        view.set_visible(1);

        let mut overlay_view = View::from(&view);
        let overlay = window.add_overlay_view(Some(&mut overlay_view), DockingMode::CUSTOM, 0)?;
        overlay.set_visible(0);

        let mut star_client = BookmarkClient::new(window.id());
        let mut star_delegate = BookmarkBrowserViewDelegate::new();
        let star_view = browser_view_create(
            Some(&mut star_client),
            Some(&STAR.with(|url| CefString::from(url.as_str()))),
            Some(&settings),
            None,
            None,
            Some(&mut star_delegate),
        )?;
        star_view.set_prefer_accelerators(0);
        star_view.set_visible(1);

        let panel = panel_create(Some(&mut BookmarkPanelDelegate::new(overlay.clone())))?;
        panel.set_background_color(theme::palette().toolbar);
        panel.set_visible(1);
        let layout = panel.set_to_box_layout(Some(&BoxLayoutSettings {
            horizontal: 1,
            between_child_spacing: 0,
            inside_border_insets: Insets::default(),
            cross_axis_alignment: AxisAlignment::CENTER,
            ..Default::default()
        }))?;
        let mut spacer_delegate = BookmarkSpacerDelegate::new();
        let spacer = label_button_create(Some(&mut spacer_delegate), Some(&CefString::from("")))?;
        spacer.set_focusable(0);
        spacer.set_minimum_size(Some(&Size {
            width: 0,
            height: theme::BOOKMARK_BAR_HEIGHT,
        }));
        spacer.set_maximum_size(Some(&Size {
            width: i32::MAX,
            height: theme::BOOKMARK_BAR_HEIGHT,
        }));
        View::from(&spacer).set_background_color(theme::palette().toolbar);
        let mut spacer_view = View::from(&spacer);
        panel.add_child_view(Some(&mut spacer_view));
        layout.set_flex_for_view(Some(&mut spacer_view), 1);

        Some(Self {
            panel,
            star,
            view,
            overlay,
            star_view,
            star_overlay: None,
            entries,
            dirty: false,
        })
    }

    pub(super) fn attach_star_overlay(&mut self, window: &Window) {
        if self.star_overlay.is_some() {
            return;
        }
        let mut overlay_view = View::from(&self.star_view);
        if let Some(overlay) =
            window.add_overlay_view(Some(&mut overlay_view), DockingMode::CUSTOM, 0)
        {
            overlay.set_visible(0);
            self.star_overlay = Some(overlay);
        }
    }

    pub(super) fn sync_overlay(&self) {
        self.overlay.set_bounds(Some(&self.panel.bounds()));
        self.overlay.set_visible(1);
        let Some(star_overlay) = &self.star_overlay else {
            return;
        };
        if let Some(window) = self.star.window() {
            let screen = self.star.bounds_in_screen();
            let client = window.client_area_bounds_in_screen();
            if screen.width > 0 && screen.height > 0 {
                star_overlay.set_bounds(Some(&Rect {
                    x: screen.x - client.x,
                    y: screen.y - client.y,
                    width: screen.width,
                    height: screen.height,
                }));
                star_overlay.set_visible(1);
            }
        }
    }

    pub(super) fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    pub(super) fn rebuild(&self) {
        let Some(frame) = self.view.browser().and_then(|b| b.main_frame()) else {
            return;
        };
        let folders = if super::pages::persistent() {
            load_folders()
        } else {
            HashMap::new()
        };
        let entries = self
            .entries
            .iter()
            .map(|(title, url)| {
                let folder = folders
                    .get(url)
                    .map(String::as_str)
                    .unwrap_or("")
                    .to_owned();
                (title, url, super::tabs::cached_icon(url), folder)
            })
            .collect::<Vec<_>>();
        let cool = PREFS.with_borrow(|p| p.cool);
        let script = format!(
            "window.renderBookmarks?.({}, {cool})",
            serde_json::json!(entries)
        );
        frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
    }
}

/// The bottom edge of the bookmark overlay is the divider above the page.
pub(super) fn refresh_progress() {
    let Some((frame, progress)) = UI.with_borrow(|ui| {
        let ui = ui?;
        let tab = ui.tabs.get(ui.current)?;
        let frame = ui.bookmarks.view.browser()?.main_frame()?;
        Some((frame, if tab.loading { tab.progress } else { 0 }))
    }) else {
        return;
    };
    let script = format!("window.setProgress?.({progress})");
    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
}

pub(super) fn refresh(url: &str) {
    let update = UI.with_borrow(|state| {
        let ui = state?;
        let bar = &ui.bookmarks;
        let saved = bar.entries.iter().any(|(_, link)| link == url);
        let cool = PREFS.with_borrow(|p| p.cool);
        let icon = if !saved {
            crate::shared::icons::bookmark_outline()
        } else {
            crate::shared::icons::bookmark_saved(cool)
        };
        if let Some(mut image) = image_create() {
            image.add_png(2.0, Some(icon));
            bar.star.set_image(ButtonState::NORMAL, Some(&mut image));
        }
        bar.star.set_enabled(allowed(url) as i32);
        let label = CefString::from(if saved {
            "Lesezeichen entfernen (Strg+D)"
        } else {
            "Lesezeichen hinzufügen (Strg+D)"
        });
        bar.star.set_tooltip_text(Some(&label));
        bar.star.set_accessible_name(Some(&label));
        let state = star_state(url, saved, allowed(url), cool);
        let script = format!(
            "window.__oxydStar={state};window.applyStar&&window.applyStar(window.__oxydStar);"
        );
        Some((bar.star_view.clone(), script))
    });
    if let Some((view, script)) = update
        && let Some(frame) = view.browser().and_then(|b| b.main_frame())
    {
        frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
    }
}

pub(super) fn sync_preferences() {
    let Some(view) = active() else { return };
    let bar = UI.with_borrow(|state| {
        let ui = state?;
        ui.bookmarks.panel.set_visible(1);
        Some(ui.bookmarks.clone())
    });
    if let Some(window) = view.window() {
        window.layout();
    }
    if let Some(bar) = bar {
        bar.sync_overlay();
    }
    refresh(&current_url(&view));
}

fn change(edit: impl FnOnce(&mut Entries)) -> io::Result<()> {
    let path = path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Lock a stable inode: the JSON file itself is replaced on each edit.
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    let mut entries = load()?;
    edit(&mut entries);
    let data = serde_json::to_vec_pretty(&entries)?;
    crate::shared::atomic_write(&path, &data)?;
    drop(lock);
    // CEF layout callbacks can re-enter the window registry. Only the active
    // window reloads its overlay now; background windows catch up on focus.
    let current = super::CURRENT.get();
    let bars = super::WINDOWS.with_borrow_mut(|windows| {
        windows
            .iter_mut()
            .filter_map(|(&id, ui)| {
                ui.bookmarks.entries.clone_from(&entries);
                if id == current {
                    Some((id, ui.bookmarks.clone()))
                } else {
                    ui.bookmarks.dirty = true;
                    None
                }
            })
            .collect::<Vec<_>>()
    });
    for (id, bar) in bars {
        super::in_window(id, || {
            bar.rebuild();
            sync_preferences();
        });
    }
    super::pages::refresh_all();
    Ok(())
}

pub(super) fn toggle() {
    let Some(view) = active() else { return };
    let url = current_url(&view);
    if !allowed(&url) {
        return;
    }
    // Apply the intent shown by the star, even if another writer edited the file.
    let saved = UI.with_borrow(|ui| {
        ui.is_some_and(|ui| ui.bookmarks.entries.iter().any(|(_, link)| link == &url))
    });
    save(url, current_title(), saved);
}

fn current_title() -> String {
    UI.with_borrow(|state| {
        let ui = state?;
        let title = &ui.tabs[ui.current].title;
        Some(title.strip_suffix(" — Oxyd").unwrap_or(title).to_owned())
    })
    .unwrap_or_default()
}

fn save(url: String, title: String, remove: bool) {
    let removed_url = remove.then(|| url.clone());
    if let Err(e) = change(|entries| {
        if remove {
            entries.retain(|(_, link)| link != &url);
        } else if !entries.iter().any(|(_, link)| link == &url) {
            let title = if title.trim().is_empty() || title == "Oxyd" {
                url.clone()
            } else {
                title
            };
            entries.push((title, url));
        }
    }) {
        eprintln!("Lesezeichen: {e}");
    } else if let Some(old) = removed_url {
        update_folder_key(&old, None);
    }
}

fn open(url: &str) {
    if let Some(view) = active()
        && allowed(url)
    {
        navigate(&view, url);
        view.request_focus();
    }
}

fn complete_dropped_url(dropped: &str, current: &str) -> String {
    if !dropped.is_empty() && current.len() > dropped.len() && current.starts_with(dropped) {
        current.to_owned()
    } else {
        dropped.to_owned()
    }
}

#[derive(Clone, Debug)]
enum BookmarkAction {
    Open(usize),
    New(usize),
    Context { index: usize, x: i32, y: i32 },
    Folder { name: String, x: i32, y: i32 },
    Rename { index: usize, title: String },
    Edit { index: usize, url: String },
    Delete(usize),
    Add { url: String, title: String },
    Toggle,
}

fn parse_action(raw: &str) -> Option<BookmarkAction> {
    let rest = raw.strip_prefix("oxyd-bookmark:")?;
    let (name, query) = rest.split_once('?').unwrap_or((rest, ""));
    let params: HashMap<String, String> = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    let index = || params.get("index").and_then(|value| value.parse().ok());
    match name {
        "open" => Some(BookmarkAction::Open(index()?)),
        "new" => Some(BookmarkAction::New(index()?)),
        "context" => Some(BookmarkAction::Context {
            index: index()?,
            x: params.get("x")?.parse().ok()?,
            y: params.get("y")?.parse().ok()?,
        }),
        "folder" => Some(BookmarkAction::Folder {
            name: params.get("name")?.clone(),
            x: params.get("x")?.parse().ok()?,
            y: params.get("y")?.parse().ok()?,
        }),
        "rename" => Some(BookmarkAction::Rename {
            index: index()?,
            title: params.get("title")?.clone(),
        }),
        "edit" => Some(BookmarkAction::Edit {
            index: index()?,
            url: params.get("url")?.clone(),
        }),
        "delete" => Some(BookmarkAction::Delete(index()?)),
        "add" => Some(BookmarkAction::Add {
            url: params.get("url")?.clone(),
            title: params.get("title").cloned().unwrap_or_default(),
        }),
        "toggle" => Some(BookmarkAction::Toggle),
        _ => None,
    }
}

fn entry(index: usize) -> Option<(String, String)> {
    UI.with_borrow(|ui| ui?.bookmarks.entries.get(index).cloned())
}

fn handle_action(window_id: i32, action: &BookmarkAction) {
    match action {
        BookmarkAction::Open(index) => {
            if let Some((_, url)) = entry(*index) {
                open(&url);
            }
        }
        BookmarkAction::New(index) => {
            if let Some((_, url)) = entry(*index) {
                super::new_tab(&url);
            }
        }
        BookmarkAction::Context { index, x, y } => {
            show_context_menu(window_id, *index, *x, *y);
        }
        BookmarkAction::Folder { name, x, y } => {
            show_folder_menu(window_id, name, *x, *y);
        }
        BookmarkAction::Rename { index, title } => {
            let title = title.trim().to_string();
            if title.is_empty() {
                return;
            }
            if let Err(e) = change(|items| {
                if let Some(item) = items.get_mut(*index) {
                    item.0 = title.clone();
                }
            }) {
                eprintln!("Lesezeichen: {e}");
            }
        }
        BookmarkAction::Edit { index, url } => {
            if !allowed(url) || url.chars().any(char::is_control) {
                return;
            }
            let Ok(parsed) = url::Url::parse(url) else {
                return;
            };
            let url = parsed.to_string();
            let mut old_url = None;
            if let Err(e) = change(|items| {
                if let Some(item) = items.get_mut(*index) {
                    if item.1 != url {
                        old_url = Some(item.1.clone());
                    }
                    item.1 = url.clone();
                }
            }) {
                eprintln!("Lesezeichen: {e}");
            } else if let Some(old) = old_url {
                update_folder_key(&old, Some(&url));
                refresh_all_bars();
            }
        }
        BookmarkAction::Delete(index) => {
            let mut removed_url = None;
            if let Err(e) = change(|items| {
                if *index < items.len() {
                    removed_url = Some(items.remove(*index).1);
                }
            }) {
                eprintln!("Lesezeichen: {e}");
            } else if let Some(old) = removed_url {
                update_folder_key(&old, None);
            }
        }
        BookmarkAction::Add { url, title } => {
            let current = active().map(|view| current_url(&view)).unwrap_or_default();
            let url = complete_dropped_url(url, &current);
            if !allowed(&url) || url.chars().any(char::is_control) {
                return;
            }
            let Ok(parsed) = url::Url::parse(&url) else {
                return;
            };
            let title = if title.trim().is_empty() {
                current_title()
            } else {
                title.clone()
            };
            save(parsed.to_string(), title, false);
        }
        BookmarkAction::Toggle => on_star_click(window_id),
    }
}

fn on_star_click(window_id: i32) {
    let Some(view) = active() else { return };
    let url = current_url(&view);
    if !allowed(&url) {
        return;
    }
    let already_saved = bookmark_index(&url).is_some();
    let header = if already_saved {
        "Lesezeichen bearbeiten"
    } else {
        save(url.clone(), current_title(), false);
        "Lesezeichen hinzugefügt"
    };
    open_bookmark_editor(window_id, &url, Anchor::Bookmark, header);
}

fn open_bookmark_editor(window_id: i32, original_url: &str, anchor: Anchor, header: &str) {
    let current_state = UI.with_borrow(|ui| {
        let ui = ui.as_ref()?;
        let (title, url) = ui
            .bookmarks
            .entries
            .iter()
            .find(|(_, link)| link == original_url)?;
        Some((title.clone(), url.clone(), ui.bookmarks.entries.clone()))
    });
    let Some((initial_title, url, all_entries)) = current_state else {
        return;
    };
    let folder_map = if super::pages::persistent() {
        load_folders()
    } else {
        HashMap::new()
    };
    let current_folder = folder_map.get(&url).cloned().unwrap_or_default();
    let folders = existing_folders_for(&all_entries, &folder_map);
    let initial_url = url.clone();

    dialogs::show_bookmark_editor(
        anchor,
        header,
        &initial_title,
        Some(&initial_url),
        &current_folder,
        folders,
        true,
        move |result| {
            super::in_window(window_id, || match result {
                DialogResult::Submit(fields) => {
                    let new_title = fields.get("title").map(String::as_str);
                    let new_url = fields.get("url").map(String::as_str);
                    let target_folder = resolve_submitted_folder(&fields);
                    let mut updated_url = None;
                    if let Err(e) = change(|items| {
                        updated_url = apply_bookmark_edit(items, &url, new_title, new_url);
                    }) {
                        eprintln!("Lesezeichen: {e}");
                        return;
                    }
                    if let Some(final_url) = updated_url {
                        if final_url != url {
                            update_folder_key(&url, Some(&final_url));
                        }
                        if super::pages::persistent() {
                            set_folder(&final_url, &target_folder);
                        }
                        refresh_all_bars();
                        sync_preferences();
                    }
                }
                DialogResult::Danger => {
                    let mut removed = false;
                    if let Err(e) = change(|items| {
                        let before = items.len();
                        items.retain(|(_, link)| link != &url);
                        removed = items.len() != before;
                    }) {
                        eprintln!("Lesezeichen: {e}");
                        return;
                    }
                    if removed {
                        update_folder_key(&url, None);
                        refresh_all_bars();
                        sync_preferences();
                    }
                }
                DialogResult::Secondary | DialogResult::Dismiss | DialogResult::Action => {}
            });
        },
    );
}

fn post_action(window_id: i32, action: BookmarkAction) {
    let mut task = BookmarkActionTask::new(window_id, action);
    post_task(ThreadId::UI, Some(&mut task));
}

fn bookmark_index(url: &str) -> Option<usize> {
    UI.with_borrow(|ui| {
        ui?.bookmarks
            .entries
            .iter()
            .position(|(_, candidate)| candidate == url)
    })
}

fn show_context_menu(window_id: i32, index: usize, x: i32, y: i32) {
    super::in_window(window_id, || {
        let Some(origin) =
            UI.with_borrow(|ui| ui.as_ref().map(|ui| ui.bookmarks.view.bounds_in_screen()))
        else {
            return;
        };
        let Some(window) = active().and_then(|view| view.window()) else {
            return;
        };
        let anchor = Anchor::Point(origin.x + x, origin.y + y);
        let Some(mut model) = menu_model_create(Some(&mut BookmarkContextMenuActions::new(
            window_id, index, anchor,
        ))) else {
            return;
        };
        model.add_item(1, Some(&CefString::from("Öffnen")));
        model.add_item(2, Some(&CefString::from("In neuem Tab öffnen")));
        model.add_separator();
        model.add_item(3, Some(&CefString::from("Bearbeiten…")));
        model.add_item(5, Some(&CefString::from("Adresse kopieren")));
        if super::pages::persistent() {
            model.add_item(7, Some(&CefString::from("Ordner setzen…")));
        }
        model.add_separator();
        model.add_item(6, Some(&CefString::from("Löschen")));
        if super::pages::persistent() {
            model.add_separator();
            model.add_item(8, Some(&CefString::from("Lesezeichen importieren (HTML)…")));
            model.add_item(9, Some(&CefString::from("Lesezeichen exportieren (HTML)…")));
        }
        for (kind, color) in theme::menu_colors() {
            model.set_color_at(-1, kind, color);
        }
        window.show_menu(
            Some(&mut model),
            Some(&Point {
                x: origin.x + x,
                y: origin.y + y,
            }),
            MenuAnchorPosition::TOPLEFT,
        );
    });
}

fn handle_context_command(window_id: i32, index: usize, anchor: Anchor, command_id: i32) {
    super::in_window(window_id, || match command_id {
        1 => post_action(window_id, BookmarkAction::Open(index)),
        2 => post_action(window_id, BookmarkAction::New(index)),
        3 => {
            if let Some((_, url)) = entry(index) {
                open_bookmark_editor(window_id, &url, anchor, "Lesezeichen bearbeiten");
            }
        }
        5 => copy_url(window_id, index),
        6 => post_action(window_id, BookmarkAction::Delete(index)),
        7 => prompt_set_folder(window_id, index),
        8 => prompt_import_html(window_id),
        9 => prompt_export_html(),
        _ => {}
    });
}

fn copy_url(window_id: i32, index: usize) {
    super::in_window(window_id, || {
        let Some((_, url)) = entry(index) else { return };
        let Some(view) = UI.with_borrow(|ui| ui.as_ref().map(|ui| ui.bookmarks.view.clone()))
        else {
            return;
        };
        let Some(browser) = view.browser() else {
            return;
        };
        let Some(frame) = browser.main_frame() else {
            return;
        };
        let quoted = serde_json::to_string(&url).unwrap_or_else(|_| "\"\"".to_string());
        let script = format!(
            r#"(async()=>{{const text={quoted};try{{await navigator.clipboard.writeText(text)}}catch{{const field=document.createElement('textarea');field.value=text;field.style.position='fixed';field.style.opacity='0';document.body.append(field);field.select();document.execCommand('copy');field.remove();}}}})()"#
        );
        frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
    });
}

fn show_folder_menu(window_id: i32, folder_name: &str, x: i32, y: i32) {
    if !super::pages::persistent() {
        return;
    }
    super::in_window(window_id, || {
        let Some(origin) =
            UI.with_borrow(|ui| ui.as_ref().map(|ui| ui.bookmarks.view.bounds_in_screen()))
        else {
            return;
        };
        let Some(window) = active().and_then(|view| view.window()) else {
            return;
        };
        let folders = load_folders();
        let members: Vec<(usize, String, String)> = UI
            .with_borrow(|ui| {
                let ui = ui.as_ref()?;
                Some(
                    ui.bookmarks
                        .entries
                        .iter()
                        .enumerate()
                        .filter(|(_, (_, url))| {
                            folders.get(url).map(String::as_str) == Some(folder_name)
                        })
                        .map(|(i, (title, url))| (i, title.clone(), url.clone()))
                        .collect(),
                )
            })
            .unwrap_or_default();
        if members.is_empty() {
            return;
        }
        let rename_id = (members.len() + 1) as i32;
        let Some(mut model) = menu_model_create(Some(&mut FolderMenuActions::new(
            window_id,
            folder_name.to_owned(),
            members.iter().map(|(i, _, _)| *i).collect(),
            rename_id,
        ))) else {
            return;
        };
        for (pos, (_, title, url)) in members.iter().enumerate() {
            let label = if title.is_empty() { url } else { title };
            let short: String = label.chars().take(60).collect();
            model.add_item((pos + 1) as i32, Some(&CefString::from(short.as_str())));
        }
        model.add_separator();
        model.add_item(rename_id, Some(&CefString::from("Ordner umbenennen…")));
        for (kind, color) in theme::menu_colors() {
            model.set_color_at(-1, kind, color);
        }
        window.show_menu(
            Some(&mut model),
            Some(&Point {
                x: origin.x + x,
                y: origin.y + y,
            }),
            MenuAnchorPosition::TOPLEFT,
        );
    });
}

wrap_menu_model_delegate! {
    struct FolderMenuActions {
        window_id: i32,
        folder_name: String,
        indices: Vec<usize>,
        rename_id: i32,
    }
    impl MenuModelDelegate {
        fn execute_command(&self, _model: Option<&mut MenuModel>, id: i32, _flags: EventFlags) {
            if id == self.rename_id {
                super::in_window(self.window_id, || {
                    prompt_rename_folder(self.window_id, self.folder_name.clone());
                });
                return;
            }
            if let Ok(pos) = usize::try_from(id - 1)
                && let Some(&index) = self.indices.get(pos)
            {
                post_action(self.window_id, BookmarkAction::Open(index));
            }
        }
    }
}

fn prompt_set_folder(window_id: i32, index: usize) {
    if !super::pages::persistent() {
        return;
    }
    let Some((_, url)) = entry(index) else {
        return;
    };
    let current = load_folders().get(&url).cloned().unwrap_or_default();
    dialogs::show_folder_prompt(
        Anchor::Bookmark,
        "Lesezeichen-Ordner",
        &current,
        move |result| {
            let DialogResult::Submit(fields) = result else {
                return;
            };
            let value = fields.get("value").map(String::as_str).unwrap_or("");
            super::in_window(window_id, || {
                set_folder(&url, value);
                refresh_all_bars();
            });
        },
    );
}

fn prompt_rename_folder(window_id: i32, old_name: String) {
    if !super::pages::persistent() {
        return;
    }
    let initial_name = old_name.clone();
    dialogs::show_folder_prompt(
        Anchor::Bookmark,
        "Ordner umbenennen",
        &initial_name,
        move |result| {
            let DialogResult::Submit(fields) = result else {
                return;
            };
            let new_name = fields.get("value").map(String::as_str).unwrap_or("");
            super::in_window(window_id, || {
                match mutate_folders(|map| rename_folder_entries(map, &old_name, new_name)) {
                    Ok(true) => refresh_all_bars(),
                    Ok(false) => {}
                    Err(e) => eprintln!("Oxyd: Lesezeichen-Ordner: {e}"),
                }
            });
        },
    );
}

wrap_task! {
    struct BookmarkActionTask {
        window_id: i32,
        action: BookmarkAction,
    }
    impl Task {
        fn execute(&self) {
            super::in_window(self.window_id, || handle_action(self.window_id, &self.action));
        }
    }
}

wrap_button_delegate! {
    struct BookmarkSpacerDelegate {}
    impl ViewDelegate {
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(theme::palette().toolbar);
            }
        }
    }
    impl ButtonDelegate {}
}

wrap_panel_delegate! {
    struct BookmarkPanelDelegate { overlay: OverlayController, }
    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 0, height: theme::BOOKMARK_BAR_HEIGHT }
        }
        fn minimum_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 0, height: theme::BOOKMARK_BAR_HEIGHT }
        }
        fn maximum_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: i32::MAX, height: theme::BOOKMARK_BAR_HEIGHT }
        }
        fn on_layout_changed(&self, _view: Option<&mut View>, bounds: Option<&Rect>) {
            if let Some(bounds) = bounds {
                self.overlay.set_bounds(Some(bounds));
            }
        }
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(theme::palette().toolbar);
            }
        }
    }
    impl PanelDelegate {}
}

wrap_request_handler! {
    struct BookmarkRequestHandler { window_id: i32, }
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
            if BAR.with(|bar| *bar == url) || STAR.with(|star| *star == url) {
                return 0;
            }
            if let Some(action) = parse_action(&url) {
                let mut task = BookmarkActionTask::new(self.window_id, action);
                post_task(ThreadId::UI, Some(&mut task));
            }
            1
        }
    }
}

wrap_load_handler! {
    struct BookmarkLoad { window_id: i32, }
    impl LoadHandler {
        fn on_load_end(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _status: i32) {
            let Some(frame) = frame else { return };
            let url = CefString::from(&frame.url()).to_string();
            super::in_window(self.window_id, || {
                if BAR.with(|bar| *bar == url)
                    && let Some(bar) = UI.with_borrow(|ui| Some(ui?.bookmarks.clone()))
                {
                    bar.rebuild();
                    refresh_progress();
                } else if STAR.with(|star| *star == url) && let Some(view) = active() {
                    refresh(&current_url(&view));
                }
            });
        }
    }
}

wrap_menu_model_delegate! {
    struct BookmarkContextMenuActions {
        window_id: i32,
        index: usize,
        anchor: Anchor,
    }
    impl MenuModelDelegate {
        fn execute_command(&self, _model: Option<&mut MenuModel>, id: i32, _flags: EventFlags) {
            handle_context_command(self.window_id, self.index, self.anchor, id);
        }
    }
}

wrap_context_menu_handler! {
    struct BookmarkContextMenuHandler { window_id: i32, }
    impl ContextMenuHandler {
        fn run_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> i32 {
            super::in_window(self.window_id, || {
                let Some(params) = params else { return 0 };
                let url = CefString::from(&params.unfiltered_link_url()).to_string();
                let url = if url.is_empty() {
                    CefString::from(&params.link_url()).to_string()
                } else {
                    url
                };
                let Some(index) = bookmark_index(&url) else { return 0 };
                show_context_menu(self.window_id, index, params.xcoord(), params.ycoord());
                if let Some(callback) = callback {
                    callback.cancel();
                }
                1
            })
        }
    }
}

wrap_client! {
    struct BookmarkClient { window_id: i32, }
    impl Client {
        fn load_handler(&self) -> Option<LoadHandler> {
            Some(BookmarkLoad::new(self.window_id))
        }
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(BookmarkRequestHandler::new(self.window_id))
        }
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(BookmarkContextMenuHandler::new(self.window_id))
        }
    }
}

wrap_browser_view_delegate! {
    struct BookmarkBrowserViewDelegate {}
    impl ViewDelegate {}
    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abgeschnittenen_drag_aus_der_adressleiste_ergaenzen() {
        assert_eq!(
            complete_dropped_url(
                "file:///home/dominik/Dokumente/Sta",
                "file:///home/dominik/Dokumente/Standardprojekt/oxyd/README.md",
            ),
            "file:///home/dominik/Dokumente/Standardprojekt/oxyd/README.md",
        );
        assert_eq!(
            complete_dropped_url("https://example.com/", "https://other.example/"),
            "https://example.com/",
        );
    }

    #[test]
    fn parsiert_lesezeichen_aktionen() {
        assert!(matches!(
            parse_action("oxyd-bookmark:rename?index=2&title=Hallo%20Welt"),
            Some(BookmarkAction::Rename { index: 2, title }) if title == "Hallo Welt"
        ));
        assert!(matches!(
            parse_action("oxyd-bookmark:edit?index=1&url=https%3A%2F%2Fexample.com%2F"),
            Some(BookmarkAction::Edit { index: 1, url }) if url == "https://example.com/"
        ));
        assert!(matches!(
            parse_action("oxyd-bookmark:add?url=https%3A%2F%2Fexample.com%2F"),
            Some(BookmarkAction::Add { url, .. }) if url == "https://example.com/"
        ));
        assert!(matches!(
            parse_action("oxyd-bookmark:context?index=3&x=42&y=17"),
            Some(BookmarkAction::Context {
                index: 3,
                x: 42,
                y: 17
            })
        ));
        assert!(matches!(
            parse_action("oxyd-bookmark:folder?name=Arbeit&x=10&y=28"),
            Some(BookmarkAction::Folder { name, x: 10, y: 28 }) if name == "Arbeit"
        ));
        assert!(matches!(
            parse_action("oxyd-bookmark:toggle"),
            Some(BookmarkAction::Toggle)
        ));
    }

    #[test]
    fn ordner_schluessel_werden_bereinigt_und_umgezogen() {
        let mut map = HashMap::new();
        map.insert("https://a.example/".to_owned(), "News".to_owned());
        map.insert("https://b.example/".to_owned(), "Dev".to_owned());

        assert!(cleanup_folder_key(&mut map, "https://a.example/", None));
        assert!(!map.contains_key("https://a.example/"));
        assert!(!cleanup_folder_key(&mut map, "https://missing.example/", None));

        assert!(cleanup_folder_key(
            &mut map,
            "https://b.example/",
            Some("https://b-neu.example/")
        ));
        assert!(!map.contains_key("https://b.example/"));
        assert_eq!(map.get("https://b-neu.example/").map(String::as_str), Some("Dev"));
    }

    #[test]
    fn lesezeichen_editor_aktualisiert_titel_url_und_ordner() {
        let mut entries = vec![
            ("Alt".to_owned(), "https://a.example/".to_owned()),
            ("Zwei".to_owned(), "https://b.example/".to_owned()),
        ];
        assert_eq!(
            apply_bookmark_edit(
                &mut entries,
                "https://a.example/",
                Some("  Neu  "),
                Some("https://a-neu.example/path")
            )
            .as_deref(),
            Some("https://a-neu.example/path")
        );
        assert_eq!(entries[0].0, "Neu");
        assert_eq!(entries[0].1, "https://a-neu.example/path");

        // Ungueltige oder doppelte URL bleibt unveraendert.
        assert_eq!(
            apply_bookmark_edit(
                &mut entries,
                "https://a-neu.example/path",
                Some("Behalten"),
                Some("javascript:alert(1)")
            )
            .as_deref(),
            Some("https://a-neu.example/path")
        );
        assert_eq!(entries[0].0, "Behalten");
        assert_eq!(
            apply_bookmark_edit(
                &mut entries,
                "https://a-neu.example/path",
                None,
                Some("https://b.example/")
            )
            .as_deref(),
            Some("https://a-neu.example/path")
        );

        let mut fields = HashMap::new();
        fields.insert("folder".to_owned(), "__new__".to_owned());
        fields.insert("new_folder".to_owned(), "  Projekte  ".to_owned());
        assert_eq!(resolve_submitted_folder(&fields), "Projekte");

        fields.insert("folder".to_owned(), "Arbeit".to_owned());
        fields.insert("new_folder".to_owned(), String::new());
        assert_eq!(resolve_submitted_folder(&fields), "Arbeit");

        fields.insert("folder".to_owned(), String::new());
        assert_eq!(resolve_submitted_folder(&fields), "");

        let mut folders = HashMap::new();
        folders.insert("https://a-neu.example/path".to_owned(), "Dev".to_owned());
        folders.insert("https://b.example/".to_owned(), "Arbeit".to_owned());
        folders.insert("https://orphan.example/".to_owned(), "Alt".to_owned());
        assert_eq!(
            existing_folders_for(&entries, &folders),
            vec!["Arbeit".to_owned(), "Dev".to_owned()]
        );
        assert!(rename_folder_entries(&mut folders, "Dev", "Code"));
        assert_eq!(
            folders.get("https://a-neu.example/path").map(String::as_str),
            Some("Code")
        );
        assert!(!rename_folder_entries(&mut folders, "Code", "   "));
    }

    #[test]
    fn reservierter_ordnername_wird_nicht_als_name_gesetzt() {
        assert!(is_reserved_folder_name("__new__"));
        assert!(!is_reserved_folder_name("Arbeit"));
        assert!(!is_reserved_folder_name(""));
    }
}
