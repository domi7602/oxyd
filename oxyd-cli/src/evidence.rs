use super::{Cdp, pick_target, take_flag, take_opt};

#[path = "../../evidence.rs"]
mod shared;

pub(super) fn run(mut args: Vec<String>, port: u16, page: Option<String>) -> Result<(), String> {
    let quote = take_opt(&mut args, "--text")?
        .ok_or("Nutzung: evidence --text <zitat> [--selector <css>] [--json]".to_string())?;
    if quote.trim().is_empty() {
        return Err("evidence: invalid_argument: --text darf nicht leer sein".into());
    }
    let selector = take_opt(&mut args, "--selector")?;
    let json_mode = take_flag(&mut args, "--json");
    if !args.is_empty() {
        return Err("Nutzung: evidence --text <zitat> [--selector <css>] [--json]".into());
    }

    let target = pick_target(port, page.as_deref())?;
    let mut cdp = Cdp::connect(&target)?;
    let expression = shared::expression(&quote, selector.as_deref());
    let result = shared::finish(cdp.eval(&expression)?)?;
    if json_mode {
        println!("{result}");
        return Ok(());
    }

    println!(
        "{}",
        result.get("quote").and_then(|v| v.as_str()).unwrap_or("")
    );
    eprintln!(
        "Quelle: {} -- {}",
        result["title"].as_str().unwrap_or(""),
        result["url"].as_str().unwrap_or("")
    );
    eprintln!(
        "Abschnitt: {}",
        result["section"].as_str().unwrap_or("(keine Überschrift)")
    );
    eprintln!(
        "Abgerufen: {}",
        result["retrieved_at"].as_str().unwrap_or("")
    );
    eprintln!(
        "SHA-256: {}",
        result["content_sha256"].as_str().unwrap_or("")
    );
    Ok(())
}
