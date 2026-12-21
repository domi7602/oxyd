"""Opt-in live Tor check. Uses a fresh Oxyd session; never prints the exit IP."""
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
CLI = ROOT / 'target/release/oxyd-cli'
TOR = '2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid.onion'
NYT = 'nytimesn7cgmftshazwhfgzm37qxb44r64ytbb2dj3x62d2lljsciiyd.onion'


def check(tmp):
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = str(sock.getsockname()[1])
    runtime = os.environ.get('OXYD_TOR_RUNTIME', Path.home() / '.local/share/oxyd/runtime')
    env = dict(os.environ, HOME=tmp, XDG_RUNTIME_DIR=tmp, OXYD_TOR_RUNTIME=str(runtime))
    env.pop('OXYD_AGENT_SOCKET', None)

    def cli(*args):
        p = subprocess.run([CLI, '--port', port, *args], cwd=ROOT, env=env,
                           capture_output=True, text=True, timeout=70)
        if p.returncode:
            raise RuntimeError(p.stderr.strip().splitlines()[-1] if p.stderr else args[0])
        return p.stdout.strip()

    def onion(domain, url):
        try:
            cli('goto', url)
            host, status, size = json.loads(cli('eval', '''[location.hostname,
                performance.getEntriesByType("navigation")[0]?.responseStatus,
                document.body?.innerText.length || 0]'''))
            print(f'{domain}: {host}, HTTP {status}, {size} Zeichen', flush=True)
            return host in (domain, 'www.' + domain) and status == 200 and size > 100
        except (RuntimeError, ValueError, subprocess.TimeoutExpired) as error:
            print(f'{domain}: {error}', flush=True)
            return False

    cli('up', '--tor')
    try:
        deadline = time.monotonic() + 300
        last = ''
        while time.monotonic() < deadline:
            status = cli('tor', 'status')
            if status != last:
                print(status, flush=True)
                last = status
            if '100%' in status:
                break
            if 'gesperrt' in status:
                return False
            time.sleep(2)
        else:
            print('Zeitlimit beim Tor-Aufbau; keine Website aufgerufen.')
            return False

        cli('goto', 'https://check.torproject.org/api/ip')
        verified = cli('eval', '''location.origin === "https://check.torproject.org"
            && JSON.parse(document.body.innerText).IsTor === true''')
        print('IsTor:', verified, flush=True)
        if verified != 'true':
            return False
        control = onion(TOR, f'http://{TOR}/index.html')
        nyt = onion(NYT, f'https://www.{NYT}/')
        return control and nyt
    finally:
        cli('down')


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as directory:
        raise SystemExit(0 if check(directory) else 1)