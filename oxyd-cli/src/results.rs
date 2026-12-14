use super::{Cdp, pick_target, take_flag, take_opt};
use serde_json::Value;

pub(super) fn run(mut args: Vec<String>, port: u16, page: Option<String>) -> Result<(), String> {
    let max_results = take_opt(&mut args, "--max-results")?
        .unwrap_or_else(|| "20".into())
        .parse::<usize>()
        .map_err(|_| "results: invalid_argument: --max-results muss eine Zahl sein".to_string())?;
    if !(1..=100).contains(&max_results) {
        return Err(
            "results: invalid_argument: --max-results muss zwischen 1 und 100 liegen".into(),
        );
    }
    let _ = take_flag(&mut args, "--json");
    if !args.is_empty() {
        return Err("Nutzung: results [--max-results N] [--json]".into());
    }

    let target = pick_target(port, page.as_deref())?;
    let mut cdp = Cdp::connect(&target)?;
    let expression = r#"(() => {
        const maxResults = __OXYD_RESULTS_LIMIT__;
        const root = document.querySelector('main')
            || document.querySelector('[role=main]')
            || document.querySelector('article')
            || document.body;
        if (!root) return {error: 'no_content'};

        const compact = value => (value || '').replace(/\s+/g, ' ').trim();
        const current = new URL(location.href);
        const query = current.searchParams.get('q') || current.searchParams.get('query');
        const host = current.hostname.toLowerCase();
        const engine = host.includes('duckduckgo') ? 'duckduckgo'
            : host.includes('google.') ? 'google'
            : 'unknown';
        const seen = new Set();
        const items = [];

        for (const link of root.querySelectorAll('a[href]')) {
            if (!link.checkVisibility({opacityProperty: true, visibilityProperty: true})) continue;
            if (link.closest('nav,header,footer')) continue;
            let url;
            try {
                url = new URL(link.getAttribute('href'), location.href);
            } catch {
                continue;
            }
            if (!['http:', 'https:'].includes(url.protocol) || seen.has(url.href)) continue;

            const heading = link.querySelector('h1,h2,h3,h4,h5,h6');
            const title = compact(heading ? heading.innerText : (link.innerText || link.getAttribute('aria-label')));
            if (!title) continue;
            seen.add(url.href);

            const container = link.closest('article,li,[data-testid="result"],.result,.MjjYud')
                || link.parentElement;
            const snippetNode = container && container.querySelector(
                '[data-testid="result_snippet"],.result__snippet,.VwiC3b,.aCOpRe'
            );
            let snippet = snippetNode ? snippetNode.innerText : (container ? container.innerText : '');
            snippet = compact(snippet).replace(title, '').trim().slice(0, 500);
            items.push({rank: items.length + 1, title, url: url.href, snippet});
            if (items.length >= maxResults) break;
        }

        return {
            schema: 'oxyd.results.v1',
            url: location.href,
            title: document.title,
            retrieved_at: new Date().toISOString(),
            query,
            engine,
            results: items
        };
    })()"#
    .replace("__OXYD_RESULTS_LIMIT__", &max_results.to_string());

    let result = cdp.eval(&expression)?;
    match result.get("error").and_then(Value::as_str) {
        Some("no_content") => {
            return Err("results: no_content: kein sichtbarer Seiteninhalt".into());
        }
        Some(other) => return Err(format!("results: error: unbekannter Fehler: {other}")),
        None => {}
    }
    println!("{result}");
    Ok(())
}
