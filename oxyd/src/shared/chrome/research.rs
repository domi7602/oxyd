//! Collect a selection through CEF's in-process DevTools connection. No
//! remote debugging port or CLI daemon is needed on the desktop.
use super::{UI, for_browser, pages, recovery, tab_position};
use cef::*;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeMap;

#[path = "../../../../evidence.rs"]
mod evidence;

const SAVE_SOURCE: i32 = 26500; // MENU_ID_USER_FIRST

thread_local! {
    static PENDING: RefCell<BTreeMap<i32, (i32, Registration)>> = const { RefCell::new(BTreeMap::new()) };
}

pub(crate) fn forget(id: i32) {
    PENDING.with_borrow_mut(|pending| pending.remove(&id));
}

fn selection(
    browser: &Browser,
    frame: &Frame,
    params: &ContextMenuParams,
) -> Option<(String, String)> {
    if !pages::persistent() || frame.is_main() == 0 || params.is_editable() != 0 {
        return None;
    }
    let url = CefString::from(&frame.url()).to_string();
    let quote = CefString::from(&params.selection_text()).to_string();
    if !recovery::safe(&url) || quote.trim().is_empty() || quote.len() > 32768 {
        return None;
    }
    let id = browser.identifier();
    for_browser(id, || tab_position(id))?;
    Some((url, quote))
}

wrap_context_menu_handler! {
    pub struct ResearchMenu;
    impl ContextMenuHandler {
        fn on_before_context_menu(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>, model: Option<&mut MenuModel>) {
            if let (Some(browser), Some(frame), Some(params), Some(model)) = (browser, frame, params, model)
                && selection(browser, frame, params).is_some() {
                model.add_separator();
                model.add_item(SAVE_SOURCE, Some(&CefString::from("Als Quelle speichern")));
            }
        }

        fn on_context_menu_command(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>, command: i32, _flags: EventFlags) -> i32 {
            if command != SAVE_SOURCE { return 0; }
            if let (Some(browser), Some(frame), Some(params)) = (browser, frame, params)
                && let Some((url, quote)) = selection(browser, frame, params)
                && capture(browser, url, quote).is_none() {
                show(browser.identifier(), "Quelle konnte nicht gelesen werden.".into());
            }
            1
        }
    }
}

fn capture(browser: &Browser, url: String, quote: String) -> Option<()> {
    let id = browser.identifier();
    let host = browser.host()?;
    let expression = evidence::expression(&quote, None);
    let mut params = dictionary_value_create()?;
    params.set_string(
        Some(&CefString::from("expression")),
        Some(&CefString::from(expression.as_str())),
    );
    params.set_bool(Some(&CefString::from("returnByValue")), 1);
    let mut observer = SourceResult::new(url, quote);
    let registration = host.add_dev_tools_message_observer(Some(&mut observer))?;
    let message = host.execute_dev_tools_method(
        0,
        Some(&CefString::from("Runtime.evaluate")),
        Some(&mut params),
    );
    if message <= 0 {
        return None;
    }
    PENDING.with_borrow_mut(|pending| pending.insert(id, (message, registration)));
    Some(())
}

fn store(result: &[u8], url: &str, quote: &str) -> Result<(), String> {
    let mut message: Value = serde_json::from_slice(result).map_err(|e| e.to_string())?;
    let value = message["result"]["value"].take();
    let source =
        evidence::finish(value).map_err(|e| e.splitn(3, ": ").last().unwrap_or(&e).to_owned())?;
    if source["url"] != url
        || !source["quote"]
            .as_str()
            .is_some_and(|text| text.split_whitespace().eq(quote.split_whitespace()))
    {
        return Err("Die Seite oder die Auswahl hat sich geändert.".into());
    }
    pages::save_source(source).map_err(|e| format!("Speichern fehlgeschlagen: {e}"))
}

wrap_dev_tools_message_observer! {
    struct SourceResult { url: String, quote: String, }
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, browser: Option<&mut Browser>, message: i32, success: i32, result: Option<&[u8]>) {
            let Some(browser) = browser else { return };
            let id = browser.identifier();
            if !PENDING.with_borrow(|p| p.get(&id).is_some_and(|(m, _)| *m == message)) {
                return;
            }
            let current = browser.main_frame().map(|f| CefString::from(&f.url()).to_string());
            let text = if let Some(result) = result && success != 0 && current.as_ref() == Some(&self.url) {
                match store(result, &self.url, &self.quote) {
                    Ok(()) => "Quelle gespeichert.".to_owned(),
                    Err(error) => error,
                }
            } else {
                "Seite nicht mehr verfügbar.".into()
            };
            forget(id);
            show(id, text);
        }
    }
}

fn show(id: i32, text: String) {
    post_task(ThreadId::UI, Some(&mut ShowSources::new(id, text)));
}

wrap_task! {
    struct ShowSources { id: i32, text: String, }
    impl Task {
        fn execute(&self) {
            for_browser(self.id, || {
                if UI.with_borrow(|ui| ui.is_none()) { return; }
                pages::notice(self.text.clone());
                pages::open("research");
            });
        }
    }
}
