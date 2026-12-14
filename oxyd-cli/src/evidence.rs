use super::{Cdp, js_str, pick_target, take_flag, take_opt};
use serde_json::Value;

pub(super) fn run(mut args: Vec<String>, port: u16, page: Option<String>) -> Result<(), String> {
    let quote = take_opt(&mut args, "--text")?
        .ok_or("Nutzung: evidence --text <zitat> [--json]".to_string())?;
    if quote.trim().is_empty() {
        return Err("evidence: --text darf nicht leer sein".into());
    }
    let json_mode = take_flag(&mut args, "--json");
    if !args.is_empty() {
        return Err("Nutzung: evidence --text <zitat> [--json]".into());
    }

    let target = pick_target(port, page.as_deref())?;
    let mut cdp = Cdp::connect(&target)?;
    let expression = r#"(() => {
        const quote = __OXYD_EVIDENCE_QUOTE__;
        const root = document.querySelector('main,[role=main],article') || document.body;
        if (!root) return {error: 'no_content'};

        const text = root.innerText || '';
        const first = text.indexOf(quote);
        if (first < 0) return {error: 'not_found'};

        let matches = 0;
        let offset = 0;
        while ((offset = text.indexOf(quote, offset)) >= 0) {
            matches += 1;
            offset += quote.length;
        }
        if (matches !== 1) return {error: 'ambiguous', matches};

        const headings = Array.from(root.querySelectorAll('h1,h2,h3,h4,h5,h6'))
            .filter(heading => heading.getClientRects().length)
            .map(heading => {
                const title = heading.innerText.trim();
                return {title, index: title ? text.lastIndexOf(title, first) : -1};
            })
            .filter(heading => heading.index >= 0)
            .sort((a, b) => a.index - b.index);
        const section = headings.length ? headings[headings.length - 1].title : null;
        const compact = value => value.replace(/\s+/g, ' ').trim();
        const context = compact(text.slice(
            Math.max(0, first - 160),
            Math.min(text.length, first + quote.length + 160)
        ));

        return {
            schema: 'oxyd.evidence.v1',
            url: location.href,
            title: document.title,
            retrieved_at: new Date().toISOString(),
            lang: document.documentElement.lang || null,
            section,
            quote,
            context
        };
    })()"#
        .replace("__OXYD_EVIDENCE_QUOTE__", &js_str(&quote));

    let result = cdp.eval(&expression)?;
    match result.get("error").and_then(Value::as_str) {
        Some("no_content") => {
            return Err("evidence: no_content: kein sichtbarer Seiteninhalt".into());
        }
        Some("not_found") => {
            return Err(
                "evidence: not_found: Zitat im sichtbaren Hauptinhalt nicht gefunden".into(),
            );
        }
        Some("ambiguous") => {
            let matches = result.get("matches").and_then(Value::as_u64).unwrap_or(0);
            return Err(format!(
                "evidence: ambiguous: Zitat ist mehrdeutig ({matches} Treffer); längeren Text wählen"
            ));
        }
        Some(other) => return Err(format!("evidence: unbekannter Fehler: {other}")),
        None => {}
    }

    let object = result
        .as_object()
        .ok_or("evidence: kein Objekt zurückgekommen")?;
    if json_mode {
        println!("{result}");
        return Ok(());
    }

    println!(
        "{}",
        object.get("quote").and_then(Value::as_str).unwrap_or("")
    );
    eprintln!(
        "Quelle: {} -- {}",
        object.get("title").and_then(Value::as_str).unwrap_or(""),
        object.get("url").and_then(Value::as_str).unwrap_or("")
    );
    eprintln!(
        "Abschnitt: {}",
        object
            .get("section")
            .and_then(Value::as_str)
            .unwrap_or("(keine Überschrift)")
    );
    eprintln!(
        "Abgerufen: {}",
        object
            .get("retrieved_at")
            .and_then(Value::as_str)
            .unwrap_or("")
    );
    Ok(())
}
