use super::{Cdp, js_str, pick_target, take_flag, take_opt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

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
    let selector_js = selector
        .as_deref()
        .map(js_str)
        .unwrap_or_else(|| "null".into());
    let expression = r#"(async () => {
        const quote = __OXYD_EVIDENCE_QUOTE__;
        const selector = __OXYD_EVIDENCE_SELECTOR__;
        const headingSelector = 'h1,h2,h3,h4,h5,h6';

        function normalizeWithMap(value) {
            let text = '';
            const map = [];
            let pendingSpace = false;
            for (let i = 0; i < value.length; i += 1) {
                const char = value[i];
                if (/\s/.test(char)) {
                    if (text.length) pendingSpace = true;
                    continue;
                }
                if (pendingSpace) {
                    text += ' ';
                    map.push(i);
                    pendingSpace = false;
                }
                text += char;
                map.push(i);
            }
            return {text, map};
        }

        function visible(element) {
            return element && element.checkVisibility({
                opacityProperty: true,
                visibilityProperty: true
            });
        }

        function locateSection(root, text, normalizedQuote, originalQuote) {
            const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
                acceptNode(node) {
                    const parent = node.parentElement;
                    if (!visible(parent) || parent.closest('script,style,noscript,template')) {
                        return NodeFilter.FILTER_REJECT;
                    }
                    return NodeFilter.FILTER_ACCEPT;
                }
            });

            let raw = '';
            const segments = [];
            let node;
            while ((node = walker.nextNode())) {
                const value = node.nodeValue || '';
                const start = raw.length;
                raw += value;
                segments.push({node, start, end: raw.length});
            }

            const normalizedNodes = normalizeWithMap(raw);
            const at = normalizedNodes.text.indexOf(normalizedQuote);
            if (at >= 0) {
                const rawAt = normalizedNodes.map[at];
                const segment = segments.find(item => rawAt >= item.start && rawAt < item.end);
                if (segment) {
                    const ownHeading = segment.node.parentElement.closest(headingSelector);
                    if (ownHeading && root.contains(ownHeading)) {
                        return {
                            title: ownHeading.innerText.trim(),
                            level: Number(ownHeading.tagName.slice(1))
                        };
                    }
                    const headings = Array.from(root.querySelectorAll(headingSelector))
                        .filter(visible);
                    const preceding = headings.filter(heading =>
                        segment.node.compareDocumentPosition(heading) & Node.DOCUMENT_POSITION_PRECEDING
                    );
                    if (preceding.length) {
                        const heading = preceding[preceding.length - 1];
                        return {
                            title: heading.innerText.trim(),
                            level: Number(heading.tagName.slice(1))
                        };
                    }
                }
            }

            // Fallback fuer Quotes ueber Blockgrenzen: naechste sichtbare
            // Ueberschrift vor dem Treffer im gerenderten Text.
            const first = text.indexOf(originalQuote);
            const headings = Array.from(root.querySelectorAll(headingSelector))
                .filter(visible)
                .map(heading => {
                    const title = heading.innerText.trim();
                    return {heading, title, index: title ? text.lastIndexOf(title, first) : -1};
                })
                .filter(item => item.index >= 0)
                .sort((a, b) => a.index - b.index);
            if (!headings.length) return null;
            const heading = headings[headings.length - 1].heading;
            return {
                title: heading.innerText.trim(),
                level: Number(heading.tagName.slice(1))
            };
        }

        let root;
        if (selector) {
            root = document.querySelector(selector);
            if (!root) return {error: 'selector_not_found'};
        } else {
            root = document.querySelector('main')
                || document.querySelector('[role=main]')
                || document.querySelector('article')
                || document.body;
        }
        if (!visible(root)) return {error: 'no_content'};

        const text = root.innerText || '';
        const normalizedQuote = quote.replace(/\s+/g, ' ').trim();
        if (!normalizedQuote) return {error: 'empty_quote'};
        const normalized = normalizeWithMap(text);
        const first = normalized.text.indexOf(normalizedQuote);
        if (first < 0) return {error: 'not_found'};

        let matches = 0;
        let offset = 0;
        while ((offset = normalized.text.indexOf(normalizedQuote, offset)) >= 0) {
            matches += 1;
            offset += normalizedQuote.length;
        }
        if (matches !== 1) return {error: 'ambiguous', matches};

        const originalStart = normalized.map[first];
        const originalEnd = normalized.map[first + normalizedQuote.length - 1] + 1;
        const originalQuote = text.slice(originalStart, originalEnd);
        const section = locateSection(root, text, normalizedQuote, originalQuote);
        const compact = value => value.replace(/\s+/g, ' ').trim();
        const context = compact(text.slice(
            Math.max(0, originalStart - 160),
            Math.min(text.length, originalEnd + 160)
        ));

        return {
            schema: 'oxyd.evidence.v2',
            url: location.href,
            title: document.title,
            retrieved_at: new Date().toISOString(),
            lang: document.documentElement.lang || null,
            selector,
            section: section ? section.title : null,
            section_level: section ? section.level : null,
            quote: originalQuote,
            context,
            content_text: text,
            content_chars: Array.from(text).length,
            content_hash_algorithm: 'sha256'
        };
    })()"#
        .replace("__OXYD_EVIDENCE_QUOTE__", &js_str(&quote))
        .replace("__OXYD_EVIDENCE_SELECTOR__", &selector_js);

    let result = cdp.eval(&expression)?;
    match result.get("error").and_then(Value::as_str) {
        Some("selector_not_found") => {
            return Err("evidence: selector_not_found: Selektor nicht gefunden".into());
        }
        Some("no_content") => {
            return Err("evidence: no_content: kein sichtbarer Seiteninhalt".into());
        }
        Some("empty_quote") => {
            return Err("evidence: invalid_argument: Zitat ist leer".into());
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
        Some(other) => return Err(format!("evidence: error: unbekannter Fehler: {other}")),
        None => {}
    }

    let mut object = result
        .as_object()
        .cloned()
        .ok_or("evidence: error: kein Objekt zurückgekommen")?;
    let content = object
        .remove("content_text")
        .and_then(|value| value.as_str().map(str::to_owned))
        .ok_or("evidence: error: Quelltext fehlt")?;
    let content_sha256 = format!("{:x}", Sha256::digest(content.as_bytes()));
    object.insert("content_sha256".into(), json!(content_sha256));
    let result = Value::Object(object);

    if json_mode {
        println!("{result}");
        return Ok(());
    }

    println!(
        "{}",
        result.get("quote").and_then(Value::as_str).unwrap_or("")
    );
    eprintln!(
        "Quelle: {} -- {}",
        result.get("title").and_then(Value::as_str).unwrap_or(""),
        result.get("url").and_then(Value::as_str).unwrap_or("")
    );
    eprintln!(
        "Abschnitt: {}",
        result
            .get("section")
            .and_then(Value::as_str)
            .unwrap_or("(keine Überschrift)")
    );
    eprintln!(
        "Abgerufen: {}",
        result
            .get("retrieved_at")
            .and_then(Value::as_str)
            .unwrap_or("")
    );
    eprintln!("SHA-256: {content_sha256}");
    Ok(())
}
