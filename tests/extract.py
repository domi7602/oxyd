"""Lokaler Offline-Integrationstest fuer `oxyd-cli extract --json` auf Windows.

Benoetigt die Release-CLI unter target/release und ein Bundle unter
target/bundle (oder OXYD_BUNDLE im Environment).
"""
from contextlib import ExitStack
from datetime import datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import struct
import tempfile
import threading
import time

from offline_env import BUNDLE, free_port, prepare_env, cli

PAGE = """<!doctype html>
<html lang="de">
<head>
  <meta charset="utf-8">
  <title>Extraktions-Test</title>
  <meta name="description" content="Eine Beschreibung">
  <meta name="author" content="Autor">
  <meta property="og:title" content="OG Titel">
  <meta property="article:published_time" content="2026-12-13T10:00:00Z">
  <link rel="canonical" href="/karte.html">
</head>
<body>
  <main>
    <h1>Ueberschrift eins</h1>
    <p>AAA BBB CCC DDD EEE FFF GGG HHH III JJJ KKK LLL MMM NNN OOO PPP</p>
    <h2>Ueberschrift zwei</h2>
    <a href="https://example.com/a">Link A</a>
    <a href="mailto:x@example.com">Mail</a>
    <a href="https://example.com/versteckt" style="display:none">Verborgen</a>
  </main>
  <a href="https://example.com/aussen">Aussen</a>
</body>
</html>
"""


class Site(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header('Content-Type', 'text/html; charset=utf-8')
        self.end_headers()
        self.wfile.write(PAGE.encode('utf-8'))

    def log_message(self, *_):
        pass


def main():
    with ExitStack() as stack:
        tmp = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        site = stack.enter_context(ThreadingHTTPServer(('127.0.0.1', 0), Site))
        threading.Thread(target=site.serve_forever, daemon=True).start()
        stack.callback(site.shutdown)
        url = f'http://127.0.0.1:{site.server_port}/'
        env = prepare_env(tmp)

        def run(port, *args, fail=False):
            return cli(env, port, *args, fail=fail)[0]

        port = free_port()
        run(port, 'up', '--url', url, '--bundle', str(BUNDLE))
        stack.callback(run, port, 'down')

        data = json.loads(run(port, 'extract', '--max-chars', '50', '--json'))
        assert data['schema'] == 'oxyd.extract.v1', data
        assert data['url'].startswith(url[:-1]), data
        assert data['title'] == 'Extraktions-Test', data
        assert data['lang'] == 'de', data
        datetime.fromisoformat(data['retrieved_at'].replace('Z', '+00:00'))
        assert data['truncated'] is True and len(data['text']) == 50, data
        assert data['headings'] == [
            {'level': 1, 'text': 'Ueberschrift eins'},
            {'level': 2, 'text': 'Ueberschrift zwei'},
        ], data
        # Nur sichtbare HTTP(S)-Links aus dem Hauptbereich; Mailto, verdeckt
        # und Links ausserhalb von <main> entfallen.
        assert [link['name'] for link in data['links']] == ['Link A'], data
        assert [link['url'] for link in data['links']] == ['https://example.com/a'], data
        meta = data['meta']
        assert meta['description'] == 'Eine Beschreibung', meta
        assert meta['author'] == 'Autor', meta
        assert meta['og_title'] == 'OG Titel', meta
        assert meta['og_description'] is None and meta['og_url'] is None, meta
        assert meta['published'] == '2026-12-13T10:00:00Z', meta
        assert meta['canonical'].endswith('/karte.html'), meta

        legacy = json.loads(run(port, 'extract', '--max-chars', '50'))
        assert set(legacy) == {'url', 'title', 'text', 'truncated', 'links'}, legacy
        assert {key: legacy[key] for key in legacy} == {
            key: data[key] for key in legacy
        }, (legacy, data)

        # Fehlende Werte duerfen niemals eine Standardaktion ausloesen.
        run(port, 'read', '--selector', fail=True)
        run(port, 'close', '--page', fail=True)
        assert len(run(port, 'list').splitlines()) == 1

        # Eine Fragmentnavigation bleibt im selben Dokument und hat kein
        # load-Ereignis. Sie darf deshalb nicht auf das 30s-Timeout laufen.
        started = time.monotonic()
        assert run(port, 'goto', url + '#abschnitt') == url + '#abschnitt'
        assert time.monotonic() - started < 5

        # Zwei gleich betitelte Tabs sind keine eindeutige Zielangabe.
        run(port, 'new', url)
        assert len(run(port, 'list').splitlines()) == 2
        # Neue Headless-Tabs muessen den konfigurierten OSR-Viewport und
        # einen funktionierenden Screenshot haben.
        assert run(port, 'eval', 'innerWidth + "x" + innerHeight') == '1280x800'
        shot = tmp / 'new-tab.png'
        run(port, 'shot', str(shot))
        header = shot.read_bytes()[:24]
        assert header[:8] == b'\x89PNG\r\n\x1a\n'
        assert struct.unpack('>II', header[16:24]) == (1280, 800)
        run(port, 'eval', 'document.title', '--page', 'Extraktions-Test', fail=True)
        run(port, 'close', '--page', fail=True)
        assert len(run(port, 'list').splitlines()) == 2

        run(port, 'down')
        print('OK: extract, strikte Argumente, Fragmentnavigation und eindeutige Tabs')


if __name__ == '__main__':
    main()
