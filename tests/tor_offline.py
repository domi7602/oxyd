"""Offline-Test des Tor-Modus mit lokalem SOCKS5-/Control-Fixture (kein Internet!).

Nutzt `oxyd-tor-fixture` (als `tor.exe` in einer isolierten `OXYD_TOR_RUNTIME`)
und `OXYD_TOR_NO_DOWNLOAD=1`, damit Oxyd durch seinen normalen Tor-Produktivcode
laeuft, ohne `tor.exe` aus dem Netz zu laden oder eine Tor-Verbindung aufzubauen.

Phase 1 (Routing, DNS-Leak-Schutz, Control):
  - Bootstrap 100 % aus echtem stdout-Parsing von Oxyd, `transport`-Datei `direct`.
  - `.onion` laeuft per SOCKS5 (ATYP=DOMAINNAME) mit HTTP 200; eine nicht
    existierende `.invalid`-Domain wird per SOCKS5 remote aufgeloest statt lokal.
  - HTTPS (`:443`) geht ebenfalls durch den SOCKS-Proxy (Nachweis im SOCKS-Log).
  - `proxy-bypass-list=<-loopback>`: Selbst `http://127.0.0.1:<koederport>/` geht
    durch SOCKS5 - ein lokaler Koeder-HTTP-Server sieht keine Direktverbindung.
  - Proxy-Fehler (`refused.invalid`) ergibt `ERR_SOCKS_CONNECTION_FAILED` (kein
    Fallback auf Direktverbindung).
  - WebRTC erzeugt trotz STUN-Angabe keine `srflx`-Kandidaten.
  - Control mit Cookie-Auth: falscher Cookie -> 515, `tor info` und `tor newnym`
    per CLI funktionieren (NEWNYM wird im Fixture protokolliert).
  - Sauberes `down` beendet die Fixture-`tor.exe` und raeumt das Temp-Profil ab.

Phase 2 (Fail-closed nach hartem Kill des Tor-Prozesses, komplett offline):
  - Kill der Fixture-`tor.exe`; Oxyd schreibt `status.closed` und haelt den alten
    SOCKS-Port selbst belegt (Fremd-Bind schlaegt 2 s lang fehl, Guard beantwortet
    keinen SOCKS-Handshake).
  - `goto` per HTTP und HTTPS bricht sofort mit `net::ERR_ABORTED` aus Oxyds
    eigener Sperre ab (nicht mit Proxy-Fehler und nicht per Timeout); `fetch`
    (http/https) und `WebSocket` (ws/wss) scheitern sofort bzw. mit Close und
    kommen nicht durch. Keine Anfrage erreicht den lokalen Koeder-Server direkt.
    (Die Logdatei der gekillten Fixture-tor.exe wird hier bewusst nicht als
    Zaehler gewertet, da eine beendete Binary ohnehin nicht mehr schreiben kann.)
  - Nach `down` ist der Guard-Port wieder frei und keine Prozesse bleiben zurueck.

Aufruf (nach `scripts/build-win.ps1` bzw. `cargo build --release -p oxyd-cli`):
    $env:PYTHONIOENCODING = "utf-8"
    python tests/tor_offline.py
"""
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import re
import socket
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time

from offline_env import BUNDLE, CLI, ROOT, free_port, prepare_env

FIXTURE_EXE = ROOT / 'target' / 'release' / 'oxyd-tor-fixture.exe'
SOCKS_LOG_RE = re.compile(r'Opened Socks listener connection \(ready\) on 127\.0\.0\.1:(\d+)')
ONION_HOST = 'a' * 56 + '.onion'


class DecoyHandler(BaseHTTPRequestHandler):
    """Lokaler HTTP-Server auf 127.0.0.1: Darf im Tor-Modus nie direkt getroffen werden."""

    def do_GET(self):
        self.server.hits.append((self.command, self.path))
        body = b'<!doctype html><title>DECOY</title><body>DIRECT-DECOY-REACHED</body>'
        self.send_response(200)
        self.send_header('Content-Type', 'text/html; charset=utf-8')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_args):
        pass


class DecoyServer(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        super().__init__(('127.0.0.1', 0), DecoyHandler)
        self.hits: list[tuple[str, str]] = []


def run_cli(env: dict, port: str, *args, fail: bool = False, timeout: float = 45) -> str:
    proc = subprocess.run(
        [str(CLI), '--port', str(port), *args],
        env=env,
        cwd=str(ROOT),
        text=True,
        encoding='utf-8',
        errors='replace',
        capture_output=True,
        timeout=timeout,
    )
    if (proc.returncode != 0) != fail:
        raise RuntimeError(
            f"oxyd-cli {' '.join(args)}: exit={proc.returncode}, "
            f"stdout={proc.stdout.strip()!r}, stderr={proc.stderr.strip()!r}"
        )
    return (proc.stderr if fail else proc.stdout).strip()


def daemon_dir_for(env: dict, port: str) -> Path:
    base = Path(env['LOCALAPPDATA']) / 'Oxyd' / 'cache'
    if int(port) == 9222:
        return base / 'daemon'
    return base / 'instances' / str(port) / 'daemon'


def show_logs(env: dict, port: str) -> None:
    daemon_dir = daemon_dir_for(env, port)
    candidates = [daemon_dir / name for name in ('session.log', 'browser.log', 'tor-status')]
    session_file = daemon_dir / 'tor-status.session'
    if session_file.exists():
        try:
            session_dir = Path(session_file.read_text(encoding='utf-8').strip())
            candidates.append(session_dir / 'tor.log')
        except OSError:
            pass
    for p in candidates:
        if p.exists():
            try:
                lines = p.read_text(encoding='utf-8', errors='replace').splitlines()
                print(f'--- {p.name} (letzte 40 Zeilen) ---\n' + '\n'.join(lines[-40:]), file=sys.stderr)
            except OSError:
                pass


def fixture_tor_pids(fixture_tor: Path) -> list[int]:
    expected = str(fixture_tor).lower()
    cmd = (
        "try { Get-CimInstance Win32_Process -Filter \"Name = 'tor.exe'\" | "
        "Select-Object ProcessId,ExecutablePath | ConvertTo-Json -Compress } "
        "catch { [Console]::Error.WriteLine($_.Exception.Message); exit 1 }; exit 0"
    )
    proc = subprocess.run(
        ['powershell.exe', '-NoProfile', '-NonInteractive', '-Command', cmd],
        capture_output=True, text=True, encoding='utf-8', errors='replace', timeout=30,
    )
    if proc.returncode != 0:
        raise RuntimeError(f'Prozessabfrage fehlgeschlagen: {proc.stderr.strip()[:200]}')
    if not proc.stdout.strip():
        return []
    data = json.loads(proc.stdout)
    procs = data if isinstance(data, list) else [data]
    return [
        int(p['ProcessId'])
        for p in procs
        if (p.get('ExecutablePath') or '').lower() == expected
    ]


def port_bindable(port: int) -> bool:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        try:
            s.bind(('127.0.0.1', port))
            return True
        except OSError:
            return False


def read_socks_log(log_dir: Path) -> list[tuple[int, str, int]]:
    p = log_dir / 'fixture-socks.log'
    if not p.exists():
        return []
    entries = []
    for line in p.read_text(encoding='utf-8', errors='replace').splitlines():
        if not line.strip():
            continue
        parts = line.split('\t')
        assert len(parts) == 3, f'Verknotete SOCKS-Logzeile im Fixture: {line!r}'
        entries.append((int(parts[0]), parts[1], int(parts[2])))
    return entries


def eval_json(env: dict, port: str, expr: str):
    for attempt in range(10):
        try:
            raw = run_cli(env, port, 'eval', expr, timeout=30)
            return json.loads(raw)
        except RuntimeError as exc:
            if 'Inspected target navigated or closed' in str(exc) and attempt < 9:
                time.sleep(0.25)
                continue
            raise


def cleanup_best_effort(env: dict, port: str, fixture_tor: Path) -> None:
    """Never-fail-Aufraeumung (ueberschreibt nie eine urspruengliche Test-Exception)."""
    try:
        run_cli(env, port, 'down', timeout=30)
    except Exception:
        pass
    try:
        for pid in fixture_tor_pids(fixture_tor):
            subprocess.run(['taskkill.exe', '/F', '/PID', str(pid)], capture_output=True, timeout=15)
    except Exception:
        pass


def start_tor_fixture_session(env_base: dict, fixture_runtime: Path, fixture_log_dir: Path, label: str) -> tuple[dict, str, Path]:
    env = dict(env_base)
    env['OXYD_TOR_RUNTIME'] = str(fixture_runtime)
    env['OXYD_TOR_NO_DOWNLOAD'] = '1'
    env['OXYD_TOR_TRANSPORT'] = 'direct'
    env['OXYD_TOR_FIXTURE_DIR'] = str(fixture_log_dir)
    port = free_port()
    try:
        out = run_cli(env, port, 'up', '--tor', '--bundle', str(BUNDLE), timeout=90)
        print(f'[{label}] up: {out.splitlines()[0] if out else "ok"}', flush=True)
        deadline = time.monotonic() + 20
        status = ''
        while time.monotonic() < deadline:
            status = run_cli(env, port, 'tor', 'status')
            if '100%' in status:
                break
            if 'getrennt' in status or 'gesperrt' in status or 'fehlgeschlagen' in status:
                raise RuntimeError(f'Tor-Fixture-Sitzung abgebrochen: {status}')
            time.sleep(0.2)
        else:
            raise RuntimeError(f'Kein Bootstrap 100% mit Fixture: {status!r}')
        assert status.startswith('Tor · bereit'), f'Unerwarteter Status: {status!r}'
        session_file = daemon_dir_for(env, port) / 'tor-status.session'
        session_dir = Path(session_file.read_text(encoding='utf-8').strip())
        transport_label = (session_dir / 'transport').read_text(encoding='utf-8').strip()
        assert transport_label == 'direct', f'transport-Datei: {transport_label!r}'
        return env, port, session_dir
    except Exception:
        show_logs(env, port)
        cleanup_best_effort(env, port, fixture_runtime / 'tor.exe')
        raise


def socks_port_from_log(session_dir: Path) -> int:
    log_text = (session_dir / 'tor.log').read_text(encoding='utf-8', errors='replace')
    matches = SOCKS_LOG_RE.findall(log_text)
    assert matches, f'Kein SOCKS-Listener im Oxyd-tor.log gefunden: {log_text[-400:]}'
    return int(matches[-1])


def phase1_routing_and_control(env_base: dict, fixture_runtime: Path, root_tmp: Path) -> None:
    label = 'Phase 1 Routing/Control'
    fixture_log_dir = root_tmp / 'phase1-fixture-logs'
    fixture_log_dir.mkdir(parents=True, exist_ok=True)
    decoy = DecoyServer()
    threading.Thread(target=decoy.serve_forever, daemon=True).start()
    decoy_port = decoy.server_address[1]
    env, port, session_dir = None, None, None
    fixture_tor = fixture_runtime / 'tor.exe'
    try:
        env, port, session_dir = start_tor_fixture_session(
            env_base, fixture_runtime, fixture_log_dir, label
        )
        print(f'[{label}] OK: Bootstrap 100% ueber Oxyd-Stdout-Parser, transport=direct', flush=True)

        pids = fixture_tor_pids(fixture_tor)
        assert len(pids) == 1, f'Erwartete genau 1 eigene Fixture-tor.exe, gefunden: {pids}'
        print(f'[{label}] OK: Eigene Fixture-tor.exe laeuft ({fixture_tor}, PID {pids[0]})', flush=True)

        # Control-Protokoll: Cookie-Auth strikt, tor info und tor newnym ueber die CLI.
        ctrl_port = socks_control_port(session_dir)
        cookie_hex = (session_dir / 'control_auth_cookie').read_bytes().hex()
        bad_replies = control_roundtrip(ctrl_port, f'AUTHENTICATE {"00" * 32}', 'GETINFO version')
        assert bad_replies[0].startswith('515'), f'Falscher Cookie wurde nicht abgelehnt: {bad_replies!r}'
        assert bad_replies[1].startswith('514'), f'GETINFO nach falscher Auth nicht gesperrt: {bad_replies!r}'
        good_replies = control_roundtrip(ctrl_port, f'AUTHENTICATE {cookie_hex}', 'GETINFO version')
        assert good_replies[0].startswith('250') and good_replies[1].startswith('250-version='), (
            f'Gueltiger Cookie abgelehnt oder GETINFO falsch: {good_replies!r}'
        )
        print(f'[{label}] OK: Control-Cookie-Auth (falsch -> 515, echt -> 250)', flush=True)

        info = json.loads(run_cli(env, port, 'tor', 'info'))
        assert info.get('ok') is True and info.get('bootstrap_percent') == 100, f'tor info: {info}'
        assert info.get('version') == '0.4.9.18-offline-fixture', f'tor version: {info}'
        assert run_cli(env, port, 'tor', 'newnym') == 'ok', 'tor newnym meldete nicht ok'
        newnym_log = fixture_log_dir / 'fixture-newnym.log'
        assert newnym_log.is_file() and len(newnym_log.read_text(encoding='utf-8').splitlines()) == 1, (
            'NEWNYM wurde nicht im Fixture angekommen (1 Eintrag erwartet)'
        )
        print(f'[{label}] OK: tor info (Bootstrap 100%) und tor newnym via Cookie-Auth', flush=True)

        # 1) .onion im Tor-Modus per HTTP ueber SOCKS5 (ATYP=3 / Domainname).
        run_cli(env, port, 'goto', f'http://{ONION_HOST}/onion-page')
        page = eval_json(
            env, port,
            'JSON.stringify({host: location.hostname, '
            'status: performance.getEntriesByType("navigation")[0]?.responseStatus || 0, '
            'marker: document.getElementById("fixture")?.innerText || ""})',
        )
        assert page['host'] == ONION_HOST and page['status'] == 200, f'onion-Navigation: {page}'
        assert f'FIXTURE-OK host={ONION_HOST} port=80 atyp=3' in page['marker'], f'Marker: {page}'
        socks = read_socks_log(fixture_log_dir)
        assert (3, ONION_HOST, 80) in socks, f'onion nicht als Domain-SOCKS-CONNECT gesehen: {socks}'
        print(f'[{label}] OK: .onion-Seite per HTTP mit HTTP 200 ueber SOCKS5 (ATYP=DOMAINNAME)', flush=True)

        # 2) Nicht existierende .invalid-Domain: lokales DNS ist MAP * ~NOTFOUND,
        #    sie darf nur remote per SOCKS5 (ATYP=3) angefragt werden.
        before_dns = len(socks)
        dns_url = 'http://offline-tor-check.invalid/plain'
        nav_err = None
        try:
            run_cli(env, port, 'goto', dns_url, timeout=30)
        except RuntimeError as exc:
            nav_err = str(exc)
        socks_after_dns = read_socks_log(fixture_log_dir)
        dns_entries = [
            e for e in socks_after_dns[before_dns:]
            if e[1] == 'offline-tor-check.invalid' and e[0] == 3
        ]
        assert dns_entries, (
            f'.invalid-Hostname nicht per SOCKS5 ATYP=DOMAINNAME angefragt '
            f'(Lokales DNS waere ein Leak!): neue Eintraege={socks_after_dns[before_dns:]}, '
            f'goto={nav_err!r}'
        )
        if nav_err is None:
            body_text = run_cli(env, port, 'eval', 'document.getElementById("fixture")?.innerText || ""')
            assert 'FIXTURE-OK host=offline-tor-check.invalid' in body_text, body_text
            print(f'[{label}] OK: .invalid-Domain remote per SOCKS5 aufgeloest und geladen ({dns_entries})', flush=True)
        else:
            # Falls Chromium HTTPS-Upgrades auf :443 erzwingt, steht trotzdem der
            # SOCKS-CONNECT mit ATYP=3 im Log (kein lokales DNS, keine Direktverbindung).
            print(f'[{label}] OK: .invalid-Domain remote per SOCKS5 angefragt ({dns_entries}; Navigation endete mit: {nav_err[:100]})', flush=True)

        # 3) HTTPS-Verbindungswunsch auf :443 muss ebenfalls durch SOCKS gehen.
        #    Immer von einer sauber geladenen Fixture-Seite (nicht von chrome-error://),
        #    falls Schritt 2 durch HTTPS-Upgrades auf die Fehlerseite gelaufen ist.
        run_cli(env, port, 'goto', f'http://{ONION_HOST}/clean-origin')
        before_https = len(read_socks_log(fixture_log_dir))
        https_probe = eval_json(
            env, port,
            '(async () => { try { await fetch("https://secure-offline-check.invalid/api"); '
            'return JSON.stringify({result: "ok"}); } catch (e) { return JSON.stringify({result: "err"}); } })()',
        )
        assert https_probe['result'] == 'err', 'HTTPS gegen Plain-HTTP-Fixture darf nicht erfolgreich sein'
        socks_after_https = read_socks_log(fixture_log_dir)
        assert (3, 'secure-offline-check.invalid', 443) in socks_after_https[before_https:], (
            f'HTTPS-Request ging nicht durch SOCKS5-Proxy: {socks_after_https[before_https:]}'
        )
        print(f'[{label}] OK: HTTPS-Anfrage auf :443 laeuft durch SOCKS5 (kein lokales DNS / Direktconnect)', flush=True)

        # 4) Loopback-Bypass-Schutz: 127.0.0.1 muss durch den Proxy gehen, nicht direkt.
        run_cli(env, port, 'goto', f'http://127.0.0.1:{decoy_port}/loopback-start')
        marker = run_cli(env, port, 'eval', 'document.getElementById("fixture")?.innerText || ""')
        # Chromium darf numerische IPs als ATYP=1 (IPv4) oder ATYP=3 ("127.0.0.1") schicken.
        assert f'FIXTURE-OK host=127.0.0.1 port={decoy_port} ' in marker, (
            f'127.0.0.1 lief nicht durch den SOCKS-Proxy (proxy-bypass-list verletzt?): {marker!r}'
        )
        assert decoy.hits == [], f'Koeder-HTTP-Server wurde direkt kontaktiert: {decoy.hits}'
        print(f'[{label}] OK: Loopback-Bypass-Schutz (<-loopback>): 127.0.0.1 laeuft via SOCKS, Koeder sieht 0 direkte Hits', flush=True)

        # 5) Proxy-Fehler schlaegt mit ERR_SOCKS_CONNECTION_FAILED fehl (kein Fallback).
        err = run_cli(env, port, 'goto', 'http://refused.invalid/probe', fail=True)
        assert 'ERR_SOCKS_CONNECTION_FAILED' in err, f'Erwartete ERR_SOCKS_CONNECTION_FAILED, bekam: {err!r}'
        assert decoy.hits == [], f'Koeder-Server nach Proxy-Fehler direkt kontaktiert: {decoy.hits}'
        print(f'[{label}] OK: SOCKS-Refused fuehrt zu ERR_SOCKS_CONNECTION_FAILED (kein Direkt-Fallback)', flush=True)

        # 6) WebRTC: trotz STUN-Angabe keine Reflexiv-IPs (srflx) ueber ungeschuetztes UDP.
        #    Vorher von der Chrome-Fehlerseite zurueck auf eine saubere Fixture-Seite.
        run_cli(env, port, 'goto', f'http://127.0.0.1:{decoy_port}/rtc-page')
        assert decoy.hits == [], f'Koeder-Server beim Laden der WebRTC-Seite direkt getroffen: {decoy.hits}'
        rtc = eval_json(
            env, port,
            '(async () => { if (typeof RTCPeerConnection === "undefined") throw new Error("RTCPeerConnection fehlt"); '
            'return await new Promise((resolve) => { const cands = []; '
            'const pc = new RTCPeerConnection({iceServers: [{urls: "stun:stun.invalid:3478"}]}); '
            'pc.onicecandidate = (e) => { if (e.candidate) cands.push(e.candidate.candidate); }; '
            'try { pc.createDataChannel("x"); pc.createOffer().then(o => pc.setLocalDescription(o)).catch(() => {}); } catch (e) {} '
            'setTimeout(() => { const n = cands.filter(c => c.includes(" typ srflx")).length; '
            'try { pc.close(); } catch (e) {} resolve(JSON.stringify({srflx: n})); }, 1200); }); })()',
        )
        assert rtc['srflx'] == 0, f'WebRTC srflx-Kandidaten trotz disable_non_proxied_udp gefunden: {rtc}'
        print(f'[{label}] OK: WebRTC ohne srflx-Leak ({rtc})', flush=True)

        # 7) Sauberes Beenden waehrend Tor laeuft.
        socks_port = socks_port_from_log(session_dir)
        run_cli(env, port, 'down', timeout=45)
        wait_fixture_gone(fixture_tor)
        assert not session_dir.exists(), f'Temp-Profil nach down nicht geloescht: {session_dir}'
        free_deadline = time.monotonic() + 5
        while time.monotonic() < free_deadline and not port_bindable(socks_port):
            time.sleep(0.1)
        assert port_bindable(socks_port), f'SOCKS-Port {socks_port} nach down noch belegt'
        assert decoy.hits == [], f'Koeder-Server ueber gesamte Phase 1 direkt getroffen: {decoy.hits}'
        print(f'[{label}] OK: down beendet Fixture-tor.exe, loescht Temp-Profil und gibt SOCKS-Port frei', flush=True)
    except Exception as exc:
        print(f'FEHLER in Phase 1: {exc}', file=sys.stderr)
        if env and port:
            show_logs(env, port)
        raise
    finally:
        if env is not None and port is not None:
            cleanup_best_effort(env, port, fixture_tor)
        decoy.shutdown()
        decoy.server_close()


def phase2_fail_closed(env_base: dict, fixture_runtime: Path, root_tmp: Path) -> None:
    label = 'Phase 2 Fail-closed'
    fixture_log_dir = root_tmp / 'phase2-fixture-logs'
    fixture_log_dir.mkdir(parents=True, exist_ok=True)
    decoy = DecoyServer()
    threading.Thread(target=decoy.serve_forever, daemon=True).start()
    decoy_port = decoy.server_address[1]
    env, port, session_dir = None, None, None
    fixture_tor = fixture_runtime / 'tor.exe'
    try:
        env, port, session_dir = start_tor_fixture_session(
            env_base, fixture_runtime, fixture_log_dir, label
        )
        # Vor dem Kill: Same-Origin-fetch von der geladenen Fixture-Seite laeuft durch SOCKS.
        run_cli(env, port, 'goto', f'http://127.0.0.1:{decoy_port}/before-kill')
        pre = eval_json(
            env, port,
            f'(async () => {{ try {{ const r = await fetch("http://127.0.0.1:{decoy_port}/pre-api"); '
            'return JSON.stringify({ok: r.status === 200}); } catch (e) { return JSON.stringify({ok: false}); } })()',
        )
        assert pre['ok'] is True, f'Same-Origin-fetch vor Kill lief nicht durch Fixture: {pre}'
        assert decoy.hits == [], f'Koeder-Server vor Kill direkt getroffen: {decoy.hits}'

        socks_port = socks_port_from_log(session_dir)
        pids = fixture_tor_pids(fixture_tor)
        assert pids, 'Fixture-tor.exe zum Killen nicht gefunden'
        for pid in pids:
            subprocess.run(['taskkill.exe', '/F', '/PID', str(pid)], capture_output=True, timeout=20, check=True)

        closed_file = session_dir / 'status.closed'
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and not closed_file.exists():
            time.sleep(0.1)
        assert closed_file.exists(), 'status.closed nach Kill von tor.exe nicht erschienen'
        status_deadline = time.monotonic() + 5
        while time.monotonic() < status_deadline:
            status = run_cli(env, port, 'tor', 'status')
            if 'getrennt' in status and 'gesperrt' in status:
                break
            time.sleep(0.1)
        else:
            raise AssertionError(f'tor status nicht auf getrennt/gesperrt: {status!r}')
        print(f'[{label}] OK: Nach hartem Kill: status.closed + Status "{status}"', flush=True)

        # Port-Rebinding-Guard und SOCKS-Handshake-Sperre.
        probe_deadline = time.monotonic() + 2.0
        while time.monotonic() < probe_deadline:
            assert not port_bindable(socks_port), f'Guard-Port {socks_port} wurde frei (Rebinding moeglich!)'
            time.sleep(0.1)
        try:
            with socket.create_connection(('127.0.0.1', socks_port), timeout=2) as s:
                s.settimeout(2)
                s.sendall(b'\x05\x01\x00')
                data = s.recv(2)
                assert data != b'\x05\x00', 'Guard-Port nahm SOCKS5-Handshake an!'
        except (OSError, TimeoutError):
            pass
        assert not port_bindable(socks_port), 'Guard-Port nach Probe wieder frei'
        print(f'[{label}] OK: SOCKS-Port {socks_port} bleibt 2 s durchgehend im Guard und beantwortet kein SOCKS', flush=True)

        # Browser-Lockdown: goto (http + https) muss sofort mit ERR_ABORTED aus
        # Oxyds eigener Sperre abbrechen (nicht mit Proxy-Fehler).
        assert decoy.hits == []
        for url in (f'http://127.0.0.1:{decoy_port}/after-kill', 'https://offline-tor-check.invalid/after-kill'):
            t0 = time.monotonic()
            try:
                err = run_cli(env, port, 'goto', url, fail=True, timeout=20)
            except subprocess.TimeoutExpired as exc:
                raise AssertionError(f'Navigation nach Tor-Tod hing im Timeout statt ERR_ABORTED: {url}') from exc
            elapsed = time.monotonic() - t0
            assert 'ERR_ABORTED' in err, f'{url} nicht mit ERR_ABORTED abgebrochen: {err!r}'
            assert elapsed < 10, f'Lockdown zu langsam ({elapsed:.1f}s) fuer {url}'
            print(f'[{label}] OK: goto {url} -> net::ERR_ABORTED in {elapsed:.2f}s', flush=True)

        # fetch (http/https) und WebSocket (ws/wss) duerfen ebenfalls nichts erreichen.
        net_probe = eval_json(
            env, port,
            f'(async () => {{ const out = {{}}; '
            f'try {{ await fetch("http://127.0.0.1:{decoy_port}/fetch-http"); out.http = "OK"; }} catch (e) {{ out.http = "ERR"; }} '
            'try { await fetch("https://offline-tor-check.invalid/fetch-https"); out.https = "OK"; } catch (e) { out.https = "ERR"; } '
            f'const wsCheck = (u) => new Promise((resolve) => {{ const t = setTimeout(() => resolve("TIMEOUT"), 2000); '
            'try { const ws = new WebSocket(u); ws.onopen = () => { clearTimeout(t); ws.close(); resolve("OPEN"); }; '
            'ws.onerror = () => {}; ws.onclose = () => { clearTimeout(t); resolve("CLOSED"); }; } '
            'catch (e) { clearTimeout(t); resolve("THROW"); } }); '
            f'out.ws = await wsCheck("ws://127.0.0.1:{decoy_port}/ws"); '
            'out.wss = await wsCheck("wss://offline-tor-check.invalid/ws"); '
            'return JSON.stringify(out); })()',
        )
        assert net_probe['http'] == 'ERR' and net_probe['https'] == 'ERR', (
            f'fetch(http/https) nach Tor-Tod nicht blockiert: {net_probe}'
        )
        assert net_probe['ws'] in ('CLOSED', 'THROW') and net_probe['wss'] in ('CLOSED', 'THROW'), (
            f'WebSocket(ws/wss) nach Tor-Tod nicht aktiv geschlossen/blockiert: {net_probe}'
        )

        # 1 s beobachten, dass keinerlei Verbindung am lokalen Koeder-Server ankommt.
        time.sleep(1.0)
        assert decoy.hits == [], f'Koeder-Server nach Tor-Tod direkt kontaktiert: {decoy.hits}'
        print(f'[{label}] OK: fetch(http/https) schlagen fehl, WebSocket(ws/wss) sofort geschlossen, 0 Koeder-Treffer ({net_probe})', flush=True)

        # Aufraeumen: down gibt den Guard-Port frei.
        run_cli(env, port, 'down', timeout=45)
        wait_fixture_gone(fixture_tor)
        free_deadline = time.monotonic() + 5
        while time.monotonic() < free_deadline and not port_bindable(socks_port):
            time.sleep(0.1)
        assert port_bindable(socks_port), f'Guard-SOCKS-Port {socks_port} nach down nicht freigegeben'
        assert not session_dir.exists(), f'Temp-Profil nach down nicht geloescht: {session_dir}'
        print(f'[{label}] OK: Nach down ist Guard-Port wieder frei und Temp-Profil entfernt', flush=True)
    except Exception as exc:
        print(f'FEHLER in Phase 2: {exc}', file=sys.stderr)
        if env and port:
            show_logs(env, port)
        raise
    finally:
        if env is not None and port is not None:
            cleanup_best_effort(env, port, fixture_tor)
        decoy.shutdown()
        decoy.server_close()


def wait_fixture_gone(fixture_tor: Path) -> None:
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        if not fixture_tor_pids(fixture_tor):
            return
        time.sleep(0.25)
    raise AssertionError(f'Fixture-tor.exe laeuft nach down noch: {fixture_tor_pids(fixture_tor)}')


def socks_control_port(session_dir: Path) -> int:
    text = (session_dir / 'control_port').read_text(encoding='utf-8')
    for line in text.splitlines():
        if line.startswith('PORT=') and ':' in line:
            return int(line.rsplit(':', 1)[1].strip())
    raise AssertionError(f'Kein PORT= in control_port: {text!r}')


def control_roundtrip(port: int, *commands: str) -> list[str]:
    """Liest pro Befehl eine vollstaendige Tor-Control-Antwort (inkl. Multiline)."""
    with socket.create_connection(('127.0.0.1', port), timeout=5) as s:
        s.settimeout(5)
        reader = s.makefile('rb')
        replies: list[str] = []
        try:
            for cmd in commands:
                s.sendall((cmd + '\r\n').encode('ascii'))
                lines: list[str] = []
                while True:
                    raw = reader.readline()
                    if not raw:
                        break
                    line = raw.decode('utf-8', errors='replace').rstrip('\r\n')
                    lines.append(line)
                    if len(line) < 4 or line[3] == ' ':
                        break
                    if line[3] == '+':
                        while True:
                            data_raw = reader.readline()
                            if not data_raw:
                                break
                            data_line = data_raw.decode('utf-8', errors='replace').rstrip('\r\n')
                            lines.append(data_line)
                            if data_line == '.':
                                break
                replies.append('\n'.join(lines))
        finally:
            reader.close()
        return replies


def main() -> int:
    if not FIXTURE_EXE.is_file():
        print(
            f'Fehlt: {FIXTURE_EXE}\nBitte zuerst bauen: scripts\\build-win.ps1 oder cargo build --release -p oxyd-cli',
            file=sys.stderr,
        )
        return 2
    if not (BUNDLE / 'oxyd.exe').is_file():
        print(f'Bundle fehlt: {BUNDLE} (zuerst scripts\\build-win.ps1 ausfuehren)', file=sys.stderr)
        return 2

    with ExitStack() as stack:
        tmp = Path(stack.enter_context(tempfile.TemporaryDirectory(ignore_cleanup_errors=True)))
        env_base = prepare_env(tmp / 'env')
        fixture_runtime = tmp / 'fixture-runtime'
        fixture_runtime.mkdir(parents=True, exist_ok=True)
        fixture_tor = fixture_runtime / 'tor.exe'
        fixture_tor.write_bytes(FIXTURE_EXE.read_bytes())

        phase1_routing_and_control(env_base, fixture_runtime, tmp)
        phase2_fail_closed(env_base, fixture_runtime, tmp)

    print('\nTOR-OFFLINE-TEST KOMPLETT GRUEN (kein externes Netz, kein echtes tor.exe noetig)')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
