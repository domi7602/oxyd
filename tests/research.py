"""Deterministischer End-to-End-Test fuer belegbare Recherche mit Oxyd.

Benoetigt die Release-CLI unter target/release und ein Browser-Bundle unter
target/bundle (oder OXYD_BUNDLE). Der Test startet pro Durchlauf einen eigenen
headless Browser und nutzt ausschliesslich lokale HTTP-Seiten.
"""
from contextlib import ExitStack
from datetime import datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import argparse
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import threading
from urllib.parse import parse_qs, urlsplit

ROOT = Path(__file__).resolve().parents[1]
CLI = ROOT / 'target/release/oxyd-cli'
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
<body><main><h1>Mehrdeutig</h1><p>gleiche Angabe</p><p>gleiche Angabe</p></main></body>
</html>
"""

HIDDEN_PAGE = """<!doctype html>
<html lang="de"><head><meta charset="utf-8"><title>Versteckt</title></head>
<body><main><h1>Versteckt</h1><p>sichtbarer Text</p><p hidden>verstecktes Zitat</p></main></body>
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


def free_port():
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return str(sock.getsockname()[1])


def cli(env, port, *args, fail=False):
    proc = subprocess.run(
        [CLI, '--port', port, *args],
        env=env,
        cwd=ROOT,
        text=True,
        capture_output=True,
        timeout=60,
    )
    assert (proc.returncode != 0) == fail, (args, proc.stdout, proc.stderr)
    return proc.stdout.strip(), proc.stderr.strip()


def stop(env, port):
    try:
        cli(env, port, 'down')
    except (AssertionError, subprocess.TimeoutExpired):
        pass


def research_run(base):
    with tempfile.TemporaryDirectory() as tmp:
        env = dict(os.environ, HOME=tmp, XDG_RUNTIME_DIR=tmp)
        env.pop('DISPLAY', None)
        env.pop('WAYLAND_DISPLAY', None)
        # Keine Filterdownloads waehrend des Tests: Platzhalter listen wie im
        # Desktop-Test halten die Engine offline und verhindern Schreibzugriffe
        # waehrend des Aufraeumens.
        filters = Path(tmp) / '.local/share/oxyd/filters'
        filters.mkdir(parents=True)
        for name in ('easylist', 'easyprivacy', 'badware', 'pgl'):
            (filters / f'{name}.txt').write_text('! offline placeholder\n' * 200)
        port = free_port()
        try:
            cli(env, port, 'up', '--url', base + '/search')

            snapshot = json.loads(cli(env, port, 'snapshot', '--role', 'searchbox')[0])
            assert any(item.get('name') == 'Suche' for item in snapshot['elements']), snapshot

            cli(env, port, 'fill', '--role', 'searchbox', '--name', 'Suche', 'VS Code Linux')
            cli(env, port, 'click', '--role', 'button', '--name', 'Suchen')
            cli(env, port, 'wait', '--selector', '#query', '--timeout-ms', '5000')

            search = json.loads(cli(env, port, 'extract', '--json')[0])
            assert 'Ubuntu 20.04 wird offiziell unterstützt.' in search['text'], search
            assert any(link['url'] == base + '/official' for link in search['links']), search

            # Einstieg ueber den Suchtreffer: die Quelle wird erst geoeffnet,
            # bevor ein Beleg daraus entstehen darf.
            cli(env, port, 'new', base + '/official')
            cli(env, port, 'wait', '--selector', '#supported', '--timeout-ms', '5000')
            official = json.loads(cli(env, port, 'extract', '--json')[0])
            assert QUOTE in official['text'], official
            assert 'Ubuntu 20.04' not in official['text'], official

            evidence = json.loads(cli(env, port, 'evidence', '--text', QUOTE, '--json')[0])
            assert evidence['schema'] == 'oxyd.evidence.v1', evidence
            assert evidence['url'] == base + '/official', evidence
            assert evidence['title'] == 'VS Code: Linux-Unterstützung', evidence
            assert evidence['section'] == SECTION, evidence
            assert evidence['quote'] == QUOTE, evidence
            assert QUOTE in evidence['context'], evidence
            assert evidence['lang'] == 'de', evidence
            datetime.fromisoformat(evidence['retrieved_at'].replace('Z', '+00:00'))

            plain, metadata = cli(env, port, 'evidence', '--text', QUOTE)
            assert plain == QUOTE, plain
            assert base + '/official' in metadata and SECTION in metadata, metadata

            # Zweiter Einstieg: direkte URL mit Redirect. Der Beleg muss die
            # finale URL nach dem Redirect enthalten.
            cli(env, port, 'new', base + '/redirect')
            cli(env, port, 'wait', '--selector', '#supported', '--timeout-ms', '5000')
            redirected = json.loads(cli(env, port, 'evidence', '--text', QUOTE, '--json')[0])
            assert redirected['url'] == base + '/official', redirected
            assert redirected['quote'] == QUOTE, redirected

            # Eine fehlende Quelle darf keinen Beleg erzeugen.
            cli(env, port, 'new', base + '/missing')
            _, error = cli(env, port, 'evidence', '--text', QUOTE, '--json', fail=True)
            assert 'not_found' in error, error

            # Mehrdeutige und versteckte Treffer werden abgelehnt.
            cli(env, port, 'new', base + '/ambiguous')
            _, error = cli(env, port, 'evidence', '--text', 'gleiche Angabe', '--json', fail=True)
            assert 'ambiguous' in error and '2 Treffer' in error, error

            cli(env, port, 'new', base + '/hidden')
            _, error = cli(env, port, 'evidence', '--text', 'verstecktes Zitat', '--json', fail=True)
            assert 'not_found' in error, error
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
        for _ in range(args.runs):
            research_run(base)

    print(f'OK: belegbare Recherche ({args.runs} headless-Durchlaeufe)')


if __name__ == '__main__':
    main()
