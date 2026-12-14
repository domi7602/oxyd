//! Per-profile bookmarks for the desktop toolbar.
use super::theme::{self, Mode};
use super::{PREFS, Preferences, UI, active, current_url, navigate};
use cef::*;
use std::io;

type Entries = Vec<(String, String)>; // (title, URL)
const DROP_WIDTH: i32 = 160;

#[derive(Clone)]
pub(super) struct Bar {
    pub panel: Panel,
    layout: BoxLayout,
    pub star: LabelButton,
    entries: Entries,
}

fn path() -> io::Result<std::path::PathBuf> {
    Preferences::path()
        .map(|p| p.with_extension("bookmarks.json"))
        .ok_or_else(|| io::Error::other("HOME fehlt"))
}

fn load() -> io::Result<Entries> {
    match std::fs::read(path()?) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

pub(super) fn entries() -> Vec<(String, String)> {
    load().unwrap_or_default()
}

fn allowed(url: &str) -> bool {
    ["https://", "http://", "file://"]
        .iter()
        .any(|prefix| url.starts_with(prefix))
}

impl Bar {
    pub fn new(star: LabelButton) -> Option<Self> {
        let panel = panel_create(Some(&mut BookmarkPanel::new()))?;
        panel.set_background_color(theme::palette().toolbar);
        let light = theme::mode() == Mode::Light;
        let side = if light {
            theme::SPACE_LG
        } else {
            theme::SPACE_MD
        };
        let layout = panel.set_to_box_layout(Some(&BoxLayoutSettings {
            horizontal: 1,
            between_child_spacing: theme::SPACE_SM,
            inside_border_insets: Insets {
                top: if light { theme::SPACE_XS } else { 0 },
                bottom: theme::SPACE_SM,
                left: side,
                right: side,
            },
            cross_axis_alignment: AxisAlignment::CENTER,
            ..Default::default()
        }))?;
        let entries = load().unwrap_or_else(|e| {
            eprintln!("Lesezeichen: {e}");
            Vec::new()
        });
        let bar = Self {
            panel,
            layout,
            star,
            entries,
        };
        bar.rebuild();
        Some(bar)
    }

    fn rebuild(&self) {
        self.panel.remove_all_child_views();
        if !self.entries.is_empty() {
            add_link(&self.panel, Action::Menu, "»", "Alle Lesezeichen");
            for (index, (title, url)) in self.entries.iter().enumerate() {
                let mut label = title.chars().take(24).collect::<String>();
                if label.len() < title.len() {
                    label.push('…');
                }
                add_link(
                    &self.panel,
                    Action::Open(index),
                    &label,
                    &format!("{title}\n{url}"),
                );
                add_link(
                    &self.panel,
                    Action::Remove(index),
                    "×",
                    &format!("„{title}“ entfernen"),
                );
            }
        }
        // Native Textfelder nehmen auch markierte URLs aus der Adressleiste an.
        if let Some(field) = textfield_create(Some(&mut DropTarget::new())) {
            let hint = if self.entries.is_empty() {
                "URL hierher ziehen oder mit Strg+D ein Lesezeichen hinzufügen"
            } else {
                "URL hierher ziehen"
            };
            field.set_placeholder_text(Some(&CefString::from(hint)));
            field.set_accessible_name(Some(&CefString::from("URL als Lesezeichen ablegen")));
            let mut view = View::from(&field);
            self.panel.add_child_view(Some(&mut view));
            self.layout.set_flex_for_view(Some(&mut view), 1);
        }
        // Die Lesezeichenleiste ist bewusst permanent sichtbar.
        fit_links(&self.panel, self.panel.bounds().width);
        self.panel.set_visible(1);
        self.panel.invalidate_layout();
    }
}

// Nach dem Menü folgen Titel/×-Paare und zuletzt das flexible Ablagefeld.
// Überzählige Einträge bleiben über » erreichbar.
fn fit_links(panel: &Panel, width: i32) {
    let count = panel.child_view_count() as i32;
    if count < 4 || width <= 0 {
        return;
    }
    let Some(menu) = panel.child_view_at(0) else {
        return;
    };
    let mut left =
        width - 2 * theme::SPACE_LG - menu.preferred_size().width - theme::SPACE_SM - DROP_WIDTH;
    for i in (1..count - 2).step_by(2) {
        let (Some(title), Some(remove)) = (panel.child_view_at(i), panel.child_view_at(i + 1))
        else {
            break;
        };
        left -= title.preferred_size().width + remove.preferred_size().width + 2 * theme::SPACE_SM;
        let visible = (left >= 0) as i32;
        if title.is_visible() != visible {
            title.set_visible(visible);
            remove.set_visible(visible);
        }
    }
}

wrap_panel_delegate! {
    struct BookmarkPanel {}
    impl ViewDelegate {
        fn on_layout_changed(&self, view: Option<&mut View>, bounds: Option<&Rect>) {
            if let (Some(panel), Some(bounds)) = (view.and_then(|v| v.as_panel()), bounds) {
                fit_links(&panel, bounds.width);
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

wrap_textfield_delegate! {
    struct DropTarget {}
    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: DROP_WIDTH, height: theme::BOOKMARK_HEIGHT + 4 }
        }
    }
    impl TextfieldDelegate {
        fn on_after_user_action(&self, field: Option<&mut Textfield>) {
            let Some(field) = field else { return };
            let text = CefString::from(&field.text()).to_string();
            if text.is_empty() { return; }
            field.set_text(Some(&CefString::from("")));
            let raw = text.trim();
            if !allowed(raw) || raw.chars().any(char::is_control) { return; }
            let Ok(url) = url::Url::parse(raw) else { return };
            let Some(window) = field.window() else { return };
            post_task(ThreadId::UI, Some(&mut SaveDrop::new(window.id(), url.to_string())));
        }
    }
}

wrap_task! {
    struct SaveDrop { window_id: i32, url: String, }
    impl Task {
        fn execute(&self) {
            super::in_window(self.window_id, || {
                let Some(view) = active() else { return };
                let current = current_url(&view);
                let title = if self.url == current { current_title() } else { String::new() };
                save(self.url.clone(), title, false);
                if self.url == current {
                    if let Some(address) = super::address() {
                        address.set_text(Some(&CefString::from(current.as_str())));
                    }
                }
            });
        }
    }
}

pub(super) fn refresh(url: &str) {
    UI.with_borrow(|state| {
        let Some(ui) = state else { return };
        let bar = &ui.bookmarks;
        let saved = bar.entries.iter().any(|(_, link)| link == url);
        let icon = if !saved {
            crate::shared::icons::bookmark_outline()
        } else {
            crate::shared::icons::bookmark_saved(PREFS.with_borrow(|p| p.cool))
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
    });
}

pub(super) fn sync_preferences() {
    let Some(view) = active() else { return };
    UI.with_borrow(|state| {
        if let Some(ui) = state {
            ui.bookmarks.panel.set_visible(1);
        }
    });
    if let Some(window) = view.window() {
        window.layout();
    }
    refresh(&current_url(&view));
}

fn change(edit: impl FnOnce(&mut Entries)) -> io::Result<()> {
    let path = path()?;
    std::fs::create_dir_all(path.parent().unwrap())?;
    // Lock a stable inode: the JSON file itself is replaced on each edit.
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    let mut entries = load()?;
    edit(&mut entries);
    let temp = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temp)?;
    serde_json::to_writer_pretty(&mut file, &entries)?;
    file.sync_all()?;
    std::fs::rename(temp, path)?;
    drop(lock);
    // CEF layout callbacks can re-enter the window registry.
    let bars = super::WINDOWS.with_borrow_mut(|windows| {
        windows
            .iter_mut()
            .map(|(&id, ui)| {
                ui.bookmarks.entries.clone_from(&entries);
                (id, ui.bookmarks.clone())
            })
            .collect::<Vec<_>>()
    });
    for (id, bar) in bars {
        super::in_window(id, || {
            bar.rebuild();
            sync_preferences();
        });
    }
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
    if let Err(e) = change(|entries| {
        if remove {
            entries.retain(|(_, link)| link != &url);
        } else if !entries.iter().any(|(_, link)| link == &url) {
            let title = if title.is_empty() || title == "Oxyd" {
                url.clone()
            } else {
                title
            };
            entries.push((title, url));
        }
    }) {
        eprintln!("Lesezeichen: {e}");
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

#[derive(Clone, Copy)]
enum Action {
    Menu,
    Open(usize),
    Remove(usize),
}

fn remove(url: String) {
    // Erst nach dem Klick neu aufbauen: Der auslösende Button wird dabei entfernt.
    post_task(
        ThreadId::UI,
        Some(&mut RemoveBookmark::new(super::CURRENT.get(), url)),
    );
}

wrap_task! {
    struct RemoveBookmark { window_id: i32, url: String, }
    impl Task {
        fn execute(&self) {
            super::in_window(self.window_id, || {
                if let Err(e) = change(|items| items.retain(|(_, link)| link != &self.url)) {
                    eprintln!("Lesezeichen: {e}");
                }
            });
        }
    }
}

wrap_button_delegate! {
    struct BookmarkLink { action: Action, }
    impl ViewDelegate {
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(theme::palette().toolbar);
            }
        }
    }
    impl ButtonDelegate {
        fn on_button_pressed(&self, button: Option<&mut Button>) {
            let Some(button) = button else { return };
            let Some(window) = button.window() else { return };
            super::in_window(window.id(), || {
                let url = |i: usize| UI.with_borrow(|s| Some(s?.bookmarks.entries.get(i)?.1.clone()));
                match self.action {
                    Action::Open(i) => if let Some(link) = url(i) { open(&link); },
                    Action::Remove(i) => if let Some(link) = url(i) { remove(link); },
                    Action::Menu => show_all(button),
                }
            });
        }
    }
}

fn add_link(panel: &Panel, action: Action, label: &str, tooltip: &str) -> Option<LabelButton> {
    let mut delegate = BookmarkLink::new(action);
    let button = label_button_create(Some(&mut delegate), Some(&CefString::from(label)))?;
    button.set_tooltip_text(Some(&CefString::from(tooltip)));
    button.set_accessible_name(Some(&CefString::from(
        if matches!(action, Action::Open(_)) {
            label
        } else {
            tooltip
        },
    )));
    let palette = super::theme::palette();
    let remove = matches!(action, Action::Remove(_));
    button.set_enabled_text_colors(if remove {
        palette.text_muted
    } else {
        palette.text
    });
    for (state, color) in [
        (
            ButtonState::HOVERED,
            if remove {
                palette.danger
            } else {
                palette.accent
            },
        ),
        (ButtonState::PRESSED, palette.accent),
        (ButtonState::DISABLED, palette.text_muted),
    ] {
        button.set_text_color(state, color);
    }
    button.set_minimum_size(Some(&Size {
        width: if remove { 22 } else { 28 },
        height: super::theme::BOOKMARK_HEIGHT,
    }));
    button.set_maximum_size(Some(&Size {
        width: super::theme::BOOKMARK_MAX_WIDTH,
        height: 28,
    }));
    button.set_ink_drop_enabled(1);
    panel.add_child_view(Some(&mut View::from(&button)));
    Some(button)
}

wrap_menu_model_delegate! {
    struct BookmarkMenu { window_id: i32, entries: Entries, }
    impl MenuModelDelegate {
        fn execute_command(&self, _model: Option<&mut MenuModel>, id: i32, _flags: EventFlags) {
            if id < 1 { return; }
            let index = ((id - 1) / 2) as usize;
            let Some((_, url)) = self.entries.get(index) else { return };
            super::in_window(self.window_id, || {
                if id % 2 == 1 { open(url); } else { remove(url.clone()); }
            });
        }
    }
}

fn show_all(button: &Button) {
    let Some(window) = button.window() else {
        return;
    };
    let Some(entries) = UI.with_borrow(|ui| Some(ui?.bookmarks.entries.clone())) else {
        return;
    };
    let Some(mut model) = menu_model_create(Some(&mut BookmarkMenu::new(window.id(), entries)))
    else {
        return;
    };
    let Some(remove) = model.add_sub_menu(0, Some(&CefString::from("Lesezeichen entfernen")))
    else {
        return;
    };
    model.add_separator();
    UI.with_borrow(|state| {
        let Some(ui) = state else { return };
        for (i, (title, url)) in ui.bookmarks.entries.iter().enumerate() {
            let id = i as i32 * 2 + 1;
            let name = title.chars().take(48).collect::<String>();
            let host = url.split('/').nth(2).unwrap_or_default();
            let label = CefString::from(format!("{name}    {host}").replace('&', "&&").as_str());
            model.add_item(id, Some(&label));
            remove.add_item(id + 1, Some(&label));
        }
    });
    let r = button.bounds_in_screen();
    window.show_menu(
        Some(&mut model),
        Some(&Point {
            x: r.x,
            y: r.y + r.height,
        }),
        MenuAnchorPosition::TOPLEFT,
    );
}
