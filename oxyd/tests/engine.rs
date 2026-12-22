use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use std::path::PathBuf;

fn engine(rules: &str) -> Engine {
    let mut set = FilterSet::new(false);
    set.add_filter_list(rules.to_string(), ParseOptions::default());
    Engine::new_with_filter_set(set)
}

fn blocked(e: &Engine, url: &str, source: &str, kind: &str) -> bool {
    let request = Request::new(url, source, kind, "get").unwrap();
    e.check_network_request(&request).should_block()
}

const PAGE: &str = "http://127.0.0.1:19311/page.html";
const AD: &str = "http://127.0.0.1:19311/ad-banner.png";

#[test]
fn finds_a_working_rule_for_local_ads() {
    assert!(blocked(&engine("/ad-banner.png"), AD, PAGE, "image"));
    assert!(blocked(&engine("ad-banner"), AD, PAGE, "image"));
}

#[test]
fn cosmetic_rule_is_reported() {
    let e = engine("127.0.0.1##.ad-slot");
    let resources = e.url_cosmetic_resources(PAGE);
    assert!(resources.hide_selectors.contains(".ad-slot"));
}

#[test]
fn easylist_style_rules_work_offline() {
    let e = engine("||doubleclick.net^");
    assert!(blocked(
        &e,
        "https://ad.doubleclick.net/x.gif",
        "https://example.com/",
        "image"
    ));
    assert!(!blocked(
        &e,
        "https://example.com/x.gif",
        "https://example.com/",
        "image"
    ));
}

/// The lists Oxyd actually ships and updates.
#[test]
fn shipped_lists_block_known_trackers() {
    let dir = std::env::var_os("OXYD_TEST_FILTERS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_default()
                .join("Oxyd")
                .join("filters")
        });
    let lists = std::fs::read_dir(&dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "txt"))
                .filter(|p| p.file_name().is_none_or(|name| name != "allow.txt"))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if lists.len() < 2 {
        eprintln!("uebersprungen: keine Filterlisten unter {}", dir.display());
        return;
    }
    // Genau wie im Browser: Grundliste plus die Dateien aus dem Verzeichnis.
    let mut set = FilterSet::new(false);
    let bootstrap =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/bootstrap-filters.txt");
    set.add_filter_list(
        std::fs::read_to_string(bootstrap).unwrap(),
        ParseOptions::default(),
    );
    for list in lists {
        set.add_filter_list(
            std::fs::read_to_string(&list).unwrap(),
            ParseOptions::default(),
        );
    }
    let e = Engine::new_with_filter_set(set);
    // Neutraler Ausgangspunkt: EasyList hat bewusst site-spezifische Ausnahmen
    // (z. B. erlaubt sie gpt.js fuer spiegel.de), die hier nicht greifen sollen.
    let source = "https://example.com/";
    let mut missed = Vec::new();
    for (url, kind) in [
        (
            "https://securepubads.g.doubleclick.net/tag/js/gpt.js",
            "script",
        ),
        (
            "https://www.googletagmanager.com/gtm.js?id=GTM-XYZ",
            "script",
        ),
        ("https://criteo.com/dis/dis.aspx?rtb=1", "xmlhttprequest"),
        ("https://static.criteo.net/js/ld/publishertag.js", "script"),
        ("https://www.google-analytics.com/analytics.js", "script"),
        ("https://ads.pubmatic.com/AdServer/js/showad.js", "script"),
        ("https://cdn.taboola.com/libtrc/unip/1/tfa.js", "script"),
    ] {
        if !blocked(&e, url, source, kind) {
            missed.push(url);
        }
    }
    assert!(missed.is_empty(), "nicht blockiert: {missed:?}");
    for url in [
        "https://example.com/static/app.js",
        "https://upload.wikimedia.org/wikipedia/commons/a/a9/Example.jpg",
    ] {
        assert!(
            !blocked(&e, url, source, "script"),
            "faelschlich blockiert: {url}"
        );
    }
}
