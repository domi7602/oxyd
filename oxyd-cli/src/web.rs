use super::{Cdp, click, insert, pick_target, take_flag, take_opt};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn controls(cdp: &mut Cdp, role: Option<&str>, name: Option<&str>) -> Result<Vec<Value>, String> {
    let tree = cdp.request("Accessibility.getFullAXTree", json!({}))?;
    let mut items = vec![];
    for node in tree["nodes"].as_array().ok_or("Kein Accessibility Tree")? {
        if node["ignored"] == true || !node["backendDOMNodeId"].is_number() {
            continue;
        }
        let r = node["role"]["value"].as_str().unwrap_or("");
        let n = node["name"]["value"].as_str().unwrap_or("");
        if let Some(expected) = role {
            if r != expected {
                continue;
            }
        } else if !matches!(
            r,
            "button"
                | "textbox"
                | "searchbox"
                | "link"
                | "combobox"
                | "checkbox"
                | "radio"
                | "option"
                | "menuitem"
                | "tab"
                | "switch"
                | "slider"
                | "listbox"
                | "treeitem"
                | "row"
                | "heading"
        ) {
            continue;
        }
        if name.is_some_and(|s| s != n) {
            continue;
        }
        let mut item = json!({"role":r,"name":n,"node":node["backendDOMNodeId"]});
        if let Some(props) = node["properties"].as_array() {
            for p in props {
                if let Some(key @ ("disabled" | "checked" | "selected" | "expanded" | "readonly")) =
                    p["name"].as_str()
                {
                    item[key] = p["value"]["value"].clone();
                }
            }
        }
        items.push(item);
    }
    Ok(items)
}

const PROBE: &str = r#"function(action) {
    const el=this;
    if (!el.isConnected || !el.checkVisibility({opacityProperty:true,visibilityProperty:true}))
        return 'nicht sichtbar';
    if (action==='wait') return true;
    if (el.matches(':disabled') || el.closest('[aria-disabled=true],[inert]')) return 'deaktiviert';
    el.scrollIntoView({block:'center',inline:'nearest',behavior:'instant'});
    const r=el.getBoundingClientRect();
    const x=(Math.max(0,r.left)+Math.min(innerWidth,r.right))/2;
    const y=(Math.max(0,r.top)+Math.min(innerHeight,r.bottom))/2;
    const root=el.getRootNode();
    const hit=root.elementFromPoint(x,y);
    if (!hit || !el.contains(hit)) return 'verdeckt';
    if (action==='click') return {x,y};
    if (!el.matches('textarea,input:is([type=text],[type=search],[type=email],[type=url],[type=tel],[type=password],:not([type]))') && !el.isContentEditable)
        return 'kein Textfeld';
    if (el.readOnly || el.getAttribute('aria-readonly')==='true') return 'schreibgeschützt';
    el.focus();
    if (root.activeElement!==el) return 'kein Fokus';
    if (el.isContentEditable) getSelection().selectAllChildren(el);
    else el.select();
    return root.activeElement===el || 'Fokus verloren';
}"#;

fn transient_cdp_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    [
        "could not find node with given id",
        "cannot find context with specified id",
        "execution context was destroyed",
        "inspected target navigated or closed",
        "no frame for given id",
        "target closed",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn probe(
    cdp: &mut Cdp,
    cmd: &str,
    selector: Option<&str>,
    role: Option<&str>,
    name: Option<&str>,
) -> Result<Value, String> {
    let nodes = if let Some(css) = selector {
        let doc = cdp.request("DOM.getDocument", json!({"depth":0}))?;
        let ids = cdp.request(
            "DOM.querySelectorAll",
            json!({"nodeId":doc["root"]["nodeId"],"selector":css}),
        )?;
        ids["nodeIds"]
            .as_array()
            .ok_or("Keine Node-Liste")?
            .iter()
            .map(|id| json!({"nodeId":id}))
            .collect::<Vec<_>>()
    } else {
        controls(cdp, role, name)?
            .iter()
            .map(|v| json!({"backendNodeId":v["node"]}))
            .collect()
    };
    let node = match nodes.as_slice() {
        [] => return Ok(json!("nicht gefunden")),
        [node] => node,
        _ => return Err(format!("Mehrdeutig: {} Treffer", nodes.len())),
    };
    let obj = cdp.request("DOM.resolveNode", node.clone())?;
    let res = cdp.request(
        "Runtime.callFunctionOn",
        json!({
            "objectId":obj["object"]["objectId"],"functionDeclaration":PROBE,
            "arguments":[{"value":cmd}],"returnByValue":true
        }),
    )?;
    if res.get("exceptionDetails").is_some() {
        return Err(format!("Elementprüfung: {}", res["result"]["description"]));
    }
    Ok(res["result"]["value"].clone())
}

pub(super) fn run(
    cmd: &str,
    mut args: Vec<String>,
    port: u16,
    page: Option<String>,
) -> Result<(), String> {
    let target = pick_target(port, page.as_deref())?;
    let mut cdp = Cdp::connect(&target)?;
    if cmd == "extract" {
        let max = take_opt(&mut args, "--max-chars")?
            .unwrap_or_else(|| "20000".into())
            .parse::<u32>()
            .map_err(|_| "Ungültiges Textlimit")?;
        let json_mode = take_flag(&mut args, "--json");
        if !args.is_empty() {
            return Err("Nutzung: extract [--max-chars N] [--json]".into());
        }
        let mut result = cdp.eval(&format!(
            r#"(() => {{
            const root=document.querySelector('main,[role=main],article') || document.body;
            const text=root.innerText;
            const metaOf=(attr,key)=>{{
                const el=Array.from(document.querySelectorAll('meta'))
                    .find(m=>(m.getAttribute(attr)||'').toLowerCase()===key);
                if(!el) return null;
                const content=el.getAttribute('content');
                return content==null?null:content;
            }};
            const canon=document.querySelector('link[rel~="canonical"]');
            const links=Array.from(root.querySelectorAll('a[href]'))
                .filter(a=>a.getClientRects().length && /^https?:$/.test(a.protocol))
                .slice(0,100)
                .map(a=>({{name:a.innerText.trim()||a.getAttribute('aria-label'),url:a.href}}));
            const headings=Array.from(root.querySelectorAll('h1,h2,h3,h4,h5,h6'))
                .filter(h=>h.getClientRects().length)
                .slice(0,200)
                .map(h=>({{level:Number(h.tagName.slice(1)),text:h.innerText.trim()}}));
            return {{
                url:location.href,title:document.title,retrieved_at:new Date().toISOString(),
                lang:document.documentElement.lang||null,
                text:text.slice(0,{max}),truncated:text.length>{max},
                headings,links,
                meta:{{
                    description:metaOf('name','description'),author:metaOf('name','author'),
                    og_title:metaOf('property','og:title'),
                    og_description:metaOf('property','og:description'),
                    og_url:metaOf('property','og:url'),
                    published:metaOf('property','article:published_time'),
                    canonical:canon?canon.href:null
                }}
            }};
        }})()"#
        ))?;
        let obj = result
            .as_object_mut()
            .ok_or("Extrahierung: kein Objekt zurückgekommen")?;
        if json_mode {
            obj.insert("schema".into(), json!("oxyd.extract.v1"));
            println!("{result}");
        } else {
            let legacy: serde_json::Map<String, Value> =
                ["url", "title", "text", "truncated", "links"]
                    .iter()
                    .filter_map(|key| obj.remove(*key).map(|value| ((*key).to_string(), value)))
                    .collect();
            println!("{}", Value::Object(legacy));
        }
        return Ok(());
    }
    let role = take_opt(&mut args, "--role")?;
    let name = take_opt(&mut args, "--name")?;
    if cmd == "snapshot" {
        if !args.is_empty() {
            return Err("Nutzung: snapshot [--role R] [--name N]".into());
        }
        let mut items = controls(&mut cdp, role.as_deref(), name.as_deref())?;
        for item in &mut items {
            item.as_object_mut().unwrap().remove("node");
        }
        println!("{}", json!({"page":target["id"],"elements":items}));
        return Ok(());
    }
    let selector = take_opt(&mut args, "--selector")?;
    let timeout = take_opt(&mut args, "--timeout-ms")?
        .unwrap_or_else(|| "5000".into())
        .parse::<u32>()
        .map_err(|_| "Ungültiger Timeout")?;
    let enter = cmd == "fill" && take_flag(&mut args, "--enter");
    if cmd == "click" && selector.is_none() && role.is_none() && name.is_none() && args.len() == 2 {
        return click(
            &mut cdp,
            args[0].parse().map_err(|_| "x fehlt")?,
            args[1].parse().map_err(|_| "y fehlt")?,
        );
    }
    if selector.is_some() == role.is_some()
        || (selector.is_some() && name.is_some())
        || (cmd == "fill" && (args.len() != 1 || args[0].is_empty()))
        || (cmd != "fill" && !args.is_empty())
    {
        return Err(format!(
            "Nutzung: {cmd} (--selector CSS | --role R [--name N]) {}",
            if cmd == "fill" {
                "<text> [--enter]"
            } else {
                ""
            }
        ));
    }
    let deadline = Instant::now() + Duration::from_millis(timeout.into());
    loop {
        let result = match probe(
            &mut cdp,
            cmd,
            selector.as_deref(),
            role.as_deref(),
            name.as_deref(),
        ) {
            Ok(result) => result,
            Err(error) if transient_cdp_error(&error) => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(error);
                }
                std::thread::sleep(left.min(Duration::from_millis(150)));
                continue;
            }
            Err(error) => return Err(error),
        };
        if let Some(reason) = result.as_str() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(format!("{cmd}: Timeout ({timeout} ms): {reason}"));
            }
            std::thread::sleep(left.min(Duration::from_millis(150)));
            continue;
        }
        return match cmd {
            "click" => click(
                &mut cdp,
                result["x"].as_f64().ok_or("x fehlt")?,
                result["y"].as_f64().ok_or("y fehlt")?,
            ),
            "fill" if result == true => insert(&mut cdp, &args[0], enter),
            "wait" if result == true => Ok(()),
            _ => Err("Element nicht verfügbar".into()),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::transient_cdp_error;

    #[test]
    fn navigation_races_are_retryable() {
        assert!(transient_cdp_error(
            "CDP DOM.querySelectorAll: Could not find node with given id"
        ));
        assert!(transient_cdp_error(
            "CDP Runtime.callFunctionOn: Execution context was destroyed"
        ));
        assert!(!transient_cdp_error("Mehrdeutig: 2 Treffer"));
        assert!(!transient_cdp_error(
            "CDP DOM.querySelectorAll: Invalid selector"
        ));
    }
}
