"""Windows-Profildaten-Importtest (offline, ohne Bash).

Prueft den Cookie-Import per CDP (Netscape- und Cookie-Editor-JSON-Format,
eigenstaendige headless-Sitzung, Sitzungswechsel-Schutz, Persistenz) sowie
den Brave-Import von Lesezeichen und Verlauf aus einem Fixture-Profil inklusive
Dedup, Ordner-Mapping, Safe-URL-Filter und chrome://history-Mischung.
"""
from contextlib import ExitStack
import json
from pathlib import Path
import sqlite3
import tempfile
import threading

from offline_env import BUNDLE, free_port, prepare_env, cli

PAGE = '<!doctype html><html lang="de"><title>Importtest</title><main>ok</main></html>'
# Unix-Sekunden fuer stabile Zeitstempel (Neuestes zuerst); in der Zukunft,
# damit die Fixture-Eintraege immer neuer als die Testnavigation sind.
T_NEW = 1_900_000_000  # 2030-01-07
T_OLD = 1_899_000_000  # 2029-12-26
CHROME_EPOCH = 11_644_473_600


def chrome_time(unix: int) -> int:
    return (unix + CHROME_EPOCH) * 1_000_000


def write_brave_fixture(base: Path) -> Path:
    """Legt ein minimales Brave-Profil mit Bookmarks und History an."""
    profile = base / 'BraveSoftware' / 'Brave-Browser' / 'User Data' / 'Default'
    profile.mkdir(parents=True)
    (profile / 'Bookmarks').write_text(json.dumps({
        'roots': {
            'bookmark_bar': {'type': 'folder', 'name': 'Lesezeichenleiste', 'children': [
                {'type': 'url', 'name': 'Topseite', 'url': 'https://top.test/Start'},
                {'type': 'url', 'name': 'Skript', 'url': 'javascript:alert(1)'},
                {'type': 'folder', 'name': 'Arbeit', 'children': [
                    {'type': 'url', 'name': 'Ticket', 'url': 'https://arbeit.test/ticket/1'},
                ]},
            ]},
            'other': {'type': 'folder', 'name': 'Weitere Lesezeichen', 'children': [
                {'type': 'url', 'name': 'Selten', 'url': 'https://andere.test/selten'},
            ]},
            'synced': {'type': 'folder', 'name': 'Mobile Lesezeichen', 'children': []},
        },
        'version': 1,
    }), encoding='utf-8')

    con = sqlite3.connect(profile / 'History')
    con.execute(
        'CREATE TABLE urls (id INTEGER PRIMARY KEY AUTOINCREMENT, url LONGVARCHAR,'
        ' title LONGVARCHAR, visit_count INTEGER DEFAULT 1 NOT NULL,'
        ' typed_count INTEGER DEFAULT 0 NOT NULL, last_visit_time INTEGER NOT NULL,'
        ' hidden INTEGER DEFAULT 0 NOT NULL)'
    )
    con.execute(
        'CREATE TABLE visits (id INTEGER PRIMARY KEY AUTOINCREMENT, url INTEGER NOT NULL,'
        ' visit_time INTEGER NOT NULL, from_visit INTEGER,'
        ' transition INTEGER DEFAULT 0 NOT NULL)'
    )
    urls = [
        (1, 'https://neu.test/', 'Neue Seite', 3, 1, chrome_time(T_NEW), 0),
        (2, 'https://alt.test/', 'Alte Seite', 1, 0, chrome_time(T_OLD), 0),
        (3, 'https://versteckt.test/', 'Weiterleitung', 1, 0, chrome_time(T_OLD), 1),
        (4, 'https://nutzer:pass@login.test/', 'Login', 1, 0, chrome_time(T_NEW), 0),
        (5, 'http://geheim.onion/', 'Onion', 1, 0, chrome_time(T_NEW), 0),
    ]
    con.executemany(
        'INSERT INTO urls (id, url, title, visit_count, typed_count, last_visit_time,'
        ' hidden) VALUES (?,?,?,?,?,?,?)', urls,
    )
    con.executemany(
        'INSERT INTO visits (url, visit_time, from_visit, transition) VALUES (?,?,0,805306368)',
        [
            (1, chrome_time(T_NEW)),
            (1, chrome_time(T_NEW) - 5_000_000),
            (1, chrome_time(T_NEW) - 9_000_000),
            (2, chrome_time(T_OLD)),
            (3, chrome_time(T_OLD)),
            (4, chrome_time(T_NEW)),
            (5, chrome_time(T_NEW)),
        ],
    )
    con.commit()
    con.close()
    return profile.parent


def main():
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

    cookies_seen: list[str] = []

    class Site(BaseHTTPRequestHandler):
        def do_GET(self):
            cookies_seen.append(self.headers.get('Cookie', ''))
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

        # Auch bei Assertion-Fehlern alle eigenen Browser beenden, bevor das
        # Temp-Verzeichnis geloescht wird (sonst WinError 32 auf Cache-Dateien).
        tracked: list[str] = []
        try:
            # 1) Cookie-Import (Netscape): eigene headless-Sitzung, persistenter
            #    Cookie landet im Profil und wird beim naechsten Start gesendet.
            cookies_txt = tmp / 'cookies.txt'
            cookies_txt.write_text(
                '# Netscape HTTP Cookie File\n'
                '# Ungueltige Zeile bleibt ohne Wirkung\n'
                f'127.0.0.1\tFALSE\t/\tFALSE\t{T_NEW + 86400}\timportnet\twert-eins\n'
                'nurfelder\tTRUE\n',
                encoding='utf-8',
            )
            port = free_port()
            tracked.append(port)
            out = run(port, 'import', 'cookies', '--file', str(cookies_txt),
                      '--profile', 'import-cookies', '--bundle', str(BUNDLE))
            assert 'Cookies importiert: 1/1' in out, out
            assert 'Profil \'import-cookies\'' in out, out
            print('OK: Netscape-Cookie in eigenstaendiger Sitzung importiert')

            cookies_seen.clear()
            run(port, 'up', '--profile', 'import-cookies', '--url', url, '--bundle', str(BUNDLE))
            assert any('importnet=wert-eins' in header for header in cookies_seen), cookies_seen
            print('OK: importierter Cookie persistiert und wird gesendet')

            # 2) Cookie-Editor-JSON in die laufende Sitzung; Profilwechsel-Schutz.
            cookies_json = tmp / 'cookies.json'
            cookies_json.write_text(json.dumps([
                {'name': 'importjson', 'value': 'wert-zwei', 'domain': '127.0.0.1',
                 'path': '/', 'hostOnly': True, 'secure': False, 'httpOnly': False,
                 'session': True, 'sameSite': 'lax'},
            ]), encoding='utf-8')
            out = run(port, 'import', 'cookies', '--file', str(cookies_json),
                      '--format', 'json')
            assert 'Cookies importiert: 1/1' in out and 'laeuft weiter' in out, out
            run(port, 'import', 'cookies', '--file', str(cookies_txt),
                '--profile', 'anderes-profil', fail=True)
            cookies_seen.clear()
            run(port, 'goto', url)
            header = next((h for h in cookies_seen if h), '')
            assert 'importnet=wert-eins' in header and 'importjson=wert-zwei' in header, header
            run(port, 'down')
            print('OK: JSON-Import in laufende Sitzung, Profilwechsel verweigert')

            # 3) Brave-Import: Profil einmal anlegen (Navigation schreibt History).
            brave_data = write_brave_fixture(tmp)
            port2 = free_port()
            tracked.append(port2)
            run(port2, 'up', '--profile', 'import-brave', '--url', url, '--bundle', str(BUNDLE))
            run(port2, 'down')

            appdata = Path(env['APPDATA']) / 'Oxyd'
            local = Path(env['LOCALAPPDATA']) / 'Oxyd'
            bookmark_file = appdata / 'import-brave.bookmarks.json'
            folders_file = appdata / 'import-brave.bookmark-folders.json'
            history_file = appdata / 'import-brave.history.json'

            # Probelauf schreibt nichts.
            out = run(port2, 'import', 'brave', '--profile', 'import-brave',
                      '--brave-user-data', str(brave_data), '--dry-run')
            assert not bookmark_file.exists() and not history_file.exists(), out
            print('OK: Probelauf schreibt keine Dateien')

            out = run(port2, 'import', 'brave', '--profile', 'import-brave',
                      '--brave-user-data', str(brave_data))
            assert 'Lesezeichen: 3 neu' in out, out
            assert 'Verlauf (Omnibox): 2 neu' in out, out
            assert 'chrome://history): 2 Adressen' in out, out

            bookmarks = json.loads(bookmark_file.read_text(encoding='utf-8'))
            urls = [entry[1] for entry in bookmarks]
            assert 'https://top.test/Start' in urls, urls
            assert 'https://arbeit.test/ticket/1' in urls, urls
            assert 'https://andere.test/selten' in urls, urls
            assert 'javascript:alert(1)' not in urls, urls
            titles = {entry[1]: entry[0] for entry in bookmarks}
            assert titles['https://top.test/Start'] == 'Topseite', titles

            folders = json.loads(folders_file.read_text(encoding='utf-8'))
            assert folders.get('https://arbeit.test/ticket/1') == 'Arbeit', folders
            assert folders.get('https://andere.test/selten') == 'Weitere', folders
            assert 'https://top.test/Start' not in folders, folders
            print('OK: Lesezeichen inklusive Ordnerpfaden importiert')

            history = json.loads(history_file.read_text(encoding='utf-8'))
            # Headless-Sitzungen schreiben keinen Omnibox-Verlauf (record laeuft
            # ueber die GUI-Tabliste); hier stehen nur die importierten Eintraege.
            assert len(history) == 2, history
            assert history[0]['url'] == 'https://neu.test/', history  # neueste zuerst
            assert history[0]['visits'] == 3, history
            assert history[0]['last_visit'] == T_NEW, history
            assert history[1]['url'] == 'https://alt.test/', history
            imported_urls = {entry['url'] for entry in history}
            assert 'https://versteckt.test/' not in imported_urls, history
            assert 'https://nutzer:pass@login.test/' not in imported_urls, history
            assert 'http://geheim.onion/' not in imported_urls, history
            print('OK: Verlauf gefiltert (hidden/Login/Onion) und sortiert')

            chromium_history = local / 'profiles' / 'import-brave' / 'Default' / 'History'
            con = sqlite3.connect(f'file:{chromium_history.as_posix()}?immutable=1', uri=True)
            rows = {row[0] for row in con.execute('SELECT url FROM urls')}
            visits = con.execute(
                'SELECT COUNT(*) FROM visits WHERE url IN'
                ' (SELECT id FROM urls WHERE url IN (?,?))',
                ('https://neu.test/', 'https://alt.test/'),
            ).fetchone()[0]
            con.close()
            assert 'https://neu.test/' in rows and 'https://alt.test/' in rows, rows
            assert 'https://nutzer:pass@login.test/' not in rows, rows
            assert 'http://geheim.onion/' not in rows, rows
            assert visits == 4, visits
            print('OK: chrome://history gemischt (Adressen und Besuche)')

            # Erneuter Import dedupliziert statt zu verdoppeln.
            out = run(port2, 'import', 'brave', '--profile', 'import-brave',
                      '--brave-user-data', str(brave_data))
            assert 'Lesezeichen: 0 neu, 3 bereits vorhanden' in out, out
            bookmarks_again = json.loads(bookmark_file.read_text(encoding='utf-8'))
            assert len(bookmarks_again) == len(bookmarks), bookmarks_again
            print('OK: erneuter Import dedupliziert')

            # 4) Fehlerfaelle: fehlende Datei, ungueltiges Profil, fehlendes Profil.
            run(port2, 'import', 'cookies', '--profile', 'x', fail=True)
            run(port2, 'import', 'cookies', '--file', str(tmp / 'fehlt.txt'), fail=True)
            run(port2, 'import', 'brave', '--profile', 'un-erlaubt!', fail=True)
            run(port2, 'import', 'brave', '--brave-user-data', str(tmp / 'nix'), fail=True)
            print('OK: Fehlerfaelle sauber verweigert')
        finally:
            for port in reversed(tracked):
                try:
                    run(port, 'down')
                except Exception:
                    pass

    print('Importtest: alles OK')


if __name__ == '__main__':
    main()
