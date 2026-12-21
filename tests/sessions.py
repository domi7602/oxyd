"""Local integration test for the built Linux bundle and release CLI."""
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
CLI = ROOT / 'target/release/oxyd-cli'


class Site(BaseHTTPRequestHandler):
    hits = 0

    def do_GET(self):
        Site.hits += 1
        self.send_response(200)
        self.send_header('Content-Type', 'text/html')
        self.end_headers()
        self.wfile.write(b'<title>Local test</title>unproxied')

    def log_message(self, *_):
        pass


def free_port():
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return str(sock.getsockname()[1])


def main():
    with ExitStack() as stack:
        tmp = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        site = stack.enter_context(ThreadingHTTPServer(('127.0.0.1', 0), Site))
        threading.Thread(target=site.serve_forever, daemon=True).start()
        stack.callback(site.shutdown)
        url = f'http://127.0.0.1:{site.server_port}/'
        env = dict(os.environ, HOME=str(tmp), XDG_RUNTIME_DIR=str(tmp),
                   OXYD_TOR_RUNTIME=str(tmp))
        env.pop('OXYD_AGENT_SOCKET', None)

        def cmdline(pid):
            try:
                return Path(f'/proc/{pid}/cmdline').read_bytes().replace(b'\0', b' ').decode(errors='replace')
            except OSError:
                return ''

        def environ(pid):
            try:
                return Path(f'/proc/{pid}/environ').read_bytes().split(b'\0')
            except OSError:
                return []

        def process_tree(pid):
            parents = {}
            for entry in Path('/proc').iterdir():
                if not entry.name.isdigit():
                    continue
                try:
                    stat = (entry / 'stat').read_text()
                    parents[int(entry.name)] = int(stat.rsplit(')', 1)[1].split()[1])
                except (OSError, ValueError, IndexError):
                    continue
            seen, todo = [pid], [pid]
            while todo:
                parent = todo.pop()
                for child, ppid in parents.items():
                    if ppid == parent and child not in seen:
                        seen.append(child)
                        todo.append(child)
            return seen
        # Stand-in for the Tor process. No connection to the public Tor network.
        stub = tmp / 'tor'
        stub.write_text((Path(__file__).with_name('socks_fixture.py')).read_text())
        stub.chmod(0o700)

        def cli(port, *args, fail=False):
            proc = subprocess.run([CLI, '--port', port, *args], env=env, cwd=ROOT,
                                  text=True, capture_output=True, timeout=40)
            assert (proc.returncode != 0) == fail, (args, proc.stdout, proc.stderr)
            return proc.stdout.strip()

        def start(*args):
            port = free_port()
            cli(port, 'up', *args)
            stack.callback(cli, port, 'down')
            return port

        normal = start('--profile', 'test', '--url', url)
        anonymous = start('--url', url)
        cli(anonymous, 'eval', 'localStorage.k="agent";document.cookie="a=agent;Max-Age=3600"')
        cli(anonymous, 'down')
        cli(anonymous, 'up', '--url', url)
        assert cli(anonymous, 'eval', 'document.cookie || localStorage.k || "empty"') == 'empty'
        cli(anonymous, 'down')
        private = start('--private', '--url', url)
        tor = start('--tor')
        cli(normal, 'eval', 'localStorage.k="normal";document.cookie="a=normal"')
        for port in (normal, private):
            cli(port, 'goto', 'http://example.onion/', fail=True)
        assert not (tmp / 'seen').exists() or 'example.onion' not in (tmp / 'seen').read_text()
        assert cli(private, 'eval', 'document.cookie || localStorage.k || "empty"') == 'empty'
        cli(private, 'eval', 'localStorage.k="private";document.cookie="a=private"')
        assert cli(normal, 'eval', 'document.cookie+":"+localStorage.k') == 'a=normal:normal'
        cli(private, 'down')
        cli(private, 'up', '--private', '--url', url)
        assert cli(private, 'eval', 'document.cookie || localStorage.k || "empty"') == 'empty'

        for target in ('http://example.onion/', 'http://oxyd-test.invalid/', url):
            cli(tor, 'goto', target)
            assert cli(tor, 'read') == 'proxied'
        assert 'example.onion' in (tmp / 'seen').read_text()
        assert 'oxyd-test.invalid' in (tmp / 'seen').read_text()
        # Auch WebSocket-Verbindungen laufen ueber den SOCKS-Proxy.
        cli(tor, 'eval', '''(async () => {
            const ws = new WebSocket('ws://example.onion:4321/socket');
            await new Promise(resolve => {
                ws.onopen = ws.onerror = ws.onclose = resolve;
                setTimeout(resolve, 900);
            });
            return 'done';
        })()''')
        assert 'example.onion 4321' in (tmp / 'seen').read_text()
        # Tor-Prozessbaum: Zeitzone UTC fuer Browser und alle CEF-Kinder,
        # Netzwerkdienst nur mit Proxy-DNS und ohne QUIC, nirgends --no-sandbox.
        supervisor = int((tmp / '.cache/oxyd/instances' / tor / 'daemon/browser.pid').read_text())
        tree = process_tree(supervisor)
        browsers = [
            pid for pid in tree
            if pid != supervisor and '--type=' not in cmdline(pid)
            and 'oxyd.exe' in cmdline(pid)
        ]
        assert len(browsers) == 1, (browsers, [(p, cmdline(p)[:80]) for p in tree])
        tor_browser = browsers[0]
        for pid in [tor_browser] + process_tree(tor_browser):
            assert b'TZ=UTC' in environ(pid), (pid, cmdline(pid)[:80])
            assert '--no-sandbox' not in cmdline(pid), (pid, cmdline(pid)[:80])
        network = [
            cmdline(pid) for pid in process_tree(tor_browser)
            if '--utility-sub-type=network.mojom.NetworkService' in cmdline(pid)
        ]
        assert network, 'Netzwerkdienst nicht gefunden'
        assert '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1' in network[0]
        assert '--disable-quic' in network[0]
        assert cli(tor, 'eval', 'Intl.DateTimeFormat().resolvedOptions().timeZone') == 'UTC'
        assert cli(tor, 'eval', '!!document.createElement("canvas").getContext("webgl")') == 'false'
        assert cli(tor, 'eval', '''(() => {
            const c = document.createElement('canvas');
            c.getContext('2d').fillRect(0,0,20,20);
            try { return c.toDataURL().length > 10; } catch { return false; }
        })()''') == 'false'
        # STUN is UDP. A direct WebRTC request would bypass the SOCKS proxy.
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as stun:
            stun.bind(('127.0.0.1', 0))
            stun.settimeout(.3)
            result = cli(tor, 'eval', '''(async () => {
                const pc = new RTCPeerConnection({iceServers:[{urls:"stun:127.0.0.1:PORT"}]});
                const candidates = [];
                pc.onicecandidate = e => { if (e.candidate) candidates.push(e.candidate.type); };
                pc.createDataChannel("test");
                await pc.setLocalDescription(await pc.createOffer());
                await new Promise(resolve => setTimeout(resolve, 1200));
                pc.close();
                return candidates.length;
            })()'''.replace('PORT', str(stun.getsockname()[1])))
            assert result == '0', result
            try:
                stun.recv(128)
            except TimeoutError:
                pass
            else:
                raise AssertionError('WebRTC contacted STUN directly')
        assert '100%' in cli(tor, 'tor', 'status')
        (tmp / 'stop').touch()
        for _ in range(50):
            if 'gesperrt' in cli(tor, 'tor', 'status'):
                break
            time.sleep(.1)
        else:
            raise AssertionError('Proxy failure not detected')
        hits = Site.hits
        cli(tor, 'goto', url + 'offline', fail=True)
        assert Site.hits == hits
        cli(tor, 'down')
        # Simulate the CEF process dying. Its supervisor must clean up.
        pid_file = tmp / '.cache/oxyd/instances' / private / 'daemon/browser.pid'
        parent = pid_file.read_text().strip()
        children = Path(f'/proc/{parent}/task/{parent}/children').read_text().split()
        assert len(children) == 1
        os.kill(int(children[0]), signal.SIGKILL)
        for _ in range(50):
            if not list(tmp.glob('oxyd-*')):
                break
            time.sleep(.1)
        cli(private, 'down')
        assert not list(tmp.glob('oxyd-*')), 'Temporary profile left behind'

        # A stale PID file must never terminate an unrelated process whose PID
        # has been reused. Starting a new daemon may replace the stale record.
        stale_port = free_port()
        daemon = tmp / '.cache/oxyd/instances' / stale_port / 'daemon'
        daemon.mkdir(parents=True)
        sleeper = subprocess.Popen(['sleep', '30'])
        try:
            (daemon / 'browser.pid').write_text(str(sleeper.pid))
            identity = {
                'version': 1,
                'pid': sleeper.pid,
                'start_time': 0,
                'boot_id': Path('/proc/sys/kernel/random/boot_id').read_text().strip(),
            }
            (daemon / 'browser.identity.json').write_text(json.dumps(identity))
            cli(stale_port, 'down', fail=True)
            assert sleeper.poll() is None, 'down killed a reused PID'
            cli(stale_port, 'up', '--url', url)
            assert sleeper.poll() is None, 'up killed a reused PID'
            cli(stale_port, 'down')
            assert sleeper.poll() is None, 'down killed the wrong process'
        finally:
            sleeper.terminate()
            sleeper.wait()
        print('OK: private storage, Tor, crash cleanup and stale PID protection')


if __name__ == '__main__':
    main()
