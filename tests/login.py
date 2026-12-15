"""Desktop login persistence: local HttpOnly cookies, real window close, no CDP."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import queue
import subprocess
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
BUNDLE = Path(os.environ.get('OXYD_BUNDLE', ROOT / 'target/bundle'))
OLD = Path(os.environ.get('OXYD_PREVIOUS_BUNDLE', BUNDLE))


class Site(BaseHTTPRequestHandler):
    results = queue.Queue()

    def do_GET(self):
        self.send_response(200)
        self.send_header('Cache-Control', 'no-store')
        self.send_header('Content-Type', 'text/html')
        if self.path in ('/login', '/logout'):
            age = '; Max-Age=0' if self.path == '/logout' else ''
            for name, lifetime in [('persistent', age or '; Max-Age=3600'), ('session', age)]:
                self.send_header('Set-Cookie', f'{name}=yes; HttpOnly; Path=/{lifetime}')
        self.end_headers()
        if self.path.startswith('/result/'):
            cookies = self.headers.get('Cookie', '').split('; ')
            self.results.put(('persistent=yes' in cookies, 'session=yes' in cookies,
                              self.path == '/result/yes'))
        elif self.path in ('/login', '/logout', '/check'):
            self.wfile.write(b'''<title>Login fixture</title><script>
              if (location.pathname === '/login') localStorage.test = 'yes';
              if (location.pathname === '/logout') localStorage.removeItem('test');
              fetch('/result/' + localStorage.test);
            </script>''')

    def log_message(self, *_):
        pass


def main():
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(('127.0.0.1', 0), Site) as site:
        threading.Thread(target=site.serve_forever, daemon=True).start()
        home = Path(tmp)
        env = {k: v for k, v in os.environ.items() if not k.startswith('OXYD_')}
        env.pop('WAYLAND_DISPLAY', None)
        env.update(HOME=tmp, XDG_RUNTIME_DIR=tmp, XDG_CONFIG_HOME=tmp+'/.config',
                   XDG_DATA_HOME=tmp+'/.local/share', XDG_CACHE_HOME=tmp+'/.cache',
                   DBUS_SESSION_BUS_ADDRESS='unix:path='+tmp+'/none',
                   OXYD_THEME='dark', GTK_USE_PORTAL='0')
        filters = home / '.local/share/oxyd/filters'
        filters.mkdir(parents=True)
        for name in ('easylist', 'easyprivacy', 'badware', 'pgl'):
            (filters / (name+'.txt')).write_text('! offline placeholder\n'*200)
        with subprocess.Popen(['Xvfb', '-displayfd', '1', '-nolisten', 'tcp',
                               '-screen', '0', '1280x900x24'], stdout=subprocess.PIPE) as x:
            try:
                env['DISPLAY'] = ':' + str(int(x.stdout.readline()))

                prefs = home / '.config/oxyd/default.conf'

                def visit(path, profile=None, private=False, bundle=BUNDLE, toggle=False):
                    options = ['--private'] if private else []
                    url = f'http://127.0.0.1:{site.server_port}/{path}'
                    child = dict(env, LD_LIBRARY_PATH=str(bundle))
                    if profile:
                        child['OXYD_PROFILE'] = profile
                    with subprocess.Popen([bundle/'oxyd.exe', '--ozone-platform=x11',
                                           '--url='+url, *options], env=child,
                                          stdout=subprocess.DEVNULL, stderr=log) as p:
                        try:
                            result = Site.results.get(timeout=15)
                            window = subprocess.check_output(
                                ['xdotool', 'search', '--sync', '--onlyvisible', '--name', 'Login fixture'],
                                env=env, text=True, timeout=5).splitlines()[0]
                            subprocess.run(['xdotool', 'windowfocus', window], env=env, check=True, timeout=5)
                            if toggle:
                                key = 'keep_session_cookies'
                                def enabled():
                                    return prefs.exists() and key in prefs.read_text().splitlines()
                                old = enabled()
                                geometry = subprocess.check_output(
                                    ['xdotool', 'getwindowgeometry', '--shell', window],
                                    env=env, text=True, timeout=5)
                                width = int(dict(line.split('=') for line in geometry.splitlines())['WIDTH'])
                                subprocess.run(['xdotool', 'mousemove', '--window', window, str(width-26), '64', 'click', '1',
                                                'key', '--delay', '80', 'End', 'Up', 'Up', 'Return'],
                                               env=env, check=True, timeout=5)
                                deadline = time.monotonic() + 3
                                while enabled() == old:
                                    assert time.monotonic() < deadline, 'Cookie menu did not toggle'
                                    time.sleep(.05)
                            subprocess.run(['xdotool', 'key', 'ctrl+w'], env=env, check=True, timeout=5)
                            assert p.wait(timeout=10) == 0
                            print(path, profile, private, result, flush=True)
                            return result
                        finally:
                            if p.poll() is None:
                                p.kill()

                with (home/'browser.log').open('w') as log:
                    empty = (False, False, False)
                    logged_in = (True, True, True)
                    persistent = (True, False, True)
                    assert visit('login', 'default', bundle=OLD) == logged_in
                    assert visit('check', 'default') == persistent
                    assert visit('check') == persistent
                    assert visit('check', 'other') == empty
                    assert visit('login', 'default', True) == logged_in
                    assert visit('check', 'default', True) == empty
                    assert visit('logout', 'default') == empty
                    assert visit('check', 'default', toggle=True) == empty
                    assert visit('login') == logged_in
                    assert visit('check', 'default', toggle=True) == logged_in
                    assert visit('check', toggle=True) == persistent
                    assert visit('check') == persistent
                    assert visit('login') == logged_in
                    assert visit('logout') == empty
                    assert visit('check') == empty
            finally:
                x.terminate()
                site.shutdown()


if __name__ == '__main__':
    main()
