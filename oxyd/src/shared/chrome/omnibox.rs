//! Brave-aehnliche Adressvorschlaege: Verlauf, Lesezeichen, offene Tabs sowie
//! direkte Suche/Adresse. Private Sitzungen bleiben vollstaendig fluechtig.
use super::bookmarks;
use super::theme;
use super::{
    PREFS, PanelKind, UI, WINDOWS, active, home_url, is_home, navigate, percent_encode,
    themed_panel,
};
use cef::*;
use serde_json::Value;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_HISTORY: usize = 200;
const MAX_SUGGESTIONS: usize = 7;
const ROW_HEIGHT: i32 = 46;
const PANEL_PADDING: i32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    History,
    Bookmark,
    Tab(i32),
    Search,
    Url,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::History => "Verlauf",
            Self::Bookmark => "Lesezeichen",
            Self::Tab(_) => "Zum Tab wechseln",
            Self::Search => "Suche",
            Self::Url => "Adresse",
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Suggestion {
    title: String,
    subtitle: String,
    url: String,
    kind: Kind,
}

#[derive(Clone, Debug)]
struct Visit {
    title: String,
    url: String,
    last_visit: u64,
}

fn history_path() -> Option<PathBuf> {
    if super::super::session::private() {
        return None;
    }
    let home = std::env::var_os("HOME")?;
    let profile = super::super::session::profile()?;
    Some(
        PathBuf::from(home)
            .join(".config/oxyd")
            .join(format!("{profile}.history.json")),
    )
}

fn load_history() -> Vec<Visit> {
    let Some(path) = history_path() else {
        return Vec::new();
    };
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return Vec::new();
    };
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(Visit {
                title: item.get("title")?.as_str()?.to_owned(),
                url: item.get("url")?.as_str()?.to_owned(),
                last_visit: item.get("last_visit")?.as_u64()?,
            })
        })
        .take(MAX_HISTORY)
        .collect()
}

pub(super) fn recent() -> impl Iterator<Item = (String, String)> {
    load_history()
        .into_iter()
        .map(|visit| (visit.title, visit.url))
}

pub(super) fn clear_history() -> io::Result<()> {
    save_history(&[])
}

fn save_history(history: &[Visit]) -> io::Result<()> {
    let Some(path) = history_path() else {
        return Ok(());
    };
    fs::create_dir_all(path.parent().unwrap())?;
    let value = history
        .iter()
        .map(|visit| {
            serde_json::json!({
                "title": visit.title,
                "url": visit.url,
                "last_visit": visit.last_visit,
            })
        })
        .collect::<Vec<_>>();
    let temp = path.with_extension("tmp");
    let mut options = fs::OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temp)?;
    serde_json::to_writer_pretty(&mut file, &Value::Array(value))?;
    file.sync_all()?;
    fs::rename(temp, path)
}

pub(super) fn record(url: &str, title: &str) {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return;
    }
    if is_home(url) || history_path().is_none() {
        return;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_secs())
        .unwrap_or(0);
    let title = if title.trim().is_empty() {
        pretty_url(url)
    } else {
        title.trim().to_owned()
    };
    let mut history = load_history();
    history.retain(|visit| visit.url != url);
    history.insert(
        0,
        Visit {
            title,
            url: url.to_owned(),
            last_visit: now,
        },
    );
    history.truncate(MAX_HISTORY);
    if let Err(error) = save_history(&history) {
        eprintln!("Verlauf: {error}");
    }
}

fn pretty_url(url: &str) -> String {
    url.strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
        .trim_end_matches('/')
        .to_owned()
}

fn looks_like_url(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    !value.contains(char::is_whitespace)
        && (lower.starts_with("localhost")
            || lower.starts_with("127.0.0.1")
            || lower.starts_with("[::1]")
            || lower.contains(".onion")
            || value.contains('.')
            || value.contains(':'))
}

fn search_url(query: &str) -> String {
    let base = PREFS.with_borrow(|prefs| {
        if prefs.google {
            "https://www.google.com/search?q="
        } else {
            "https://duckduckgo.com/?q="
        }
    });
    format!("{base}{}", percent_encode(query))
}

fn score(title: &str, url: &str, query: &str) -> u32 {
    if query.is_empty() {
        return 1;
    }
    let title = title.to_ascii_lowercase();
    let url = url.to_ascii_lowercase();
    if url == query {
        1000
    } else if url.starts_with(query) {
        900
    } else if title.starts_with(query) {
        850
    } else if url.contains(query) {
        700
    } else if title.contains(query) {
        650
    } else {
        0
    }
}

fn suggest(query: &str) -> Vec<Suggestion> {
    let query = query.trim();
    let lower = query.to_ascii_lowercase();
    let mut items = Vec::new();

    if !query.is_empty() {
        if looks_like_url(query) {
            items.push(Suggestion {
                title: query.to_owned(),
                subtitle: "Adresse öffnen".into(),
                url: super::resolve_input(query, &home_url()),
                kind: Kind::Url,
            });
        } else {
            items.push(Suggestion {
                title: format!("„{query}“ suchen"),
                subtitle: if PREFS.with_borrow(|prefs| prefs.google) {
                    "Google"
                } else {
                    "DuckDuckGo"
                }
                .into(),
                url: search_url(query),
                kind: Kind::Search,
            });
        }
    }

    for (title, url) in bookmarks::entries() {
        let rank = score(&title, &url, &lower);
        if rank == 0 {
            continue;
        }
        items.push(Suggestion {
            title: if title.trim().is_empty() {
                pretty_url(&url)
            } else {
                title
            },
            subtitle: format!("{} · {}", Kind::Bookmark.label(), pretty_url(&url)),
            url,
            kind: Kind::Bookmark,
        });
    }

    for visit in load_history() {
        let rank = score(&visit.title, &visit.url, &lower);
        if rank == 0 {
            continue;
        }
        items.push(Suggestion {
            title: visit.title,
            subtitle: format!("{} · {}", Kind::History.label(), pretty_url(&visit.url)),
            url: visit.url,
            kind: Kind::History,
        });
    }

    WINDOWS.with(|windows| {
        for ui in windows.borrow().values() {
            for tab in &ui.tabs {
                let rank = score(&tab.title, &tab.url, &lower);
                if rank == 0 || tab.url.is_empty() || super::pages::identify(&tab.url).is_some() {
                    continue;
                }
                let Some(browser) = tab.view.browser() else {
                    continue;
                };
                let kind = Kind::Tab(browser.identifier());
                items.push(Suggestion {
                    title: if tab.title.trim().is_empty() {
                        pretty_url(&tab.url)
                    } else {
                        tab.title.clone()
                    },
                    subtitle: format!("{} · {}", kind.label(), pretty_url(&tab.url)),
                    url: tab.url.clone(),
                    kind,
                });
            }
        }
    });

    items.sort_by(|a, b| {
        let a_rank = score(&a.title, &a.url, &lower) + kind_bonus(a.kind);
        let b_rank = score(&b.title, &b.url, &lower) + kind_bonus(b.kind);
        b_rank.cmp(&a_rank)
    });
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(item.url.clone()))
        .take(MAX_SUGGESTIONS)
        .collect()
}

fn kind_bonus(kind: Kind) -> u32 {
    match kind {
        Kind::Bookmark => 40,
        Kind::Tab(_) => 50,
        Kind::History => 20,
        Kind::Url | Kind::Search => 1000,
    }
}

struct RowViews {
    panel: Panel,
    title: LabelButton,
    subtitle: LabelButton,
}

pub(super) struct Omnibox {
    panel: Panel,
    controller: OverlayController,
    rows: Vec<RowViews>,
    suggestions: Vec<Suggestion>,
    selected: Option<usize>,
    visible: bool,
}

impl Omnibox {
    pub(super) fn new(window: &Window) -> Option<Self> {
        let panel = themed_panel(PanelKind::Border)?;
        panel.set_to_box_layout(Some(&BoxLayoutSettings {
            horizontal: 0,
            between_child_spacing: 1,
            inside_border_insets: Insets {
                top: PANEL_PADDING,
                left: PANEL_PADDING,
                bottom: PANEL_PADDING,
                right: PANEL_PADDING,
            },
            cross_axis_alignment: AxisAlignment::STRETCH,
            ..Default::default()
        }))?;
        let mut view = View::from(&panel);
        let controller = window.add_overlay_view(Some(&mut view), DockingMode::CUSTOM, 0)?;
        controller.set_visible(0);
        Some(Self {
            panel,
            controller,
            rows: Vec::new(),
            suggestions: Vec::new(),
            selected: None,
            visible: false,
        })
    }

    pub(super) fn is_visible(&self) -> bool {
        self.visible
    }

    pub(super) fn hide(&mut self) {
        self.controller.set_visible(0);
        self.visible = false;
        self.selected = None;
    }

    pub(super) fn move_selection(&mut self, delta: i32) {
        if self.suggestions.is_empty() {
            return;
        }
        self.selected = Some(match self.selected {
            Some(index) => {
                (index as i32 + delta).rem_euclid(self.suggestions.len() as i32) as usize
            }
            None if delta >= 0 => 0,
            None => self.suggestions.len() - 1,
        });
        self.refresh_selection();
    }

    fn refresh_selection(&self) {
        for (index, row) in self.rows.iter().enumerate() {
            let selected = self.selected == Some(index);
            let background = if selected {
                theme::palette().surface_hover
            } else {
                theme::palette().surface
            };
            View::from(&row.panel).set_background_color(background);
            View::from(&row.title).set_background_color(background);
            View::from(&row.subtitle).set_background_color(background);
        }
    }

    pub(super) fn show(
        &mut self,
        window: &Window,
        address: &Textfield,
        suggestions: Vec<Suggestion>,
    ) {
        if suggestions.is_empty() {
            self.hide();
            return;
        }
        self.selected = None;
        self.panel.remove_all_child_views();
        self.rows.clear();
        self.suggestions.clear();

        for item in suggestions {
            let Some(row) = suggestion_row(&item) else {
                continue;
            };
            self.panel.add_child_view(Some(&mut View::from(&row.panel)));
            self.rows.push(row);
            self.suggestions.push(item);
        }
        if self.rows.is_empty() {
            self.hide();
            return;
        }

        self.position(window, address);
        self.refresh_selection();
    }

    pub(super) fn position(&mut self, window: &Window, address: &Textfield) {
        let screen = address.bounds_in_screen();
        let client = window.client_area_bounds_in_screen();
        // In a narrow window the address field may only fit a few characters.
        let (x, width) = if client.width < theme::COMPACT_WIDTH {
            (theme::SPACE_MD, client.width - 2 * theme::SPACE_MD)
        } else {
            (screen.x - client.x, screen.width)
        };
        let y = screen.y + screen.height - client.y + theme::SPACE_SM;
        let available = client.height - y - theme::SPACE_MD;
        // Preferred height follows the actual row labels; ROW_HEIGHT is only a
        // fallback because label fonts can vary with the desktop theme.
        let preferred = View::from(&self.panel).preferred_size().height;
        let desired = preferred.max(self.rows.len() as i32 * ROW_HEIGHT + PANEL_PADDING * 2);
        if available < ROW_HEIGHT || width <= 0 {
            self.hide();
            return;
        }
        self.controller.set_bounds(Some(&Rect {
            x,
            y,
            width,
            height: desired.min(available),
        }));
        self.panel.layout();
        self.controller.set_visible(1);
        self.visible = true;
    }
}

fn suggestion_row(item: &Suggestion) -> Option<RowViews> {
    let panel = themed_panel(PanelKind::Surface)?;
    panel.set_to_box_layout(Some(&BoxLayoutSettings {
        horizontal: 0,
        between_child_spacing: 0,
        inside_border_insets: Insets {
            top: 5,
            left: theme::SPACE_LG,
            bottom: 5,
            right: theme::SPACE_LG,
        },
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    }))?;

    let mut title_delegate = SuggestionButton::new(item.url.clone(), item.kind);
    let title = label_button_create(
        Some(&mut title_delegate),
        Some(&CefString::from(item.title.as_str())),
    )?;
    title.set_horizontal_alignment(HorizontalAlignment::LEFT);
    title.set_enabled_text_colors(theme::palette().text);
    title.set_focusable(0);
    title.set_minimum_size(Some(&Size {
        width: 0,
        height: 22,
    }));
    title.set_maximum_size(Some(&Size {
        width: i32::MAX,
        height: 24,
    }));
    View::from(&title).set_background_color(theme::palette().surface);

    let mut subtitle_delegate = SuggestionButton::new(item.url.clone(), item.kind);
    let subtitle = label_button_create(
        Some(&mut subtitle_delegate),
        Some(&CefString::from(item.subtitle.as_str())),
    )?;
    subtitle.set_horizontal_alignment(HorizontalAlignment::LEFT);
    subtitle.set_enabled_text_colors(theme::palette().text_muted);
    subtitle.set_focusable(0);
    subtitle.set_minimum_size(Some(&Size {
        width: 0,
        height: 16,
    }));
    subtitle.set_maximum_size(Some(&Size {
        width: i32::MAX,
        height: 22,
    }));
    View::from(&subtitle).set_background_color(theme::palette().surface);

    panel.add_child_view(Some(&mut View::from(&title)));
    panel.add_child_view(Some(&mut View::from(&subtitle)));
    Some(RowViews {
        panel,
        title,
        subtitle,
    })
}

wrap_button_delegate! {
    struct SuggestionButton { url: String, kind: Kind, }
    impl ViewDelegate {
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(theme::palette().surface);
            }
        }
    }
    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {
            activate_url(&self.url, self.kind);
        }
    }
}

fn activate_url(url: &str, kind: Kind) {
    hide();
    if let Kind::Tab(id) = kind {
        let target = WINDOWS.with_borrow(|windows| {
            windows.values().find_map(|ui| {
                let index = ui.tabs.iter().position(|tab| {
                    tab.url == url && tab.view.browser().is_some_and(|b| b.identifier() == id)
                })?;
                Some((ui.tabs[index].view.window()?, index))
            })
        });
        if let Some((window, index)) = target {
            if let Some(view) = active() {
                super::display_url(&super::current_url(&view));
            }
            window.activate();
            super::activate(&window);
            super::switch(index);
            return;
        }
    }
    if let Some(view) = active() {
        navigate(&view, url);
        view.request_focus();
    }
}

pub(super) fn show_for_text(text: &str) {
    let suggestions = suggest(text);
    let Some(view) = active() else { return };
    let Some(window) = view.window() else { return };
    let Some(address) = super::address() else {
        return;
    };
    UI.with_borrow_mut(|ui| {
        if let Some(ui) = ui {
            ui.omnibox.show(&window, &address, suggestions);
        }
    });
}

pub(super) fn hide() {
    UI.with_borrow_mut(|ui| {
        if let Some(ui) = ui {
            ui.omnibox.hide();
        }
    });
}

pub(super) fn is_visible() -> bool {
    UI.with_borrow(|ui| ui.is_some_and(|ui| ui.omnibox.is_visible()))
}

pub(super) fn move_selection(delta: i32) {
    UI.with_borrow_mut(|ui| {
        if let Some(ui) = ui {
            ui.omnibox.move_selection(delta);
        }
    });
}

pub(super) fn submit(text: &str) {
    let selected = UI.with_borrow(|ui| {
        let omnibox = &ui?.omnibox;
        omnibox.suggestions.get(omnibox.selected?).cloned()
    });
    if let Some(item) = selected {
        activate_url(&item.url, item.kind);
    } else {
        activate_url(&super::resolve_input(text, &home_url()), Kind::Url);
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, pretty_url, score, suggest};

    #[test]
    fn bewertet_urls_titel_und_teiltreffer() {
        assert_eq!(
            score("Seite", "https://example.com/a", "https://example"),
            900
        );
        assert_eq!(score("Seite", "https://example.com/a", "example"), 700);
        assert_eq!(
            score("Rust Programmiersprache", "https://rust-lang.org", "rust"),
            850
        );
        assert_eq!(score("Seite", "https://example.com/a", "fehlt"), 0);
    }

    #[test]
    fn entfernt_protokoll_und_schraegstrich() {
        assert_eq!(pretty_url("https://example.com/"), "example.com");
        assert_eq!(pretty_url("http://localhost:8080/a"), "localhost:8080/a");
    }

    #[test]
    fn leerer_anfang_hat_keine_suchaktion() {
        assert!(suggest("").iter().all(|item| item.kind != Kind::Search));
    }
}
