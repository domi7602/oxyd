//! Brave-aehnliche Adressvorschlaege: Verlauf, Lesezeichen, offene Tabs sowie
//! direkte Suche/Adresse. Private Sitzungen bleiben vollstaendig fluechtig.
use super::bookmarks;
use super::theme;
use super::{
    PREFS, PanelKind, UI, WINDOWS, active, home_url, is_home, navigate, search_url,
    themed_panel,
};
use cef::*;
use serde_json::Value;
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
    let dir = super::super::config_dir()?;
    let profile = super::super::session::profile()?;
    Some(dir.join(format!("{profile}.history.json")))
}

fn load_history() -> Vec<Visit> {
    let Some(path) = history_path() else {
        return Vec::new();
    };
    let Some(bytes) = crate::shared::read_bounded(&path, 8 * 1024 * 1024) else {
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
    let data = serde_json::to_vec_pretty(&Value::Array(value))?;
    crate::shared::atomic_write(&path, &data)
}

pub(super) fn record(url: &str, title: &str) {
    // Dieselben Regeln wie für die Sitzungsdatei: Adressen mit Zugangsdaten,
    // Onion-Adressen und überlange Adressen gehören nicht in den
    // Klartext-Verlauf (GET-Logins, OAuth-Parameter).
    if !super::recovery::safe(url) {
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
                subtitle: PREFS.with_borrow(|prefs| prefs.search.label()).into(),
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
            subtitle: pretty_url(&url),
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
            subtitle: pretty_url(&visit.url),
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
                    subtitle: pretty_url(&tab.url),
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
    background: Vec<View>,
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
            for view in &row.background {
                view.set_background_color(background);
            }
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
    let layout = panel.set_to_box_layout(Some(&BoxLayoutSettings {
        horizontal: 1,
        between_child_spacing: theme::SPACE_MD,
        inside_border_insets: Insets {
            top: 5,
            left: theme::SPACE_LG,
            bottom: 5,
            right: theme::SPACE_LG,
        },
        cross_axis_alignment: AxisAlignment::CENTER,
        ..Default::default()
    }))?;

    // Linkes Symbol: Favicon der Seite, sonst Kategorie-Icon. Klick
    // navigiert wie auf die Zeile – der graue Rest der Zeile bleibt nur
    // bequemere Trefferflaeche. Alle Icons werden einheitlich auf 16x16 DIP
    // skaliert (Favicons sind je nach Seite 16, 32 oder nicht-quadratisch).
    let mut icon_delegate = SuggestionButton::new(item.url.clone(), item.kind);
    let icon = label_button_create(Some(&mut icon_delegate), Some(&CefString::from("")))?;
    icon.set_horizontal_alignment(HorizontalAlignment::CENTER);
    icon.set_focusable(0);
    icon.set_ink_drop_enabled(0);
    icon.set_tooltip_text(Some(&CefString::from(item.kind.label())));
    icon.set_accessible_name(Some(&CefString::from(item.kind.label())));
    icon.set_minimum_size(Some(&Size {
        width: 20,
        height: 20,
    }));
    icon.set_maximum_size(Some(&Size {
        width: 20,
        height: 20,
    }));
    let mut icon_view = View::from(&icon);
    icon_view.set_background_color(theme::palette().surface);
    if let Some(mut image) = suggestion_icon(item) {
        icon.set_image(ButtonState::NORMAL, Some(&mut image));
    }
    panel.add_child_view(Some(&mut icon_view));

    // Textspalte (Titel + Untertitel) nimmt den restlichen Zeilenplatz ein.
    let text = themed_panel(PanelKind::Surface)?;
    text.set_to_box_layout(Some(&BoxLayoutSettings {
        horizontal: 0,
        between_child_spacing: 0,
        inside_border_insets: Insets {
            top: 0,
            left: 0,
            bottom: 0,
            right: 0,
        },
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    }))?;
    let mut text_view = View::from(&text);
    text_view.set_background_color(theme::palette().surface);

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
    let mut title_view = View::from(&title);
    title_view.set_background_color(theme::palette().surface);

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
    let mut subtitle_view = View::from(&subtitle);
    subtitle_view.set_background_color(theme::palette().surface);
    text.add_child_view(Some(&mut title_view));
    text.add_child_view(Some(&mut subtitle_view));
    panel.add_child_view(Some(&mut text_view));
    layout.set_flex_for_view(Some(&mut text_view), 1);

    // Rechter Rand: Verlaufseinträge lassen sich direkt wieder löschen,
    // ohne die Verlaufsseite zu öffnen.
    let mut background = vec![
        View::from(&panel),
        icon_view,
        text_view,
        title_view,
        subtitle_view,
    ];
    if item.kind == Kind::History {
        let mut remove_delegate = RemoveButton::new(item.url.clone());
        let remove = label_button_create(Some(&mut remove_delegate), Some(&CefString::from("")))?;
        remove.set_horizontal_alignment(HorizontalAlignment::CENTER);
        remove.set_focusable(0);
        remove.set_ink_drop_enabled(0);
        remove.set_tooltip_text(Some(&CefString::from("Aus Verlauf entfernen")));
        remove.set_accessible_name(Some(&CefString::from("Aus Verlauf entfernen")));
        remove.set_minimum_size(Some(&Size {
            width: 20,
            height: 20,
        }));
        remove.set_maximum_size(Some(&Size {
            width: 20,
            height: 20,
        }));
        let mut remove_view = View::from(&remove);
        remove_view.set_background_color(theme::palette().surface);
        if let Some(mut image) =
            scaled_png_image(crate::shared::icons::close(), SUGGESTION_ICON_DIP)
        {
            remove.set_image(ButtonState::NORMAL, Some(&mut image));
        }
        panel.add_child_view(Some(&mut remove_view));
        background.push(remove_view);
    }
    Some(RowViews { panel, background })
}

const SUGGESTION_ICON_DIP: f32 = 16.0;

/// Groesste Pixel-Kantenlaenge aus dem PNG-IHDR-Header (24 Byte reichen aus).
fn png_max_dimension(bytes: &[u8]) -> Option<u32> {
    if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (w > 0 && h > 0).then_some(w.max(h))
}

fn icon_scale_for_dip(bytes: &[u8], target_dip: f32) -> f32 {
    png_max_dimension(bytes)
        .map(|px| px as f32 / target_dip)
        .unwrap_or(1.0)
}

fn scaled_png_image(bytes: &[u8], target_dip: f32) -> Option<Image> {
    let image = image_create()?;
    let scale = icon_scale_for_dip(bytes, target_dip);
    (image.add_png(scale, Some(bytes)) != 0).then_some(image)
}

/// Favicon der Seite aus dem Icon-Cache; fehlt es, das Kategorie-Icon.
fn suggestion_icon(item: &Suggestion) -> Option<Image> {
    if let Some(icon) = super::tabs::cached_icon(&item.url)
        && let Some(bytes) = png_bytes(&icon)
        && let Some(image) = scaled_png_image(&bytes, SUGGESTION_ICON_DIP)
    {
        return Some(image);
    }
    let kind_icon = match item.kind {
        Kind::History => crate::shared::icons::clock(),
        Kind::Bookmark => crate::shared::icons::bookmark_outline(),
        Kind::Tab(_) => crate::shared::icons::tabs(),
        Kind::Search => crate::shared::icons::search(),
        Kind::Url => crate::shared::icons::globe(),
    };
    scaled_png_image(kind_icon, SUGGESTION_ICON_DIP)
}

/// `data:image/png;base64,…` aus dem Icon-Cache zu rohen PNG-Bytes.
fn png_bytes(data: &str) -> Option<Vec<u8>> {
    let payload = data.strip_prefix("data:image/png;base64,")?;
    crate::shared::adblock_resources::decode_base64(payload)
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

wrap_button_delegate! {
    struct RemoveButton { url: String, }
    impl ViewDelegate {
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view {
                view.set_background_color(theme::palette().surface);
            }
        }
    }
    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {
            // Loeschen + Neuaufbau der Liste erst nach dem C++-Button-Stack
            // ausfuehren (Muster wie BookmarkActionTask), damit kein View
            // waehrend seines eigenen Callback-Frames abgebaut wird.
            let mut task = RemoveHistoryTask::new(self.url.clone());
            if post_task(ThreadId::UI, Some(&mut task)) == 0 {
                remove_from_history(&self.url);
            }
        }
    }
}

wrap_task! {
    struct RemoveHistoryTask {
        url: String,
    }
    impl Task {
        fn execute(&self) {
            remove_from_history(&self.url);
        }
    }
}

/// Eintrag aus dem Klartext-Verlauf entfernen und die offene Vorschlags-
/// liste direkt neu aufbauen, damit die Zeile sofort verschwindet.
fn remove_from_history(url: &str) {
    let mut history = load_history();
    if !history.iter().any(|visit| visit.url == url) {
        return;
    }
    history.retain(|visit| visit.url != url);
    if let Err(error) = save_history(&history) {
        eprintln!("Verlauf: {error}");
        return;
    }
    // Aktuellen Suchtext aus dem Adressfeld übernehmen, damit die Liste
    // ohne Flackern neu befüllt wird; ist das Feld schon weg, schließt
    // das Ausblenden ohnehin.
    let text = super::address().map(|field| CefString::from(&field.text()).to_string());
    if let Some(text) = text {
        show_for_text(&text);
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
                Some((ui.tabs.get(index)?.view.window()?, index))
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

/// Stellt nach einem Theme-Wechsel das Auswahl-Highlight wieder her, das die
/// einzelnen on_theme_changed-Callbacks zunaechst auf `surface` setzen.
fn refresh_selection_colors() {
    UI.with_borrow(|ui| {
        if let Some(ui) = ui {
            ui.omnibox.refresh_selection();
        }
    });
}

wrap_task! {
    struct OmniboxSelectionRefreshTask {
        window_id: i32,
    }
    impl Task {
        fn execute(&self) {
            super::in_window(self.window_id, refresh_selection_colors);
        }
    }
}

/// Plant das Wiederherstellen der Auswahlmarkierung als UI-Task, damit es NACH
/// `apply_theme` und dem danach laufenden `window.theme_changed()` greift.
pub(super) fn schedule_refresh_selection_colors(window_id: i32) {
    let mut task = OmniboxSelectionRefreshTask::new(window_id);
    post_task(ThreadId::UI, Some(&mut task));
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
    use super::{
        Kind, icon_scale_for_dip, png_bytes, png_max_dimension, pretty_url, score, suggest,
    };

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

    #[test]
    fn ohne_vorschlaege_kein_eintrag_ohne_urltreffer() {
        // "zzz" trifft weder Titel noch URL der eingebauten Kandidaten.
        let items = suggest("zzz-nichts-treffendes-12345");
        assert!(items.len() <= 2);
    }

    #[test]
    fn datenurl_zu_png_bytes() {
        // "iVBORw0KGgo=" ist die PNG-Magic als base64.
        let data = "data:image/png;base64,iVBORw0KGgo=";
        let bytes = png_bytes(data).expect("base64 wird dekodiert");
        assert_eq!(bytes, vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
        assert!(png_bytes("data:text/html;base64,PGI+").is_none());
        assert!(png_bytes("keine-daten-url").is_none());
        assert!(png_bytes("data:image/png;base64,!!!").is_none());
    }

    #[test]
    fn skaliert_icons_einheitlich_auf_ziel_dip() {
        // Echtes 40x40-Line-Icon -> 2.5x bei 16 DIP Zielgroesse.
        let clock = crate::shared::icons::clock();
        assert_eq!(png_max_dimension(clock), Some(40));
        assert_eq!(icon_scale_for_dip(clock, 16.0), 2.5);

        let mut hdr = Vec::new();
        hdr.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        hdr.extend_from_slice(&13u32.to_be_bytes());
        hdr.extend_from_slice(b"IHDR");
        hdr.extend_from_slice(&16u32.to_be_bytes());
        hdr.extend_from_slice(&16u32.to_be_bytes());
        hdr.resize(33, 0);
        assert_eq!(png_max_dimension(&hdr), Some(16));
        assert_eq!(icon_scale_for_dip(&hdr, 16.0), 1.0);

        // Nicht-quadratisches Favicon 32x12: laengste Seite bestimmt die Skala.
        hdr[16..20].copy_from_slice(&32u32.to_be_bytes());
        hdr[20..24].copy_from_slice(&12u32.to_be_bytes());
        assert_eq!(png_max_dimension(&hdr), Some(32));
        assert_eq!(icon_scale_for_dip(&hdr, 16.0), 2.0);

        assert!(png_max_dimension(b"nicht png mit genug laenge 123456").is_none());
        assert!(png_max_dimension(&hdr[..20]).is_none());
        hdr[16..24].fill(0);
        assert!(png_max_dimension(&hdr).is_none());
    }
}
