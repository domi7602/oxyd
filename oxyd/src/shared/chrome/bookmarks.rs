//! Per-profile bookmarks for the desktop toolbar.
use super::{PREFS, Preferences, UI, active, current_url, navigate};
use cef::*;
use std::io;

type Entries = Vec<(String, String)>; // (title, URL)

pub(super) struct Bar {
    pub panel: Panel,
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

fn allowed(url: &str) -> bool {
    ["https://", "http://", "file://"]
        .iter()
        .any(|prefix| url.starts_with(prefix))
}

impl Bar {
    pub fn new(star: LabelButton) -> Option<Self> {
        let panel = panel_create(None)?;
        panel.set_background_color(super::theme::palette().toolbar);
        panel.set_to_box_layout(Some(&BoxLayoutSettings {
            horizontal: 1,
            between_child_spacing: 4,
            inside_border_insets: Insets {
                top: 0,
                bottom: 4,
                left: 8,
                right: 8,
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
            star,
            entries,
        };
        bar.rebuild();
        Some(bar)
    }

    fn rebuild(&self) {
        self.panel.remove_all_child_views();
        if !self.entries.is_empty() {
            add_link(&self.panel, None, "»", "Alle Lesezeichen");
            for (index, (title, url)) in self.entries.iter().enumerate() {
                let mut label = title.chars().take(24).collect::<String>();
                if label.len() < title.len() {
                    label.push('…');
                }
                add_link(&self.panel, Some(index), &label, &format!("{title}\n{url}"));
            }
        }
        self.panel.set_visible(
            (!self.entries.is_empty() && !PREFS.with_borrow(|p| p.hide_bookmarks)) as i32,
        );
        self.panel.invalidate_layout();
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
            let show = !ui.bookmarks.entries.is_empty() && !PREFS.with_borrow(|p| p.hide_bookmarks);
            ui.bookmarks.panel.set_visible(show as i32);
        }
    });
    if let Some(window) = view.window() {
        window.layout();
    }
    refresh(&current_url(&view));
}

fn change(edit: impl FnOnce(&mut Entries)) -> io::Result<()> {
    // Don't overwrite a damaged or unreadable file.
    let mut entries = load()?;
    edit(&mut entries);
    let path = path()?;
    std::fs::create_dir_all(path.parent().unwrap())?;
    let temp = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temp)?;
    serde_json::to_writer_pretty(&mut file, &entries)?;
    file.sync_all()?;
    std::fs::rename(temp, path)?;
    UI.with_borrow_mut(|state| {
        if let Some(ui) = state {
            ui.bookmarks.entries = entries;
            ui.bookmarks.rebuild();
        }
    });
    sync_preferences();
    Ok(())
}

pub(super) fn toggle() {
    let Some(view) = active() else { return };
    let url = current_url(&view);
    if !allowed(&url) {
        return;
    }
    let title = UI
        .with_borrow(|state| {
            let ui = state?;
            let title = &ui.tabs[ui.current].title;
            Some(title.strip_suffix(" — Oxyd").unwrap_or(title).to_owned())
        })
        .unwrap_or_default();
    if let Err(e) = change(|entries| {
        if entries.iter().any(|(_, link)| link == &url) {
            entries.retain(|(_, link)| link != &url);
        } else {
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

fn open(index: usize) {
    let url = UI.with_borrow(|s| {
        s.as_ref()?
            .bookmarks
            .entries
            .get(index)
            .map(|(_, url)| url.clone())
    });
    if let (Some(view), Some(url)) = (active(), url) {
        if allowed(&url) {
            navigate(&view, &url);
            view.request_focus();
        }
    }
}

wrap_button_delegate! {
    struct BookmarkLink { index: Option<usize>, }
    impl ViewDelegate {}
    impl ButtonDelegate {
        fn on_button_pressed(&self, button: Option<&mut Button>) {
            if let Some(i) = self.index {
                open(i);
            } else if let Some(button) = button {
                show_all(button);
            }
        }
    }
}

fn add_link(panel: &Panel, index: Option<usize>, label: &str, tooltip: &str) {
    let mut delegate = BookmarkLink::new(index);
    let Some(button) = label_button_create(Some(&mut delegate), Some(&CefString::from(label)))
    else {
        return;
    };
    button.set_tooltip_text(Some(&CefString::from(tooltip)));
    button.set_accessible_name(Some(&CefString::from(if index.is_none() {
        tooltip
    } else {
        label
    })));
    let palette = super::theme::palette();
    button.set_enabled_text_colors(palette.text);
    for (state, color) in [
        (ButtonState::HOVERED, palette.accent),
        (ButtonState::PRESSED, palette.accent),
        (ButtonState::DISABLED, palette.text_muted),
    ] {
        button.set_text_color(state, color);
    }
    button.set_minimum_size(Some(&Size {
        width: 28,
        height: super::theme::BOOKMARK_HEIGHT,
    }));
    button.set_maximum_size(Some(&Size {
        width: super::theme::BOOKMARK_MAX_WIDTH,
        height: 28,
    }));
    button.set_ink_drop_enabled(1);
    panel.add_child_view(Some(&mut View::from(&button)));
}

wrap_menu_model_delegate! {
    struct BookmarkMenu;
    impl MenuModelDelegate {
        fn execute_command(&self, _model: Option<&mut MenuModel>, id: i32, _flags: EventFlags) {
            if id < 1 { return; }
            let index = ((id - 1) / 2) as usize;
            if id % 2 == 1 {
                open(index);
            } else if let Err(e) = change(|items| {
                if index < items.len() { items.remove(index); }
            }) {
                eprintln!("Lesezeichen: {e}");
            }
        }
    }
}

fn show_all(button: &Button) {
    let Some(window) = button.window() else {
        return;
    };
    let Some(mut model) = menu_model_create(Some(&mut BookmarkMenu::new())) else {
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
