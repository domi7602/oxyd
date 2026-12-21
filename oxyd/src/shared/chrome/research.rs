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
const RELOAD_PAGE: i32 = 26501;
const COPY_PAGE_URL: i32 = 26502;
const INSPECT_ELEMENT: i32 = 26503;
const MEDIA_PLAY_PAUSE: i32 = 26510;
const MEDIA_MUTE: i32 = 26511;
const MEDIA_LOOP: i32 = 26512;
const MEDIA_PIP: i32 = 26513;
const MEDIA_FULLSCREEN: i32 = 26514;
const MEDIA_COPY_SRC: i32 = 26515;
const MEDIA_COPY_TIME_URL: i32 = 26516;

fn is_video_context(frame: &Frame, params: &ContextMenuParams) -> bool {
    if params.media_type() == ContextMenuMediaType::VIDEO {
        return true;
    }
    let url = CefString::from(&frame.url()).to_string();
    let lower = url.to_ascii_lowercase();
    // Bei Plattformen wie YouTube liegt ein Overlay ueber dem <video>-Element,
    // sodass CEF nicht immer media_type == VIDEO meldet.
    lower.contains("youtube.com/watch")
        || lower.contains("youtube.com/shorts/")
        || lower.contains("youtube.com/live/")
        || lower.contains("twitch.tv/")
        || lower.contains("vimeo.com/")
}

fn run_video_js(frame: &Frame, body: &str) {
    let script = format!(
        "(function(){{const vs=[...document.querySelectorAll('video')];const v=vs.find(e=>!e.paused&&e.readyState>0)||vs.find(e=>e.offsetWidth>100&&e.offsetHeight>80)||vs[0];if(!v)return;{body}}})()"
    );
    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
}

fn copy_text(frame: &Frame, text: &str) {
    let quoted = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned());
    let script = format!(
        "(async()=>{{const t={quoted};try{{await navigator.clipboard.writeText(t)}}catch{{const f=document.createElement('textarea');f.value=t;f.style.position='fixed';f.style.opacity='0';document.body.append(f);f.select();document.execCommand('copy');f.remove();}}}})()"
    );
    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
}

thread_local! {
    static PENDING: RefCell<BTreeMap<i32, (i32, Registration)>> = const { RefCell::new(BTreeMap::new()) };
    static LOOP_STATE: RefCell<BTreeMap<i32, (String, bool)>> = const { RefCell::new(BTreeMap::new()) };
}

fn forget_pending(id: i32) {
    PENDING.with_borrow_mut(|pending| pending.remove(&id));
}

pub(crate) fn forget(id: i32) {
    forget_pending(id);
    LOOP_STATE.with_borrow_mut(|loops| loops.remove(&id));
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
            let (Some(browser), Some(frame), Some(params), Some(model)) = (browser, frame, params, model) else {
                return;
            };
            let video = is_video_context(frame, params);
            if video {
                let src = CefString::from(&params.source_url()).to_string();
                let state = params.media_state_flags().as_ref().0;
                // CEF media_state_flags: 1=ERROR, 2=PAUSED, 4=MUTED, 8=LOOP
                let paused = (state & 2) != 0;
                let muted = (state & 4) != 0
                    || browser.host().is_some_and(|h| h.is_audio_muted() != 0);
                let url = CefString::from(&frame.url()).to_string();
                let looping = LOOP_STATE
                    .with_borrow(|loops| {
                        loops
                            .get(&browser.identifier())
                            .filter(|(saved_url, _)| *saved_url == url)
                            .map(|(_, active)| *active)
                    })
                    .unwrap_or((state & 8) != 0);
                model.add_separator();
                model.add_item(
                    MEDIA_PLAY_PAUSE,
                    Some(&CefString::from(if paused {
                        "Video abspielen"
                    } else {
                        "Wiedergabe / Pause"
                    })),
                );
                model.add_item(
                    MEDIA_MUTE,
                    Some(&CefString::from(if muted {
                        "Ton aktivieren"
                    } else {
                        "Stummschalten"
                    })),
                );
                model.add_check_item(MEDIA_LOOP, Some(&CefString::from("Endlosschleife")));
                model.set_checked(MEDIA_LOOP, looping as i32);
                model.add_item(MEDIA_PIP, Some(&CefString::from("Bild-im-Bild")));
                model.add_item(MEDIA_FULLSCREEN, Some(&CefString::from("Vollbild umschalten")));
                model.add_separator();
                model.add_item(
                    MEDIA_COPY_TIME_URL,
                    Some(&CefString::from("Video-URL an aktueller Stelle kopieren")),
                );
                if !src.is_empty() && !src.starts_with("blob:") {
                    model.add_item(MEDIA_COPY_SRC, Some(&CefString::from("Videoadresse kopieren")));
                }
            }
            if params.is_editable() == 0 {
                model.add_separator();
                model.add_item(RELOAD_PAGE, Some(&CefString::from("Neu laden")));
                model.add_item(COPY_PAGE_URL, Some(&CefString::from("Seitenadresse kopieren")));
                model.add_item(INSPECT_ELEMENT, Some(&CefString::from("Element untersuchen")));
            }
            if selection(browser, frame, params).is_some() {
                model.add_separator();
                model.add_item(SAVE_SOURCE, Some(&CefString::from("Als Quelle speichern")));
            }
        }

        fn on_context_menu_command(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>, command: i32, _flags: EventFlags) -> i32 {
            let (Some(browser), Some(frame), Some(params)) = (browser, frame, params) else {
                return 0;
            };
            match command {
                SAVE_SOURCE => {
                    if let Some((url, quote)) = selection(browser, frame, params)
                        && capture(browser, url, quote).is_none()
                    {
                        show(browser.identifier(), "Quelle konnte nicht gelesen werden.".into());
                    }
                    1
                }
                RELOAD_PAGE => {
                    browser.reload();
                    1
                }
                COPY_PAGE_URL => {
                    let url = CefString::from(&frame.url()).to_string();
                    copy_text(frame, &url);
                    1
                }
                INSPECT_ELEMENT => {
                    if let Some(host) = browser.host() {
                        let window_info = WindowInfo {
                            window_name: CefString::from("DevTools"),
                            runtime_style: RuntimeStyle::ALLOY,
                            ..Default::default()
                        };
                        let settings = BrowserSettings::default();
                        let point = Point {
                            x: params.xcoord(),
                            y: params.ycoord(),
                        };
                        host.show_dev_tools(Some(&window_info), None, Some(&settings), Some(&point));
                    }
                    1
                }
                MEDIA_PLAY_PAUSE => {
                    run_video_js(frame, "if(v.paused){v.play().catch(()=>{})}else{v.pause()}");
                    1
                }
                MEDIA_MUTE => {
                    if let Some(host) = browser.host()
                        && host.is_audio_muted() != 0
                    {
                        host.set_audio_muted(0);
                        run_video_js(frame, "v.muted=false;");
                    } else {
                        run_video_js(frame, "v.muted=!v.muted;");
                    }
                    1
                }
                MEDIA_LOOP => {
                    let id = browser.identifier();
                    let url = CefString::from(&frame.url()).to_string();
                    let state = params.media_state_flags().as_ref().0;
                    let current = LOOP_STATE
                        .with_borrow(|loops| {
                            loops
                                .get(&id)
                                .filter(|(saved_url, _)| *saved_url == url)
                                .map(|(_, active)| *active)
                        })
                        .unwrap_or((state & 8) != 0);
                    let next = !current;
                    LOOP_STATE.with_borrow_mut(|loops| {
                        loops.insert(id, (url, next));
                    });
                    let js = format!("v.loop={next};");
                    run_video_js(frame, &js);
                    1
                }
                MEDIA_PIP => {
                    run_video_js(
                        frame,
                        "if(document.pictureInPictureElement){document.exitPictureInPicture().catch(()=>{})}else if(v.requestPictureInPicture){v.requestPictureInPicture().catch(()=>{})}",
                    );
                    1
                }
                MEDIA_FULLSCREEN => {
                    run_video_js(
                        frame,
                        "if(document.fullscreenElement){document.exitFullscreen().catch(()=>{})}else{const p=document.querySelector('.html5-video-player')||v;if(p.requestFullscreen)p.requestFullscreen().catch(()=>{})}",
                    );
                    1
                }
                MEDIA_COPY_SRC => {
                    let src = CefString::from(&params.source_url()).to_string();
                    if !src.is_empty() {
                        copy_text(frame, &src);
                    }
                    1
                }
                MEDIA_COPY_TIME_URL => {
                    let script = r#"(function(){const vs=[...document.querySelectorAll('video')];const v=vs.find(e=>!e.paused&&e.readyState>0)||vs.find(e=>e.offsetWidth>100&&e.offsetHeight>80)||vs[0];const u=new URL(location.href);if(v&&v.currentTime>0){u.searchParams.set('t',Math.floor(v.currentTime)+'s');}const t=u.toString();(async()=>{try{await navigator.clipboard.writeText(t)}catch{const f=document.createElement('textarea');f.value=t;f.style.position='fixed';f.style.opacity='0';document.body.append(f);f.select();document.execCommand('copy');f.remove();}})();})()"#;
                    frame.execute_java_script(Some(&CefString::from(script)), None, 0);
                    1
                }
                _ => 0,
            }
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
            forget_pending(id);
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
