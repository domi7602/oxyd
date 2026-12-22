"""Windows-Sicherheits- und Adblock-Test (offline, ohne Bash).

Prueft gegen eine laufende headless Instanz:
1. Webinhalt kann den CDP-Endpunkt nicht per WebSocket oder fetch uebernehmen.
2. HTTP-Tab-Erzeugung ueber /json/new (GET/PUT) wird abgelehnt.
3. Webseiten koennen interne oxyd-ui:-Seiten nicht per Navigation oeffnen.
4. Der eingebaute Werbeblocker verhindert Netzwerkabrufe und blendet Elemente aus.
"""
from contextlib import ExitStack
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import time

from offline_env import BUNDLE, prepare_env, free_port, cli

HTML = """<!doctype html>
<html lang="de"><head><meta charset="utf-8"><title>Sicherheitstest</title></head>
<body><main>
  <h1>Sicherheitstest</h1>
  <div class="ad-slot">Werbeflaeche</div>
  <img src="/ad-banner.png" alt="ad">
  <img src="/control.png" alt="ok">
</main></body></html>
"""


def main():
    hits: list[str] = []

    class Site(BaseHTTPRequestHandler):
        def do_GET(self):
            path = self.path.split('?', 1)[0]
            hits.append(path)
            if path == '/' or path == '/index.html':
                body = HTML.encode('utf-8')
                ctype = 'text/html; charset=utf-8'
            elif path in ('/ad-banner.png', '/control.png'):
                body = b'\x89PNG\r\n\x1a\n'
                ctype = 'image/png'
            else:
                self.send_response(404)
                self.end_headers()
                return
            self.send_response(200)
            self.send_header('Content-Type', ctype)
            self.send_header('Content-Length', str(len(body)))
            self.send_header('Cache-Control', 'no-store')
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass

    with ExitStack() as stack:
        import tempfile
        from pathlib import Path
        tmp = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        site = stack.enter_context(ThreadingHTTPServer(('127.0.0.1', 0), Site))
        threading.Thread(target=site.serve_forever, daemon=True).start()
        stack.callback(site.shutdown)
        base = f'http://127.0.0.1:{site.server_port}'
        env = prepare_env(tmp)

        # Eigene einfache Filterregel in einer zusaetzlichen lokalen Liste.
        filters = tmp / 'local' / 'Oxyd' / 'filters'
        (filters / 'custom.txt').write_text('/ad-banner.png\n127.0.0.1##.ad-slot\n', encoding='utf-8')

        port = free_port()
        cli(env, port, 'up', '--url', base + '/', '--bundle', str(BUNDLE))
        stack.callback(cli, env, port, 'down')

        def eval_js(expr: str) -> str:
            return cli(env, port, 'eval', expr)[0]

        def page_target_id() -> str:
            conn = HTTPConnection('127.0.0.1', int(port), timeout=5)
            conn.request('GET', '/json/list')
            resp = conn.getresponse()
            targets = json.loads(resp.read().decode('utf-8'))
            conn.close()
            for t in targets:
                if t.get('url', '').startswith(base + '/'):
                    return t['id']
            raise AssertionError(f'Test-Tab nicht in /json/list: {targets}')

        # Warten, bis die Filter-Engine geladen ist (kurzer Rebuild aus lokalen Listen).
        time.sleep(2.0)
        cli(env, port, 'goto', base + '/index.html')

        # 4) Werbeblocker: Server darf die Werbeanfrage nie sehen, Kontrollbild schon.
        deadline = time.time() + 8
        ad_blocked = False
        while time.time() < deadline:
            ad_blocked = '/control.png' in hits and '/ad-banner.png' not in hits
            if ad_blocked:
                break
            time.sleep(0.25)
        assert '/control.png' in hits, f'Kontrollbild nicht geladen: {hits}'
        assert '/ad-banner.png' not in hits, f'Werbeanfrage erreichte den Server: {hits}'
        display = eval_js("getComputedStyle(document.querySelector('.ad-slot')).display")
        assert display == 'none', f'Kosmetische Regel nicht aktiv: {display}'
        print('OK: Werbeblocker blockiert Netzwerk und kosmetisches Element (headless)')

        # 1) WebSocket aus Webinhalt auf CDP darf nicht offen bleiben.
        target_id = page_target_id()
        eval_js(
            "window.__wsResult='pending'; (() => {"
            f"const ws = new WebSocket('ws://127.0.0.1:{int(port)}/devtools/page/{target_id}');"
            "const timer = setTimeout(() => { try { ws.close(); } catch (e) {} window.__wsResult='timeout'; }, 3000);"
            "ws.onopen = () => { clearTimeout(timer); ws.close(); window.__wsResult='open'; };"
            "ws.onerror = () => { clearTimeout(timer); window.__wsResult='error'; };"
            "})()"
        )
        deadline = time.time() + 5
        ws_state = 'pending'
        while time.time() < deadline and ws_state == 'pending':
            time.sleep(0.25)
            ws_state = eval_js('window.__wsResult || "pending"')
        assert ws_state != 'open', 'Webinhalt hat eine offene WebSocket-Verbindung zum CDP aufgebaut!'

        # fetch auf /json/version darf nicht lesbar sein.
        eval_js(
            "window.__fetchResult='pending'; "
            f"fetch('http://127.0.0.1:{int(port)}/json/version')"
            ".then(r => r.text()).then(() => { window.__fetchResult='read'; })"
            ".catch(() => { window.__fetchResult='blocked'; })"
        )
        deadline = time.time() + 5
        fetch_state = 'pending'
        while time.time() < deadline and fetch_state == 'pending':
            time.sleep(0.25)
            fetch_state = eval_js('window.__fetchResult || "pending"')
        assert fetch_state == 'blocked', f'fetch auf CDP nicht blockiert: {fetch_state}'
        print(f'OK: Webinhalt hat keinen CDP-Zugriff (WS: {ws_state}, fetch: {fetch_state})')

        # 2) CSRF-Schutz fuer Tab-Erzeugung ueber /json/new:
        # Einfache Methoden (GET/POST) muessen 405 liefern, und Webseiten duerfen
        # weder per PUT (CORS-Preflight) noch per POST einen Tab erzeugen koennen.
        statuses = {}
        for method in ('GET', 'POST'):
            conn = HTTPConnection('127.0.0.1', int(port), timeout=5)
            conn.request(method, '/json/new?url=about:blank')
            resp = conn.getresponse()
            resp.read()
            statuses[method] = resp.status
            conn.close()
        assert statuses['GET'] not in (200, 201) and statuses['POST'] not in (200, 201), (
            f'Einfache Methoden auf /json/new nicht abgelehnt: {statuses}'
        )

        import urllib.request
        before_ids = {t['id'] for t in json.loads(
            urllib.request.urlopen(f'http://127.0.0.1:{int(port)}/json/list', timeout=5).read().decode('utf-8')
        )}
        eval_js(
            f"fetch('http://127.0.0.1:{int(port)}/json/new?url=about:blank', {{method:'PUT'}}).catch(()=>{{}});"
            f"fetch('http://127.0.0.1:{int(port)}/json/new?url=about:blank', {{method:'POST', body:'x'}}).catch(()=>{{}});"
            "'requested'"
        )
        time.sleep(1.5)
        after_targets = json.loads(
            urllib.request.urlopen(f'http://127.0.0.1:{int(port)}/json/list', timeout=5).read().decode('utf-8')
        )
        new_ids = {t['id'] for t in after_targets} - before_ids
        assert not new_ids, f'Webinhalt konnte per CSRF neue Tabs erzeugen: {new_ids}'
        print(f"OK: Kein CSRF-Tab-Start durch Webinhalte (GET {statuses['GET']}, POST {statuses['POST']}, PUT-Fetch blockiert)")

        # 3) Interne oxyd-ui:-Navigation aus Webinhalten ist gesperrt.
        eval_js("location.href = 'oxyd-ui:deadbeef00000000/go?page=settings'")
        time.sleep(0.5)
        after = eval_js('location.href')
        assert after.startswith(base), f'Webinhalt hat interne Seite geoeffnet: {after}'
        print(f'OK: oxyd-ui:-Navigation aus Webinhalt blockiert ({after})')


if __name__ == '__main__':
    import threading
    main()
