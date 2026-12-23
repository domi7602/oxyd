"""Opt-in Live-Test des Tor-Modus unter Windows mit echtem tor.exe (Netzzugriff!).

Laeuft mit externem Netzwerk und ist deshalb nicht Teil der Offline-CI.
Phase 1 (frische, isolierte OXYD_TOR_RUNTIME):
  - On-Demand-Download durch Oxyd (gepinnte Version + SHA-256 + Entpacken).
  - Bootstrap bis 100 %, `tor info` und `tor newnym` per Cookie-Auth (Loopback-TCP).
  - `check.torproject.org/api/ip` mit `IsTor == true` (Exit-IP wird nie ausgegeben).
  - `.onion`-Seiten (mindestens ein Dienst HTTP 200 und Inhalt > 100 Zeichen).
  - Echtes Beenden aller Sitzungs-`tor.exe`-Prozesse durch `down`.
Phase 2 (frische Sitzung auf bereits vorhandener Runtime, kein zweiter Download):
  - Fail-closed + Schutz gegen SOCKS-Port-Rebinding: Nach hartem Kill von `tor.exe`
    setzt Oxyd `status.closed` und belegt den alten SOCKS-Port im Supervisor selbst.
    Ein externer `bind`-Versuch auf denselben Port muss deshalb ueber 2 Sekunden
    hinweg immer mit OSError scheitern. Zusaetzlich muss `goto` sofort mit
    `net::ERR_ABORTED` scheitern (nicht per Timeout und nicht erfolgreich). Nach
    `down` wird der Port wieder freigegeben und alle Prozesse sind beendet.

Aufruf (nach `scripts/build-win.ps1`):
    $env:PYTHONIOENCODING = "utf-8"
    python tests/tor_live.py
"""
from contextlib import ExitStack
import json
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import time

from offline_env import BUNDLE, CLI, free_port, prepare_env

ONION_CANDIDATES = (
    ('Tor Project', '2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid.onion', 'http'),
    ('DuckDuckGo', 'duckduckgogg42xjoc72x3sjasowoarfbgcmvfimaftt6twagswzczad.onion', 'https'),
)

SOCKS_LOG_RE = re.compile(r'Opened Socks listener connection \(ready\) on 127\.0\.0\.1:(\d+)')


def tor_procs_matching(needle: str) -> list[int]:
    if not needle:
        return []
    cmd = (
        "try { Get-CimInstance Win32_Process -Filter \"Name = 'tor.exe'\" | "
        "Select-Object ProcessId,CommandLine | ConvertTo-Json -Compress } "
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
        if p.get('CommandLine') and needle.lower() in p['CommandLine'].lower()
    ]


def run_cli(env: dict, port: str, *args, timeout: float = 90) -> str:
    proc = subprocess.run(
        [str(CLI), '--port', str(port), *args],
        env=env,
        cwd=str(Path(__file__).resolve().parents[1]),
        text=True,
        encoding='utf-8',
        errors='replace',
        capture_output=True,
        timeout=timeout,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"oxyd-cli {' '.join(args)} fehlgeschlagen: {proc.stderr.strip() or proc.stdout.strip()}")
    return proc.stdout.strip()


def daemon_dir_for(env: dict, port: str) -> Path:
    base = Path(env['LOCALAPPDATA']) / 'Oxyd' / 'cache'
    if int(port) == 9222:
        return base / 'daemon'
    return base / 'instances' / str(port) / 'daemon'


def show_logs(env: dict, port: str) -> None:
    daemon_dir = daemon_dir_for(env, port)
    for name in ('session.log', 'browser.log', 'tor-status'):
        p = daemon_dir / name
        if p.exists():
            try:
                lines = p.read_text(encoding='utf-8', errors='replace').splitlines()
                print(f'--- {name} (letzte 40 Zeilen) ---\n' + '\n'.join(lines[-40:]), file=sys.stderr)
            except OSError:
                pass


def start_session(env_base: dict, runtime: Path, label: str) -> tuple[dict, str, Path]:
    env = dict(env_base)
    env['OXYD_TOR_RUNTIME'] = str(runtime)
    env.pop('OXYD_TOR_NO_DOWNLOAD', None)
    env['OXYD_TOR_TRANSPORT'] = 'direct'  # reproduzierbar, kein Erbe aus Host-Shell
    port = free_port()
    session_dir: Path | None = None
    try:
        print(f'[{label}] Starte Tor-Sitzung (Runtime {runtime}, Port {port})...', flush=True)
        out = run_cli(env, port, 'up', '--tor', '--bundle', str(BUNDLE), timeout=300)
        print(f'[{label}] up: {out.splitlines()[0] if out else "ok"}', flush=True)

        deadline = time.monotonic() + 180
        last = ''
        while time.monotonic() < deadline:
            status = run_cli(env, port, 'tor', 'status')
            if status != last:
                print(f'[{label}] tor status: {status}', flush=True)
                last = status
            if '100%' in status:
                break
            if 'getrennt' in status or 'gesperrt' in status or 'fehlgeschlagen' in status:
                raise RuntimeError(f'Tor-Sitzung abgebrochen: {status}')
            time.sleep(2)
        else:
            raise RuntimeError(f'Timeout beim Tor-Bootstrap, letzter Status: {last}')

        session_file = daemon_dir_for(env, port) / 'tor-status.session'
        session_dir = Path(session_file.read_text(encoding='utf-8').strip())
        return env, port, session_dir
    except Exception:
        show_logs(env, port)
        try:
            session_file = daemon_dir_for(env, port) / 'tor-status.session'
            if session_dir is None and session_file.exists():
                session_dir = Path(session_file.read_text(encoding='utf-8').strip())
        except Exception:
            pass
        cleanup_port(env, port, session_dir)
        raise


def safe_down_and_verify(env: dict, port: str, session_dir: Path) -> None:
    try:
        run_cli(env, port, 'down', timeout=60)
    except Exception as e:
        print(f'Warnung beim down: {e}', file=sys.stderr)
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        if not tor_procs_matching(str(session_dir)):
            return
        time.sleep(0.5)
    raise RuntimeError(f'tor.exe-Prozesse nach down nicht beendet (Sitzung {session_dir})')


def cleanup_port(env: dict, port: str, session_dir: Path | None) -> None:
    """Best-effort-Aufraeumung im Fehlerfall, wirft niemals eine Exception."""
    try:
        run_cli(env, port, 'down', timeout=30)
    except Exception:
        pass
    try:
        if session_dir is not None:
            for pid in tor_procs_matching(str(session_dir)):
                subprocess.run(['taskkill.exe', '/F', '/PID', str(pid)], capture_output=True, timeout=15)
    except Exception:
        pass


def check_is_tor(env: dict, port: str) -> bool:
    run_cli(env, port, 'goto', 'https://check.torproject.org/api/ip')
    return run_cli(
        env, port, 'eval',
        'location.origin === "https://check.torproject.org" && JSON.parse(document.body.innerText).IsTor === true',
    ) == 'true'


def phase1(env_base: dict, runtime: Path) -> None:
    env, port, session_dir = None, None, None
    try:
        env, port, session_dir = start_session(env_base, runtime, 'Phase 1')
        assert (runtime / 'tor.exe').is_file(), f'tor.exe fehlt nach Download in {runtime}'
        assert (runtime / 'pluggable_transports' / 'lyrebird.exe').is_file(), 'lyrebird.exe fehlt in Runtime'
        print('OK: On-Demand-Download und SHA-256-gepruefte Tor-Runtime liegt vor', flush=True)

        info = json.loads(run_cli(env, port, 'tor', 'info'))
        assert info.get('bootstrap_percent') == 100 and info.get('version'), f'tor info unvollstaendig: {info}'
        print(f"OK: tor info via Cookie-Auth (Tor {info['version']}, bootstrap_percent=100)", flush=True)

        pids = tor_procs_matching(str(session_dir))
        assert pids, f'Kein tor.exe-Prozess der eigenen Sitzung gefunden ({session_dir})'
        print(f'OK: eigener tor.exe-Prozess laeuft (PID(s): {pids})', flush=True)

        assert check_is_tor(env, port), 'check.torproject.org meldet IsTor nicht als true'
        print('OK: check.torproject.org/api/ip meldet IsTor=true', flush=True)

        onion_ok: list[str] = []
        onion_fails: list[str] = []
        for label, host, scheme in ONION_CANDIDATES:
            url = f'{scheme}://{host}/'
            try:
                run_cli(env, port, 'goto', url, timeout=90)
                raw = run_cli(
                    env, port, 'eval',
                    '[location.hostname, performance.getEntriesByType("navigation")[0]?.responseStatus || 0, document.body?.innerText.length || 0]',
                )
                hname, status_code, size = json.loads(raw)
                ok = str(hname) in (host, 'www.' + host) and int(status_code) == 200 and int(size) > 100
                print(f'.onion {label}: host={hname}, HTTP {status_code}, {size} Zeichen -> ok={ok}', flush=True)
                if ok:
                    onion_ok.append(label)
                else:
                    onion_fails.append(label)
            except (RuntimeError, ValueError, subprocess.TimeoutExpired) as exc:
                msg = str(exc).replace('\n', ' ')[:160]
                print(f'.onion {label}: fehlgeschlagen ({msg})', flush=True)
                onion_fails.append(label)
        assert onion_ok, f'Keine .onion-Seite geladen (Fehler: {onion_fails})'
        print(f"OK: .onion-Routing funktioniert ({', '.join(onion_ok)})", flush=True)

        assert run_cli(env, port, 'tor', 'newnym') == 'ok', 'newnym meldete nicht ok'
        time.sleep(3)
        assert check_is_tor(env, port), 'Nach NEWNYM kein Tor-Routing mehr'
        print('OK: tor newnym (Cookie-Auth SIGNAL NEWNYM) und IsTor=true danach', flush=True)

        # Echtes Shutdown-Verhalten pruefen (Tor laeuft noch und wird durch down beendet).
        safe_down_and_verify(env, port, session_dir)
        print('OK: down beendet alle tor.exe-Prozesse der Sitzung ohne Reste', flush=True)
    except Exception as exc:
        print(f'FEHLER in Phase 1: {exc}', file=sys.stderr)
        if env and port:
            show_logs(env, port)
            cleanup_port(env, port, session_dir)
        raise


def port_bindable(port: int) -> bool:
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    try:
        s.bind(('127.0.0.1', port))
        return True
    except OSError:
        return False
    finally:
        s.close()


def phase2(env_base: dict, runtime: Path) -> None:
    env, port, session_dir = None, None, None
    try:
        assert (runtime / 'tor.exe').is_file(), 'Runtime aus Phase 1 fehlt fuer Phase 2'
        env, port, session_dir = start_session(env_base, runtime, 'Phase 2')
        log_text = (session_dir / 'tor.log').read_text(encoding='utf-8', errors='replace')
        matches = SOCKS_LOG_RE.findall(log_text)
        assert matches, f'Kein SOCKS-Listener in tor.log gefunden: {log_text[-500:]}'
        socks_port = int(matches[-1])
        print(f'[Phase 2] SOCKS-Port der eigenen Tor-Instanz: {socks_port} (Runtime bereits vorhanden)', flush=True)

        own_pids = tor_procs_matching(str(session_dir))
        assert own_pids, 'Kein eigener tor.exe-Prozess zum Kill-Test gefunden'
        for pid in own_pids:
            subprocess.run(['taskkill.exe', '/F', '/PID', str(pid)], capture_output=True, timeout=20, check=True)

        # Warten, bis Oxyd den Tod von tor.exe im Log bemerkt (status.closed).
        closed_file = session_dir / 'status.closed'
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and not closed_file.exists():
            time.sleep(0.2)
        assert closed_file.exists(), f'Oxyd hat den Tod von tor.exe nicht erkannt ({closed_file} fehlt)'

        # 2 Sekunden lang versuchen, den freigewordenen Port als Fremder zu uebernehmen.
        # Erwartung: Oxyds Guard-Listener haelt ihn durchgehend belegt.
        probe_deadline = time.monotonic() + 2.0
        while time.monotonic() < probe_deadline:
            assert not port_bindable(socks_port), (
                f'Port-Rebinding moeglich: Fremder Socket konnte SOCKS-Port {socks_port} binden!'
            )
            time.sleep(0.1)
        print(f'OK: Port-Rebinding verhindert (SOCKS-Port {socks_port} bleibt von Oxyd geblockt)', flush=True)

        # Frische Navigation muss von Oxyds Netzwerkfilter sofort mit ERR_ABORTED abgebrochen
        # werden (kein erfolgreicher Request und kein haengender Timeout).
        t0 = time.monotonic()
        try:
            result = run_cli(
                env, port, 'goto',
                f'https://check.torproject.org/api/ip?rebinding={int(time.time())}',
                timeout=20,
            )
            raise AssertionError(f'Navigation lief nach Tor-Tod noch durch: {result[:80]}')
        except RuntimeError as exc:
            blocked_reason = str(exc)
        except subprocess.TimeoutExpired as exc:
            raise AssertionError('Navigation blockierte durch Timeout statt sofortiger Sperre') from exc
        elapsed = time.monotonic() - t0
        assert 'ERR_ABORTED' in blocked_reason, (
            f'Navigation nicht mit ERR_ABORTED (Oxyd-Sperre) beendet: {blocked_reason}'
        )
        print(f'OK: Fail-closed durch Oxyd-Lockdown ({elapsed:.1f}s -> net::ERR_ABORTED)', flush=True)

        safe_down_and_verify(env, port, session_dir)
        # Nach sauberem Ende muss Oxyd den Guard-Socket wieder freigegeben haben.
        free_deadline = time.monotonic() + 5
        while time.monotonic() < free_deadline and not port_bindable(socks_port):
            time.sleep(0.2)
        assert port_bindable(socks_port), f'Alter SOCKS-Port {socks_port} nach down noch belegt!'
        print('OK: Nach down sind alle tor.exe-Prozesse der Sitzung beendet und der Guard-Port wieder frei', flush=True)
    except Exception as exc:
        print(f'FEHLER in Phase 2: {exc}', file=sys.stderr)
        if env and port:
            show_logs(env, port)
            cleanup_port(env, port, session_dir)
        raise


def main() -> int:
    with ExitStack() as stack:
        tmp = Path(stack.enter_context(tempfile.TemporaryDirectory(ignore_cleanup_errors=True)))
        env_base = prepare_env(tmp)
        runtime = Path(env_base['LOCALAPPDATA']) / 'tor-runtime'
        try:
            phase1(env_base, runtime)
            phase2(env_base, runtime)
        except Exception:
            return 1
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
