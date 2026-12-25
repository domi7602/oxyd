"""Deterministischer End-to-End-Test fuer belegbare Recherche mit Oxyd.

Benoetigt die Release-CLI unter target/release und ein Browser-Bundle unter
target/bundle (oder OXYD_BUNDLE). Der Test startet pro Durchlauf einen eigenen
headless Browser und nutzt ausschliesslich lokale HTTP-Seiten.
"""
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from datetime import datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import argparse
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import threading
from pathlib import Path
from urllib.parse import parse_qs, urlsplit
from urllib.request import urlopen

from offline_env import BUNDLE, ROOT, cli, free_port, prepare_env
QUOTE = 'Ubuntu 22.04 und 24.04'
SECTION = 'Unterstützte Distributionen'

SEARCH_PAGE = """<!doctype html>
<html lang="de">
<head><meta charset="utf-8"><title>Lokale Suche</title></head>
<body>
<main>
  <h1>Suche</h1>
  <form action="/search" method="get">
    <label for="q">Suche</label>
    <input id="q" name="q" type="search">
    <button type="submit">Suchen</button>
  </form>
  <section id="results">
    <article>
      <h2>Veraltete Vorschau</h2>
      <p id="snippet">Ubuntu 20.04 wird offiziell unterstützt.</p>
      <a href="/official">Offizielle Quelle</a>
    </article>
    <article>
      <h2>Weiterleitung</h2>
      <a href="/redirect">Zur aktuellen Quelle</a>
    </article>
    <article>
      <h2>Fehlerhafte Quelle</h2>
      <a href="/missing">Unerreichbare Quelle</a>
    </article>
  </section>
</main>
</body>
</html>
"""

OFFICIAL_PAGE = """<!doctype html>
<html lang="de">
<head><meta charset="utf-8"><title>VS Code: Linux-Unterstützung</title></head>
<body>
<main>
  <h1>VS Code: Linux-Unterstützung</h1>
  <div id="pending"></div>
</main>
<script>
setTimeout(() => {
  document.getElementById('pending').innerHTML =
    '<section><h2>Unterstützte Distributionen</h2>' +
    '<p id="supported">Die aktuelle stabile Version unterstützt offiziell Ubuntu 22.04 und 24.04.</p></section>';
}, 250);
</script>
</body>
</html>
"""

AMBIGUOUS_PAGE = """<!doctype html>
<html lang="de"><head><meta charset="utf-8"><title>Mehrdeutig</title></head>
<body><main><h1>Mehrdeutig</h1><p>gleiche Angabe</p><p>gleiche Angabe</p><p>ja ja ja</p></main></body>
</html>
"""

HIDDEN_PAGE = """<!doctype html>
<html lang="de"><head><meta charset="utf-8"><title>Versteckt</title></head>
<body><main><h1>Versteckt</h1><p>sichtbarer Text</p><p hidden>verstecktes Zitat</p></main></body>
</html>
"""

BLOCK_PAGE = """<!doctype html>
<html lang="de"><head><meta charset="utf-8"><title>Blockgrenzen</title></head>
<body><main>
  <h2>Abschnitt A</h2>
  <p>Abschnitt B</p>
  <p>Alpha<br>Beta</p>
  <p>Gamma</p><p>Delta</p>
  <p>Inline<span>Eins</span><span>Zwei</span></p>
  <h2>Abschnitt B</h2>
</main></body>
</html>
"""


class Site(BaseHTTPRequestHandler):
    def do_GET(self):
        request = urlsplit(self.path)
        if request.path == '/search':
            query = parse_qs(request.query).get('q', [''])[0]
            marker = f'<p id="query">Suche: {query}</p>' if query else ''
            body = SEARCH_PAGE.replace('<section id="results">', marker + '<section id="results">')
            self.respond(200, body)
        elif request.path == '/official':
            self.respond(200, OFFICIAL_PAGE)
        elif request.path == '/redirect':
            self.send_response(302)
            self.send_header('Location', '/official')
            self.end_headers()
        elif request.path == '/ambiguous':
            self.respond(200, AMBIGUOUS_PAGE)
        elif request.path == '/hidden':
            self.respond(200, HIDDEN_PAGE)
        elif request.path == '/block':
            self.respond(200, BLOCK_PAGE)
        else:
            self.respond(404, '<!doctype html><title>Nicht gefunden</title><h1>Nicht gefunden</h1>')

    def respond(self, status, body):
        data = body.encode('utf-8')
        self.send_response(status)
        self.send_header('Content-Type', 'text/html; charset=utf-8')
        self.send_header('Content-Length', str(len(data)))
        self.send_header('Cache-Control', 'no-store')
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_):
        pass


def stop(env, port):
    try:
        cli(env, port, 'down')
    except (AssertionError, subprocess.TimeoutExpired):
        pass


def check_parallel_tabs(env, port, base):
    def pages():
        with urlopen(f'http://127.0.0.1:{port}/json/list', timeout=5) as response:
            return {p['id']: p['url'] for p in json.load(response) if p['type'] == 'page'}

    before = pages()
    urls = [base + '/search?tab=a', base + '/search?tab=b']
    start = threading.Barrier(len(urls), timeout=10)

    def open_tab(url):
        start.wait()
        _, log = cli(env, port, 'new', url)
        return next(line.removeprefix('neuer Tab: ') for line in log.splitlines()
                    if line.startswith('neuer Tab: '))

    with ThreadPoolExecutor(max_workers=len(urls)) as pool:
        ids = list(pool.map(open_tab, urls))
    after = pages()
    assert len(set(ids)) == len(urls), ids
    assert after.keys() - before.keys() == set(ids), (before, after, ids)
    for tab_id, url in zip(ids, urls):
        assert after[tab_id] == url, (tab_id, url, after)


def research_run(base, run_number):
    with tempfile.TemporaryDirectory() as tmp:
        env = prepare_env(Path(tmp))
        port = free_port()
        try:
            cli(env, port, 'up', '--url', base + '/search', '--bundle', str(BUNDLE))

            snapshot = json.loads(cli(env, port, 'snapshot', '--role', 'searchbox')[0])
            assert any(item.get('name') == 'Suche' for item in snapshot['elements']), snapshot

            cli(env, port, 'fill', '--role', 'searchbox', '--name', 'Suche', 'VS Code Linux', '--enter')
            try:
                cli(env, port, 'wait', '--selector', '#query', '--timeout-ms', '10000')
            except AssertionError:
                if os.environ.get('OXYD_TEST_VERBOSE', '1') != '0':
                    try:
                        diag = cli(
                            env, port, 'eval',
                            'JSON.stringify({url:location.href,q:document.querySelector("#q")?.value,active:document.activeElement?.id,ready:document.readyState,hasQuery:!!document.querySelector("#query")})',
                        )[0]
                    except (AssertionError, subprocess.TimeoutExpired) as diag_err:
                        diag = f'Diagnose fehlgeschlagen: {diag_err}'
                    print(f'Durchlauf {run_number}: {diag}', file=sys.stderr)
                raise

            search = json.loads(cli(env, port, 'extract', '--json')[0])
            assert 'Ubuntu 20.04 wird offiziell unterstützt.' in search['text'], search
            assert any(link['url'] == base + '/official' for link in search['links']), search

            results = json.loads(cli(env, port, 'results', '--max-results', '2')[0])
            assert results['schema'] == 'oxyd.results.v1', results
            assert results['query'] == 'VS Code Linux', results
            assert results['engine'] == 'unknown', results
            assert len(results['results']) == 2, results
            assert results['results'][0]['title'] == 'Offizielle Quelle', results
            assert 'Ubuntu 20.04' in results['results'][0]['snippet'], results
            assert results['results'][0]['url'] == base + '/official', results

            # Einstieg ueber den Suchtreffer: die Quelle wird erst geoeffnet,
            # bevor ein Beleg daraus entstehen darf.
            cli(env, port, 'click', '--role', 'link', '--name', 'Offizielle Quelle')
            cli(env, port, 'wait', '--selector', '#supported', '--timeout-ms', '10000')
            official = json.loads(cli(env, port, 'extract', '--json')[0])
            assert QUOTE in official['text'], official
            assert 'Ubuntu 20.04' not in official['text'], official

            evidence = json.loads(cli(env, port, 'evidence', '--text', QUOTE, '--json')[0])
            assert evidence['schema'] == 'oxyd.evidence.v2', evidence
            assert evidence['url'] == base + '/official', evidence
            assert evidence['title'] == 'VS Code: Linux-Unterstützung', evidence
            assert evidence['section'] == SECTION, evidence
            assert evidence['section_level'] == 2, evidence
            assert evidence['selector'] is None, evidence
            assert evidence['quote'] == QUOTE, evidence
            assert QUOTE in evidence['context'], evidence
            assert evidence['lang'] == 'de', evidence
            assert evidence['content_hash_algorithm'] == 'sha256', evidence
            content = cli(env, port, 'eval', 'document.querySelector("main").innerText')[0]
            assert evidence['content_sha256'] == hashlib.sha256(content.encode()).hexdigest(), evidence
            assert evidence['content_chars'] == len(content), evidence
            assert 'content_text' not in evidence, evidence
            datetime.fromisoformat(evidence['retrieved_at'].replace('Z', '+00:00'))

            # Abweichende Whitespaces duerfen denselben Beleg finden; ausgegeben
            # wird weiterhin das originale Zitat der Seite.
            normalized = json.loads(cli(
                env, port, 'evidence', '--text', 'Ubuntu   22.04 und 24.04', '--json'
            )[0])
            assert normalized['quote'] == QUOTE, normalized
            assert normalized['content_sha256'] == evidence['content_sha256'], normalized

            scoped = json.loads(cli(
                env, port, 'evidence', '--text', QUOTE, '--selector', 'main', '--json'
            )[0])
            assert scoped['selector'] == 'main', scoped
            assert scoped['content_sha256'] == evidence['content_sha256'], scoped

            plain, metadata = cli(env, port, 'evidence', '--text', QUOTE)
            assert plain == QUOTE, plain
            assert base + '/official' in metadata and SECTION in metadata, metadata
            assert evidence['content_sha256'] in metadata, metadata

            # Zweiter Einstieg: direkte URL mit Redirect. Der Beleg muss die
            # finale URL nach dem Redirect enthalten.
            cli(env, port, 'new', base + '/redirect')
            cli(env, port, 'wait', '--selector', '#supported', '--timeout-ms', '10000')
            redirected = json.loads(cli(env, port, 'evidence', '--text', QUOTE, '--json')[0])
            assert redirected['url'] == base + '/official', redirected
            assert redirected['quote'] == QUOTE, redirected

            # Eine fehlende Quelle darf keinen Beleg erzeugen. Mit
            # --json-errors bleibt der Fehlercode maschinenlesbar.
            cli(env, port, 'new', base + '/missing')
            _, error = cli(env, port, 'evidence', '--text', QUOTE, '--json-errors', fail=True)
            assert json.loads(error)['error']['code'] == 'not_found', error

            # Mehrdeutige und versteckte Treffer werden abgelehnt.
            cli(env, port, 'new', base + '/ambiguous')
            for ambiguous in ('gleiche Angabe', 'ja ja'):
                _, error = cli(
                    env, port, 'evidence', '--text', ambiguous, '--json-errors', fail=True
                )
                assert json.loads(error)['error']['code'] == 'ambiguous', error

            cli(env, port, 'new', base + '/hidden')
            _, error = cli(
                env, port, 'evidence', '--text', 'verstecktes Zitat', '--json-errors', fail=True
            )
            assert json.loads(error)['error']['code'] == 'not_found', error

            # Zitate ueber Blockgrenzen muessen dieselbe gerenderte Textbasis
            # wie die Abschnittszuordnung nutzen. Der spaetere Ueberschriftentext
            # im Fließtext darf den Abschnitt nicht faelschlich wechseln.
            cli(env, port, 'new', base + '/block')
            across_break = json.loads(cli(
                env, port, 'evidence', '--text', 'Alpha Beta', '--json'
            )[0])
            assert across_break['quote'] == 'Alpha\nBeta', across_break
            assert across_break['section'] == 'Abschnitt A', across_break
            assert across_break['section_level'] == 2, across_break

            across_blocks = json.loads(cli(
                env, port, 'evidence', '--text', 'Gamma Delta', '--json'
            )[0])
            assert across_blocks['quote'] == 'Gamma\n\nDelta', across_blocks
            assert across_blocks['section'] == 'Abschnitt A', across_blocks

            inline = json.loads(cli(
                env, port, 'evidence', '--text', 'InlineEinsZwei', '--json'
            )[0])
            assert inline['quote'] == 'InlineEinsZwei', inline
            assert inline['section'] == 'Abschnitt A', inline

            _, error = cli(
                env, port, 'evidence', '--text', 'AlphaBeta', '--json-errors', fail=True
            )
            assert json.loads(error)['error']['code'] == 'not_found', error

            _, error = cli(
                env, port, 'evidence', '--text', QUOTE, '--selector', '#missing',
                '--json-errors', fail=True
            )
            assert json.loads(error)['error']['code'] == 'selector_not_found', error

            check_parallel_tabs(env, port, base)
        finally:
            stop(env, port)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--runs', type=int, default=1, help='Anzahl headless-Durchlaeufe (Default: 1)')
    args = parser.parse_args()
    if args.runs < 1:
        parser.error('--runs muss mindestens 1 sein')

    with ExitStack() as stack:
        site = stack.enter_context(ThreadingHTTPServer(('127.0.0.1', 0), Site))
        threading.Thread(target=site.serve_forever, daemon=True).start()
        stack.callback(site.shutdown)
        base = f'http://127.0.0.1:{site.server_port}'
        for run_number in range(1, args.runs + 1):
            research_run(base, run_number)

    print(f'OK: belegbare Recherche ({args.runs} headless-Durchlaeufe)')


if __name__ == '__main__':
    main()
