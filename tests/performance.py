"""Optionaler Windows-Desktop-Benchmark (psutil). Kein SendInput, nur lokale Seiten."""
import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import tempfile
import threading
import time
from urllib.request import urlopen

import psutil

from desktop import Browser, cdp_eval, cdp_request, main_windows_for_pid, user_tabs
from desktop import leftover_test_processes
from offline_env import BUNDLE, prepare_env


class Fixture(BaseHTTPRequestHandler):
    page = (b'<!doctype html><meta charset=utf-8><title>Oxyd benchmark</title>'
            b'<link rel="icon" href="data:,"><main>' +
            b'<article><h2>Oxyd</h2><p>Lokale Testseite ohne externe Inhalte.</p></article>' * 100 +
            b'</main>')

    def do_GET(self):
        self.send_response(200)
        self.send_header('Content-Type', 'text/html; charset=utf-8')
        self.send_header('Content-Length', str(len(self.page)))
        self.end_headers()
        self.wfile.write(self.page)

    def log_message(self, *args):
        pass


def until(browser, label, check):
    deadline = time.monotonic() + 20
    error = None
    while time.monotonic() < deadline:
        if browser.proc.poll() is not None:
            raise RuntimeError(f'Oxyd beendet: {browser.proc.returncode}')
        try:
            if value := check():
                return value
        except (OSError, RuntimeError, ValueError) as exc:
            error = exc
        time.sleep(0.03)
    raise TimeoutError(label) from error


def ready(browser):
    if main_windows_for_pid(browser.proc.pid):
        for tab in user_tabs(browser.port):
            if tab['title'] == 'Oxyd' and cdp_eval(tab['webSocketDebuggerUrl'],
                                                   'document.readyState === "complete"'):
                return tab


def loaded(browser, url):
    for tab in user_tabs(browser.port):
        if tab['url'] == url and cdp_eval(tab['webSocketDebuggerUrl'],
                'document.readyState === "complete" && document.querySelectorAll("article").length === 100'):
            return tab


def verify(browser, expected):
    tabs = user_tabs(browser.port)
    if {t['id']: t['url'] for t in tabs} != expected:
        raise RuntimeError(f'Unerwartete Tabs: {len(tabs)} statt {len(expected)} oder falsche URL')
    for tab in tabs:
        if not cdp_eval(tab['webSocketDebuggerUrl'], 'document.querySelectorAll("article").length === 100'):
            raise RuntimeError(f'Tab nicht bereit: {tab["id"]}')


def snapshot(root, seen):
    cpu = {}
    private = 0
    for p in [root, *root.children(recursive=True)]:
        try:
            times = p.cpu_times()
            mem = p.memory_info().private
        except psutil.NoSuchProcess:
            if p == root:
                raise
            continue
        seen.add(p)
        cpu[p] = times.user + times.system
        private += mem
    return cpu, private / 2**20


def sample(browser, expected, root, seen, phase, seconds, retries=2):
    verify(browser, expected)
    time.sleep(2)
    before, initial = snapshot(root, seen)
    start = time.perf_counter()
    time.sleep(seconds)
    after, private = snapshot(root, seen)
    elapsed = time.perf_counter() - start
    if before.keys() != after.keys():
        verify(browser, expected)
        print(f'{phase}: {len(before)} -> {len(after)} Prozesse, '
              f'beendet: {len(before.keys() - after.keys())}, neu: {len(after.keys() - before.keys())}')
        if retries:
            return sample(browser, expected, root, seen, phase, seconds, retries - 1)
        raise RuntimeError(f'Prozesswechsel während {phase}; CPU-Messung nicht vergleichbar')
    cpu = sum(after[p] - before[p] for p in after)
    verify(browser, expected)
    row = dict(phase=phase, retries=2 - retries, tabs=len(expected), processes=len(after), seconds=round(elapsed, 3),
               cpu_core_pct=round(100 * cpu / elapsed, 2), private_mib=round(private, 2),
               initial_private_mib=round(initial, 2))
    print(row, flush=True)
    return row


def exercise(browser, base, start, seen):
    home = until(browser, 'Startseite', lambda: ready(browser))
    startup = round(1000 * (time.perf_counter() - start), 1)
    print(f'Start: {startup} ms', flush=True)
    root = psutil.Process(browser.proc.pid)
    first = base + '/1'
    cdp_request(home['webSocketDebuggerUrl'], 'Page.navigate', {'url': first})
    active = until(browser, first, lambda: loaded(browser, first))
    expected = {active['id']: first}
    rows = []
    for count in (1, 10, 25, 50):
        for i in range(len(expected) + 1, count + 1):
            if psutil.virtual_memory().available < 1536 * 2**20:
                raise RuntimeError('Abbruch: weniger als 1,5 GiB RAM verfügbar')
            url = f'{base}/{i}'
            cdp_request(active['webSocketDebuggerUrl'], 'Runtime.evaluate', {
                'expression': f'void window.open({json.dumps(url)}, "_blank", "noopener")',
                'userGesture': True})
            active = until(browser, url, lambda: loaded(browser, url))
            if active['id'] in expected:
                raise RuntimeError('Bestehender Tab überschrieben')
            expected[active['id']] = url
        rows.append(sample(browser, expected, root, seen, 'load', 5))

    for tid in reversed(list(expected)[1:]):
        with urlopen(f'http://127.0.0.1:{browser.port}/json/close/{tid}', timeout=5) as response:
            response.read()
        until(browser, f'Schließen {tid}', lambda: all(t['id'] != tid for t in user_tabs(browser.port)))
        del expected[tid]
    rows.append(sample(browser, expected, root, seen, 'closed', 5))
    rows.append(sample(browser, expected, root, seen, 'idle', 30))
    return dict(startup_ms=startup, samples=rows)


def run(tmp, base):
    env = prepare_env(tmp)
    env.pop('OXYD_NO_ADBLOCK', None)
    env.update(USERPROFILE=str(tmp), TMPDIR=env['TEMP'], OXYD_PROFILE='benchmark')
    seen = set()
    started_after = time.time()
    browser = Browser(env, 'benchmark', extra_args=(
        '--disable-component-update', '--disable-background-networking'))
    try:
        result = exercise(browser, base, browser.launch_time, seen)
    finally:
        try:
            seen.update(psutil.Process(browser.proc.pid).children(recursive=True))
        except psutil.NoSuchProcess:
            pass
        finally:
            browser.close_clean()
        _, alive = psutil.wait_procs(seen, timeout=5)
        remaining = leftover_test_processes((BUNDLE / 'oxyd.exe').resolve(), started_after)
        if remaining:
            raise RuntimeError(f'Weitere Prozesse aus dem Testbundle: {remaining}')
        if alive or browser.proc.returncode != 0:
            raise RuntimeError(f'Exit {browser.proc.returncode}, Restprozesse: {alive}')
    return dict(result, exit_code=browser.proc.returncode, leftovers=[p.pid for p in alive])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--json', type=Path, help='Messwerte in neue Datei schreiben')
    args = parser.parse_args()
    if args.json and args.json.exists():
        parser.error('Ausgabedatei existiert bereits')
    with ThreadingHTTPServer(('127.0.0.1', 0), Fixture) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with tempfile.TemporaryDirectory(prefix='oxyd-perf-') as tmp:
                result = run(Path(tmp), f'http://127.0.0.1:{server.server_port}')
        finally:
            server.shutdown()
            thread.join()
    if args.json:
        with args.json.open('x', encoding='utf-8') as out:
            json.dump(result, out, indent=2)
    print('OK: sauber beendet, keine Restprozesse')


if __name__ == '__main__':
    main()
