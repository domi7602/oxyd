"""Windows-Sitzungs- und Profil-Isolationstest (offline, ohne Bash).

Prueft Profil-Persistenz, Temporaerprofile, private Sitzungen, onion-Sperre
ausserhalb von Tor und den Schutz gegen PID-Wiederverwendung.
"""
from contextlib import ExitStack
import json
from pathlib import Path
import subprocess
import sys
import tempfile

from offline_env import BUNDLE, free_port, prepare_env, cli

PAGE = '<!doctype html><html lang="de"><title>Sitzungstest</title><main>Sitzungstest</main></html>'


def daemon_dir(env: dict, port: str) -> Path:
    base = Path(env['LOCALAPPDATA']) / 'Oxyd' / 'cache'
    if int(port) == 9222:
        return base / 'daemon'
    return base / 'instances' / port / 'daemon'


def main():
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
    import threading

    class Site(BaseHTTPRequestHandler):
        def do_GET(self):
            body = PAGE.encode('utf-8')
            self.send_response(200)
            self.send_header('Content-Type', 'text/html; charset=utf-8')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass

    with ExitStack() as stack:
        tmp = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        site = stack.enter_context(ThreadingHTTPServer(('127.0.0.1', 0), Site))
        threading.Thread(target=site.serve_forever, daemon=True).start()
        stack.callback(site.shutdown)
        url = f'http://127.0.0.1:{site.server_port}/'
        env = prepare_env(tmp)

        def run(port: str, *args, fail: bool = False) -> str:
            return cli(env, port, *args, fail=fail)[0]

        def eval_site(port: str, expr: str) -> str:
            origin = url.rstrip('/')
            current = run(port, 'eval', 'location.href').rstrip('/')
            assert current == origin, (
                f'localStorage auf falscher Seite: {current} (erwartet {origin})'
            )
            return run(port, 'eval', expr)

        tracked: list[str] = []
        try:
            # 1) Benanntes Profil behaelt localStorage, Temporärprofil nicht.
            p1 = free_port()
            tracked.append(p1)
            run(p1, 'up', '--profile', 'profil-a', '--url', url, '--bundle', str(BUNDLE))
            assert eval_site(p1, "localStorage.setItem('k','wert-1'); 'ok'") == 'ok'
            run(p1, 'down')
            run(p1, 'up', '--profile', 'profil-a', '--url', url, '--bundle', str(BUNDLE))
            assert eval_site(p1, "localStorage.getItem('k')") == 'wert-1'
            run(p1, 'down')

            p2 = free_port()
            tracked.append(p2)
            run(p2, 'up', '--url', url, '--bundle', str(BUNDLE))
            assert eval_site(p2, "localStorage.setItem('tmpkey','geheim'); 'ok'") == 'ok'
            run(p2, 'down')
            run(p2, 'up', '--url', url, '--bundle', str(BUNDLE))
            assert eval_site(p2, "String(localStorage.getItem('tmpkey'))") == 'null'
            run(p2, 'down')
            print('OK: Benanntes Profil persistent, Temporaerprofil fluechtig')

            # 2) Private Sitzung: inkompatibel mit --profile, kein persistenter Profilordner.
            run(p2, 'up', '--private', '--profile', 'profil-a', '--url', url, fail=True)
            run(p2, 'up', '--private', '--url', url, '--bundle', str(BUNDLE))
            assert eval_site(p2, "localStorage.setItem('priv','nur-dort'); 'ok'") == 'ok'
            run(p2, 'down')
            profil_a_local = tmp / 'local' / 'Oxyd' / 'profiles' / 'profil-a'
            assert profil_a_local.is_dir(), 'Benanntes Profil-Verzeichnis fehlt'
            assert run(p2, 'up', '--url', url, '--bundle', str(BUNDLE))
            assert eval_site(p2, "String(localStorage.getItem('priv'))") == 'null'
            run(p2, 'down')
            print('OK: Private Sitzung isoliert und fluechtig')

            # 3) .onion ausserhalb von Tor darf nicht direkt aufgeloest werden.
            run(p2, 'up', '--url', url, '--bundle', str(BUNDLE))
            run(p2, 'goto', 'http://testsiteexample.onion/', fail=True)
            after_onion = run(p2, 'eval', 'location.href')
            assert not after_onion.startswith('http://testsiteexample.onion/'), after_onion
            run(p2, 'down')
            print('OK: .onion ausserhalb von Tor nicht direkt aufgerufen')

            # 4) PID-Wiederverwendung: fremder Prozess mit gefälschter PID-Datei wird nicht getötet.
            p3 = free_port()
            tracked.append(p3)
            sleeper = subprocess.Popen(
                [sys.executable, '-c', 'import time; time.sleep(90)'],
                creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0),
            )
            try:
                ddir = daemon_dir(env, p3)
                ddir.mkdir(parents=True, exist_ok=True)
                (ddir / 'browser.pid').write_text(str(sleeper.pid), encoding='utf-8')
                fake_id = {
                    'version': 1,
                    'pid': sleeper.pid,
                    'start_time': 1,
                    'boot_id': 'windows-filetime',
                }
                (ddir / 'browser.identity.json').write_text(json.dumps(fake_id), encoding='utf-8')

                run(p3, 'down', fail=True)
                assert sleeper.poll() is None, 'Fremder Prozess wurde von down beendet!'

                run(p3, 'up', '--url', url, '--bundle', str(BUNDLE))
                assert sleeper.poll() is None, 'Fremder Prozess wurde von up beendet!'
                run(p3, 'down')
                assert sleeper.poll() is None, 'Fremder Prozess wurde nach Neustart beendet!'
                print('OK: PID-Identitaetsschutz verhindert Beenden fremder Prozesse')
            finally:
                sleeper.kill()
                sleeper.wait(timeout=10)
        finally:
            # Auch bei Assertion-Fehlern alle eigenen Browser beenden, bevor das
            # Temp-Verzeichnis geloescht wird (sonst WinError 32 auf Cache-Dateien).
            for port in reversed(tracked):
                try:
                    run(port, 'down')
                except Exception:
                    pass


if __name__ == '__main__':
    main()
