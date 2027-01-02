"""Oxyd: Fenstergrößen, CEF-Skalierung, Startseite, Such-Widget und Fokus ohne globales SendInput."""
import ctypes
from ctypes import wintypes
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import tempfile
import threading
import time

from desktop import (BUNDLE, Browser, all_targets, cdp_eval, cdp_request, leftover_test_processes,
                     main_windows_for_pid, user32, user_tabs, wait_until)
from offline_env import prepare_env

SEARCH_ENGINES = [
    'duckduckgo', 'google', 'brave', 'startpage', 'bing',
    'ecosia', 'qwant', 'yandex', 'mojeek',
]


def check(tmp, scale):
    env = prepare_env(tmp)
    env.update(USERPROFILE=str(tmp), TMPDIR=env['TEMP'], OXYD_PROFILE='layout')
    conf = Path(env['APPDATA']) / 'Oxyd' / 'layout.conf'
    library = Path(env['APPDATA']) / 'Oxyd' / 'layout.library.json'
    browser = Browser(env, 'layout', extra_args=(f'--force-device-scale-factor={scale}',
                      '--disable-component-update', '--disable-background-networking'))
    try:
        # Vor wait_ready prüfen: dessen Pause würde ein leeres Startfenster verdecken.
        deadline = time.monotonic() + 35
        while True:
            assert browser.proc.poll() is None and time.monotonic() < deadline, 'Kein Startfenster'
            first = user_tabs(browser.port)
            try:
                ready = len(first) == 1 and cdp_eval(first[0]['webSocketDebuggerUrl'],
                    "document.title === 'Oxyd' && document.readyState === 'complete' && !!document.querySelector('#q')")
            except Exception:
                ready = False
            if ready and main_windows_for_pid(browser.proc.pid):
                break
            time.sleep(0.005)
        assert ready, 'Fenster vor der Startseite sichtbar'
        browser.wait_ready()
        home = next(t for t in user_tabs(browser.port) if t['title'] == 'Oxyd')
        home_ws = home['webSocketDebuggerUrl']
        wait_until('Klassische Startseite gerendert', lambda: cdp_eval(home_ws,
            "!!document.querySelector('nav') && !document.querySelector('nav').hidden"))
        assert cdp_eval(home_ws, """(() => {
            const horizon = document.getElementById('horizon');
            const stars = document.getElementById('stars');
            const tod = document.documentElement.dataset.tod;
            const gear = document.getElementById('gear');
            const nav = document.querySelector('nav');
            const pages = ['workspaces', 'research', 'settings'].every(p => {
                const btn = nav?.querySelector(`[data-page="${p}"]`);
                return !!btn && !btn.hidden && btn.offsetWidth > 0;
            });
            return !!horizon && !horizon.hidden &&
                !!stars && !stars.hasAttribute('hidden') &&
                ['dawn', 'day', 'dusk', 'night'].includes(tod) &&
                !!document.querySelector('main') &&
                !!document.getElementById('q') &&
                !!document.getElementById('search-widget') &&
                !!gear && !gear.hidden &&
                pages &&
                !document.querySelector('#focus-sidebar');
        })()"""), 'Klassische Startseite nicht vorhanden'

        assert cdp_eval(home_ws, """(() => {
            const q = document.getElementById('q');
            const clear = document.getElementById('clear-q');
            if (!q || !clear || q.value !== '' || !clear.hidden) return false;
            q.value = 'test';
            q.dispatchEvent(new Event('input', {bubbles: true}));
            if (clear.hidden) return false;
            clear.click();
            return q.value === '' && clear.hidden && document.activeElement === q;
        })()"""), 'Clear-Button im Such-Widget fehlerhaft'

        assert cdp_eval(home_ws, f"""(() => {{
            const btn = document.getElementById('engine-btn');
            const menu = document.getElementById('engine-menu');
            const q = document.getElementById('q');
            if (!btn || !menu || !q) return false;
            if (btn.getAttribute('aria-expanded') !== 'false' || !menu.hidden) return false;
            q.value = 'oxyd suche';
            q.dispatchEvent(new Event('input', {{bubbles: true}}));
            btn.click();
            if (menu.hidden || btn.getAttribute('aria-expanded') !== 'true') return false;
            const options = [...menu.querySelectorAll('button[role="option"][data-engine]')];
            const ids = options.map(o => o.dataset.engine);
            const expected = {json.dumps(SEARCH_ENGINES)};
            return options.length === 9 && expected.every(id => ids.includes(id));
        }})()"""), 'Suchmaschinen-Auswahl im Such-Widget unvollständig'

        cdp_request(home_ws, 'Runtime.evaluate', dict(
            expression="document.querySelector('#engine-menu button[role=\"option\"][data-engine=\"brave\"]').click()",
            userGesture=True))
        wait_until('Suchmaschine gespeichert', lambda: conf.exists() and
            'search=brave' in conf.read_text(encoding='utf-8').splitlines())
        assert cdp_eval(home_ws, """(() => {
            const btn = document.getElementById('engine-btn');
            const menu = document.getElementById('engine-menu');
            const label = document.getElementById('engine-label');
            const q = document.getElementById('q');
            const opt = menu.querySelector('button[role="option"][data-engine="brave"]');
            return menu.hidden &&
                btn.getAttribute('aria-expanded') === 'false' &&
                btn.dataset.engine === 'brave' &&
                label.textContent.includes('Brave') &&
                q.placeholder.includes('Brave') &&
                q.value === 'oxyd suche' &&
                document.activeElement === q &&
                opt?.getAttribute('aria-selected') === 'true';
        })()"""), 'Suchmaschinen-Wechsel oder Text-Erhalt fehlgeschlagen'

        cdp_request(home_ws, 'Runtime.evaluate', dict(
            expression="document.querySelector('[data-page=settings]').click()", userGesture=True))
        manager = wait_until('Einstellungen', lambda: next((t for t in user_tabs(browser.port)
                             if t['title'] == 'Einstellungen'), None))
        ws = manager['webSocketDebuggerUrl']
        assert cdp_eval(ws, 'devicePixelRatio') == scale
        assert cdp_eval(ws, """(() => {
            const sent = [];
            const originalSend = window.send;
            try {
                window.send = (op, data = {}) => sent.push({op, data});
                document.getElementById('update-check').click();
            } finally {
                window.send = originalSend;
            }
            return sent.length === 1 && sent[0].op === 'update_check' &&
                Object.keys(sent[0].data).length === 0;
        })()"""), 'Manuelle Update-Suche sendet update_check'
        assert cdp_eval(ws, """(() => {
            try {
                renderOxyd(state);
            } catch {
                return false;
            }
            return !document.querySelector('#settings section p:last-child').hidden;
        })()"""), 'Informationelle Update-Hinweise werden ohne Fehler gerendert'
        assert cdp_eval(ws, """(() => {
            renderOxyd({...state, update:{...state.update, result:{}, error:''}});
            return document.getElementById('update-notes').hidden &&
                document.getElementById('update-error').hidden;
        })()"""), 'Leere Update-Platzhalter bleiben ausgeblendet'
        assert cdp_eval(ws, """(() => {
            const data = {...state, update:{...state.update, installed:true,
                result:{status:'available', version:'9.9.0', size:42}, error:''}};
            renderOxyd(data);
            const availableShown = !document.getElementById('update-available').hidden;
            renderOxyd({...data, update:{...data.update, result:{}}});
            return availableShown && document.getElementById('update-available').hidden;
        })()"""), 'Update-Statuszeile folgt dem dynamischen Update-Zustand'
        assert cdp_eval(ws, """(() => {
            const sent = [];
            const originalSend = window.send;
            try {
                renderOxyd({...state, update:{...state.update, installed:true, running:'',
                    result:{status:'available', version:'9.9.0', size:42}, error:''}});
                window.send = (op, data = {}) => sent.push({op, data});
                const install = document.getElementById('update-install');
                install.click();
                const armed = install.dataset.ready === 'true' &&
                    install.textContent === 'Bestätigen' && sent.length === 0;
                install.click();
                return armed && sent.length === 1 && sent[0].op === 'update_install' &&
                    sent[0].data.version === '9.9.0' && !install.dataset.ready &&
                    install.textContent === 'Update installieren';
            } finally {
                window.send = originalSend;
            }
        })()"""), 'Update-Installation erfordert weiterhin zwei Klicks'
        cdp_eval(ws, "renderOxyd({...state, update:{...state.update, result:{}, error:''}})")
        wait_until('Suchmaschine in Einstellungen synchronisiert',
            lambda: cdp_eval(ws, "document.getElementById('search')?.value === 'brave'"))
        assert cdp_eval(ws, "getComputedStyle(document.querySelector('h1')).outlineStyle === 'none'"), \
            'Unerwünschter Fokusrahmen um h1 in Einstellungen'

        def filter_settings(query):
            return cdp_eval(ws, f"""(() => {{
                const field = document.getElementById('settings-filter');
                if (!field) return null;
                field.value = {json.dumps(query)};
                field.dispatchEvent(new Event('input'));
                return [...document.querySelectorAll('#settings section > *')]
                    .filter(row => row.offsetWidth).map(row => row.querySelector('[id]')?.id)
                    .filter(Boolean);
            }})()""")

        assert filter_settings('  COOKIES ') == ['keep_session_cookies'], 'Einstellungsfilter'
        assert filter_settings('Datenschutz') == ['keep_session_cookies', 'clear', 'history']
        assert filter_settings('xyz987') == []
        assert cdp_eval(ws, "document.getElementById('settings-result').innerText.includes('Keine')")
        cdp_eval(ws, "document.getElementById('settings-filter').focus()")
        for event in ('keyDown', 'keyUp'):
            cdp_request(ws, 'Input.dispatchKeyEvent', dict(type=event, key='Escape', code='Escape',
                        windowsVirtualKeyCode=27))
        assert cdp_eval(ws, "document.getElementById('settings-filter').value === ''")
        assert len(filter_settings('')) == 9
        cdp_eval(ws, 'window.savedSettings = state; renderOxyd({...state,persistent:false})')
        assert filter_settings('Datenschutz') == []
        assert 'hide_links' not in filter_settings('')
        cdp_eval(ws, 'renderOxyd(window.savedSettings)')

        for width, height in [(1100, 700), (620, 640), (900, 410), (1100, 700)]:
            # SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE
            if not user32.SetWindowPos(wintypes.HWND(browser.hwnd), None, 0, 0, width, height, 0x16):
                raise ctypes.WinError(ctypes.get_last_error())
            wait_until('Fensterbreite', lambda: abs(cdp_eval(ws, 'innerWidth') * scale - width) < 60)
            assert cdp_eval(ws, 'document.documentElement.scrollWidth <= innerWidth')
            assert cdp_eval(ws, """[...document.querySelectorAll('nav button')].every(b => {
                const range = document.createRange();
                range.selectNodeContents(b.lastChild);
                return b.offsetWidth && range.getClientRects().length === 1 && b.scrollWidth <= b.clientWidth;
            })"""), (scale, width, 'Navigationsbeschriftung umgebrochen oder abgeschnitten')
        cdp_eval(ws, "document.querySelector('[data-page=mods]').focus()")
        for event in ('keyDown', 'keyUp'):
            cdp_request(ws, 'Input.dispatchKeyEvent', dict(type=event, key='Enter', code='Enter',
                        windowsVirtualKeyCode=13, text='\r' if event == 'keyDown' else ''))
        wait_until('Mods', lambda: cdp_eval(ws, "document.title === 'Mods'"))
        assert cdp_eval(ws, "document.activeElement.matches('h1')"), 'Fokus nach Seitenwechsel verloren'
        assert cdp_eval(ws, "getComputedStyle(document.querySelector('h1')).outlineStyle === 'none'"), \
            'Unerwünschter Fokusrahmen um h1 nach Tastaturnavigation'
        assert {t['id'] for t in user_tabs(browser.port)} == {home['id'], manager['id']}
        assert cdp_eval(ws, """(() => {
            const data = {...state, mods:{...state.mods, items:[{id:'sample',name:'Test',active:true}]}};
            renderOxyd(data);
            document.querySelector('#mods-list button').focus();
            renderOxyd(data);
            return !!document.querySelector('#mods-list article.active button:focus');
        })()"""), 'Mod-Fokus'

        strip = next(t for t in all_targets(browser.port) if t['title'] == 'Oxyd Tab-Leiste')
        strip_ws = strip['webSocketDebuggerUrl']
        cdp_eval(strip_ws, "document.querySelector('.tab .open').click()")
        wait_until('Startseite aktiv', lambda: cdp_eval(strip_ws,
            "document.querySelector('.tab.active') === document.querySelector('.tab')"))
        if not user32.SetWindowPos(wintypes.HWND(browser.hwnd), None, 0, 0, 620, 640, 0x16):
            raise ctypes.WinError(ctypes.get_last_error())
        wait_until('Startseite-Fensterbreite', lambda: abs(cdp_eval(home_ws, 'innerWidth') * scale - 620) < 60)
        assert cdp_eval(home_ws, 'document.documentElement.scrollWidth <= innerWidth'), \
            (scale, 'Startseite hat horizontalen Überlauf bei 620x640')
        assert cdp_eval(home_ws, """(() => {
            const widget = document.getElementById('search-widget');
            const q = document.getElementById('q');
            const label = document.getElementById('engine-label');
            if (!widget || !q || !label) return false;
            const wr = widget.getBoundingClientRect();
            const qr = q.getBoundingClientRect();
            const lr = label.getBoundingClientRect();
            const labelHidden = getComputedStyle(label).display === 'none' || lr.width === 0;
            const fits = wr.left >= -0.5 && wr.right <= innerWidth + 0.5 &&
                qr.width >= 80 && qr.left >= wr.left - 0.5 && qr.right <= wr.right + 0.5;
            return fits && (labelHidden || lr.right <= qr.left + 1);
        })()"""), (scale, 'Such-Widget bei 620x640 abgeschnitten oder übergelaufen')
        assert cdp_eval(home_ws, """(() => {
            const btn = document.getElementById('engine-btn');
            const menu = document.getElementById('engine-menu');
            btn.click();
            const open = !menu.hidden;
            const mr = menu.getBoundingClientRect();
            const ok = open && document.documentElement.scrollWidth <= innerWidth &&
                mr.left >= -0.5 && mr.right <= innerWidth + 0.5;
            btn.click();
            return ok && menu.hidden;
        })()"""), (scale, 'Suchmaschinen-Menü bei 620x640 übergelaufen')

        assert cdp_eval(home_ws, """(() => {
            const quick = ['a','b'].map(id => ({title:id,url:`https://${id}.invalid/`}));
            const render = items => renderOxyd({persistent:true,blank:false,cool:false,theme:'dark',links:{quick:items}});
            render(quick);
            document.querySelector('#quick button').focus();
            render(quick.slice(1));
            if (document.activeElement.hostname !== 'b.invalid') return false;
            document.querySelector('#quick button').focus();
            render([]);
            return document.activeElement.id === 'q';
        })()"""), 'Schnellzugriff-Fokus'

        if scale == 1.0:
            cdp_request(home_ws, 'Page.reload', {'ignoreCache': True})
            wait_until('Suchmaschine nach Reload erhalten', lambda: cdp_eval(home_ws,
                "document.getElementById('engine-btn')?.dataset.engine === 'brave' && "
                "document.getElementById('q')?.placeholder.includes('Brave')"))

            class Site(BaseHTTPRequestHandler):
                def do_GET(self):
                    body = b'<!doctype html><html lang="de"><title>Lokal</title><h1>Lokal</h1></html>'
                    self.send_response(200)
                    self.send_header('Content-Type', 'text/html; charset=utf-8')
                    self.send_header('Content-Length', str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)

                def log_message(self, *_):
                    pass

            with ThreadingHTTPServer(('127.0.0.1', 0), Site) as site:
                threading.Thread(target=site.serve_forever, daemon=True).start()
                try:
                    local_url = f'http://127.0.0.1:{site.server_port}/'
                    cdp_request(home_ws, 'Runtime.evaluate', dict(
                        expression=f"""(() => {{
                            const q = document.getElementById('q');
                            q.value = {json.dumps(f'127.0.0.1:{site.server_port}/')};
                            q.dispatchEvent(new Event('input', {{bubbles: true}}));
                            const submit = document.getElementById('search-submit')
                                || document.querySelector('#search-widget button[type=submit]');
                            submit.click();
                        }})()""",
                        userGesture=True))
                    wait_until('Lokale Seite über Such-Widget geöffnet', lambda: any(
                        t['id'] == home['id'] and t['title'] == 'Lokal' and t.get('url') == local_url
                        for t in user_tabs(browser.port)))
                    cdp_eval(strip_ws, "document.querySelectorAll('.tab .open')[1].click()")
                    wait_until('Verwaltungs-Tab aktiv', lambda: cdp_eval(strip_ws,
                        "document.querySelectorAll('.tab')[1]?.classList.contains('active')"))
                    cdp_request(ws, 'Runtime.evaluate', dict(
                        expression="document.querySelector('nav [data-page=workspaces]').click()",
                        userGesture=True))
                    wait_until('Arbeitsbereiche', lambda: cdp_eval(ws, "document.title === 'Arbeitsbereiche'"))
                    assert cdp_eval(ws, "document.activeElement.matches('h1')"), \
                        'Fokus auf h1 in Arbeitsbereiche verloren'
                    assert cdp_eval(ws, "getComputedStyle(document.querySelector('h1')).outlineStyle === 'none'"), \
                        'Unerwünschter Fokusrahmen um h1 in Arbeitsbereiche'
                    cdp_request(ws, 'Runtime.evaluate', dict(
                        expression="""(() => {
                            const input = document.getElementById('name');
                            input.value = 'Test-Arbeitsbereich';
                            document.getElementById('save').click();
                        })()""",
                        userGesture=True))
                    wait_until('Arbeitsbereich gespeichert', lambda: cdp_eval(ws,
                        "document.getElementById('notice')?.textContent.includes('gespeichert') && "
                        "document.getElementById('spaces')?.textContent.includes('Test-Arbeitsbereich')"))
                    saved = json.loads(library.read_text(encoding='utf-8'))
                    assert 'Test-Arbeitsbereich' in saved['workspaces'], 'Arbeitsbereich nicht in library.json'
                    assert local_url in saved['workspaces']['Test-Arbeitsbereich'][1], \
                        'Web-Tab fehlt im gespeicherten Arbeitsbereich'
                finally:
                    site.shutdown()

        assert cdp_eval(strip_ws, """(() => {
            renderTabs([{id:101,title:'A',active:false},{id:102,title:'B',active:true}], false);
            const widths = [...document.querySelectorAll('.tab')].map(tab => tab.getBoundingClientRect().width);
            return widths.length === 2 && Math.abs(widths[0] - widths[1]) < 1 &&
                widths[0] <= 220.5 && widths[0] >= 90;
        })()"""), 'Tab-Breiten nicht einheitlich'
        assert cdp_eval(strip_ws, """(() => {
            const row = buildRow({id:42,title:'Test',pinned:true,muted:true});
            const open = row.querySelector('.open');
            return open.getAttribute('aria-label') === 'Test' &&
                open.getAttribute('aria-description') === 'Angepinnt · Stummgeschaltet';
        })()"""), 'Tab-Status'
        print(f'OK: {scale:.0%}, Klassische Startseite, Such-Widget, Größenwechsel, Mods, Tabs und Fokus')
    finally:
        browser.close_clean()
    assert browser.proc.returncode == 0


def check_private(tmp):
    session_dir = tmp / 'private-session'
    session_dir.mkdir(parents=True, exist_ok=True)
    env = prepare_env(tmp)
    env.update(USERPROFILE=str(tmp), TMPDIR=env['TEMP'], OXYD_SESSION_DIR=str(session_dir))
    env.pop('OXYD_PROFILE', None)
    browser = Browser(env, 'private', extra_args=(
        '--disable-component-update', '--disable-background-networking'))
    try:
        browser.wait_ready()
        home = next(t for t in user_tabs(browser.port) if t['title'] == 'Oxyd')
        home_ws = home['webSocketDebuggerUrl']
        wait_until('Private Startseite gerendert', lambda: cdp_eval(home_ws,
            "!!document.querySelector('nav') && !document.querySelector('nav').hidden"))
        assert cdp_eval(home_ws, """(() => {
            const mode = document.getElementById('mode');
            const gear = document.getElementById('gear');
            const nav = document.querySelector('nav');
            const wsBtn = nav?.querySelector('[data-page="workspaces"]');
            const resBtn = nav?.querySelector('[data-page="research"]');
            const setBtn = nav?.querySelector('[data-page="settings"]');
            return !!mode && !mode.hidden && mode.offsetWidth > 0 &&
                !!gear && gear.hidden && !gear.offsetWidth &&
                !!wsBtn && wsBtn.hidden &&
                !!resBtn && resBtn.hidden &&
                !!setBtn && !setBtn.hidden && setBtn.offsetWidth > 0 &&
                !!document.getElementById('horizon') &&
                !!document.getElementById('stars') &&
                ['dawn', 'day', 'dusk', 'night'].includes(document.documentElement.dataset.tod) &&
                !document.querySelector('#focus-sidebar') &&
                !!document.getElementById('search-widget') &&
                !!document.getElementById('engine-btn');
        })()"""), 'Privates Fenster: Startseiten-Zustand fehlerhaft'
        assert cdp_eval(home_ws, """(() => {
            const btn = document.getElementById('engine-btn');
            const menu = document.getElementById('engine-menu');
            const q = document.getElementById('q');
            q.value = 'privat suche';
            q.dispatchEvent(new Event('input', {bubbles: true}));
            btn.click();
            return !menu.hidden && btn.getAttribute('aria-expanded') === 'true' &&
                menu.querySelectorAll('button[role="option"][data-engine]').length === 9;
        })()"""), 'Privates Fenster: Suchmaschinen-Menü öffnet nicht'
        cdp_request(home_ws, 'Runtime.evaluate', dict(
            expression="document.querySelector('#engine-menu button[role=\"option\"][data-engine=\"google\"]').click()",
            userGesture=True))
        priv_conf = session_dir / 'private.conf'
        wait_until('Private Suchmaschine gespeichert', lambda: priv_conf.exists() and
            'search=google' in priv_conf.read_text(encoding='utf-8').splitlines())
        assert cdp_eval(home_ws, """(() => {
            const btn = document.getElementById('engine-btn');
            const menu = document.getElementById('engine-menu');
            const label = document.getElementById('engine-label');
            const q = document.getElementById('q');
            return menu.hidden &&
                btn.getAttribute('aria-expanded') === 'false' &&
                btn.dataset.engine === 'google' &&
                label.textContent.includes('Google') &&
                q.placeholder.includes('Google') &&
                q.value === 'privat suche';
        })()"""), 'Privates Fenster: Suchmaschinen-Wechsel fehlgeschlagen'
        cdp_request(home_ws, 'Runtime.evaluate', dict(
            expression="document.querySelector('[data-page=settings]').click()",
            userGesture=True))
        manager = wait_until('Private Einstellungen', lambda: next((t for t in user_tabs(browser.port)
                             if t['title'] == 'Einstellungen'), None))
        ws = manager['webSocketDebuggerUrl']
        wait_until('Private Suchmaschine in Einstellungen',
            lambda: cdp_eval(ws, "document.getElementById('search')?.value === 'google'"))
        assert cdp_eval(ws, "getComputedStyle(document.querySelector('h1')).outlineStyle === 'none'"), \
            'Unerwünschter Fokusrahmen um h1 in privaten Einstellungen'
        assert not list((Path(env['APPDATA']) / 'Oxyd').glob('*.conf')), \
            'Privates Fenster hat persistente .conf geschrieben'
        print('OK: Privates Fenster, Startseite und Such-Widget')
    finally:
        browser.close_clean()
    assert browser.proc.returncode == 0


if __name__ == '__main__':
    started = time.time()
    user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))  # Per Monitor v2, nur Testthread
    try:
        for factor in (1.5, 1.25, 1):
            with tempfile.TemporaryDirectory(prefix='oxyd-layout-') as tmp:
                check(Path(tmp), factor)
        with tempfile.TemporaryDirectory(prefix='oxyd-layout-private-') as tmp:
            check_private(Path(tmp))
    finally:
        wait_until('keine Restprozesse', lambda: not leftover_test_processes(BUNDLE / 'oxyd.exe', started))
