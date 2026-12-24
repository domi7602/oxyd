"""Oxyd: Fenstergrößen, CEF-Skalierung und Tastaturfokus ohne globales SendInput."""
import ctypes
import json
from ctypes import wintypes
from pathlib import Path
import tempfile
import time

from desktop import (BUNDLE, Browser, all_targets, cdp_eval, cdp_request, leftover_test_processes,
                     main_windows_for_pid, user32, user_tabs, wait_until)
from offline_env import prepare_env


def check(tmp, scale):
    env = prepare_env(tmp)
    env.update(USERPROFILE=str(tmp), TMPDIR=env['TEMP'], OXYD_PROFILE='layout')
    library = Path(env['APPDATA']) / 'Oxyd' / 'layout.library.json'
    library.parent.mkdir(parents=True, exist_ok=True)
    library.write_text(json.dumps({
        'workspaces': {
            'A Test-Arbeitsbereich': [0, ['https://example.invalid/']],
            'Arbeit': [0, ['https://example.invalid/']],
            'Recherche': [0, ['https://example.invalid/']],
            'Privat': [0, ['https://example.invalid/']],
        },
        'sources': [],
    }), encoding='utf-8')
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
        assert cdp_eval(home_ws, """(() => {
            const sidebar = document.querySelector('#focus-sidebar');
            const main = document.querySelector('.focusmain');
            return !!sidebar && !!main && !!document.querySelector('#workspace-list') &&
                !!document.querySelector('#recent-list') && !!document.querySelector('#q');
        })()"""), 'Focus-Startseite nicht vorhanden'
        cdp_request(home_ws, 'Runtime.evaluate', dict(
            expression="document.querySelector('[data-page=settings]').click()", userGesture=True))
        manager = wait_until('Einstellungen', lambda: next((t for t in user_tabs(browser.port)
                             if t['title'] == 'Einstellungen'), None))
        ws = manager['webSocketDebuggerUrl']
        assert cdp_eval(ws, 'devicePixelRatio') == scale
        def filter_settings(query):
            return cdp_eval(ws, f"""(() => {{
                const field = document.getElementById('settings-filter');
                if (!field) return null;
                field.value = {json.dumps(query)};
                field.dispatchEvent(new Event('input'));
                return [...document.querySelectorAll('#settings section > *')]
                    .filter(row => row.offsetWidth).map(row => row.querySelector('[id]').id);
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
        assert len(filter_settings('')) == 8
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
        wait_until('Focus-Tab aktiv', lambda: cdp_eval(strip_ws,
            "document.querySelector('.tab.active') === document.querySelector('.tab')"))
        if not user32.SetWindowPos(wintypes.HWND(browser.hwnd), None, 0, 0, 620, 640, 0x16):
            raise ctypes.WinError(ctypes.get_last_error())
        wait_until('Focus-Fensterbreite', lambda: abs(cdp_eval(home_ws, 'innerWidth') * scale - 620) < 60)
        assert cdp_eval(home_ws, 'document.documentElement.scrollWidth <= innerWidth')
        assert cdp_eval(home_ws, "getComputedStyle(document.querySelector('.sidebar')).flexDirection === 'row'")
        assert cdp_eval(strip['webSocketDebuggerUrl'], """(() => {
            renderTabs([{id:101,title:'A',active:false},{id:102,title:'B',active:true}], false);
            const widths = [...document.querySelectorAll('.tab')].map(tab => tab.getBoundingClientRect().width);
            return widths.length === 2 && Math.abs(widths[0] - widths[1]) < 1 &&
                widths[0] <= 220.5 && widths[0] >= 90;
        })()"""), 'Tab-Breiten nicht einheitlich'
        assert cdp_eval(strip['webSocketDebuggerUrl'], """(() => {
            const row = buildRow({id:42,title:'Test',pinned:true,muted:true});
            const open = row.querySelector('.open');
            return open.getAttribute('aria-label') === 'Test' &&
                open.getAttribute('aria-description') === 'Angepinnt · Stummgeschaltet';
        })()"""), 'Tab-Status'
        assert cdp_eval(home['webSocketDebuggerUrl'], """(() => {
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
        assert cdp_eval(home_ws, """(() => {
            const data = {persistent:true,key:'test',blank:false,cool:false,theme:'dark',
                links:{quick:[],closed:[]},workspaces:[{name:'Oxyd entwickeln',count:2},{name:'Recherche',count:1}],
                recent:[{title:'Beispiel',url:'https://example.com/'}]};
            renderOxyd(data);
            const spaces = document.querySelector('#workspace-list');
            const recent = document.querySelector('#recent-list');
            return spaces.children.length === 2 && spaces.textContent.includes('Oxyd entwickeln') &&
                recent.children.length === 1 && recent.textContent.includes('Beispiel');
        })()"""), 'Focus-Arbeitsbereiche oder Verlauf fehlen'
        assert cdp_eval(home_ws, """(() => {
            renderOxyd({persistent:false,key:'test',blank:false,cool:false,theme:'dark',
                links:{quick:[],closed:[]},workspaces:[],recent:[]});
            return [...document.querySelectorAll('#focus-sidebar [data-persistent]')]
                .every(button => button.hidden) && !!document.querySelector('#private-space');
        })()"""), 'Privater Focus-Modus'
        if scale == 1.0:
            cdp_request(home_ws, 'Page.reload', {'ignoreCache': True})
            wait_until('Focus neu geladen', lambda: cdp_eval(home_ws,
                "[...document.querySelectorAll('.workspace-card')].some(card => card.textContent.includes('Test-Arbeitsbereich'))"))
            assert cdp_eval(home_ws,
                "document.querySelectorAll('.workspace-card').length === 3 && document.getElementById('workspaces-status').textContent.includes('4 gespeichert')")
            before = {tab['id'] for tab in user_tabs(browser.port)}
            cdp_request(home_ws, 'Runtime.evaluate', dict(
                expression="""[...document.querySelectorAll('.workspace-card')]
                    .find(card => card.textContent.includes('Test-Arbeitsbereich')).click()""",
                userGesture=True))
            wait_until('Arbeitsbereich von Startseite geöffnet', lambda: any(
                tab['id'] not in before for tab in user_tabs(browser.port)), timeout=20)
            cdp_request(home_ws, 'Runtime.evaluate', dict(
                expression="document.querySelector('.primarybtn').click()", userGesture=True))
            wait_until('Neuer Arbeitsbereich geöffnet', lambda: any(
                tab['title'] == 'Arbeitsbereiche' for tab in user_tabs(browser.port)), timeout=20)
        print(f'OK: {scale:.0%}, Größenwechsel, Suche, Mods, Tabs und Fokus')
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
    finally:
        wait_until('keine Restprozesse', lambda: not leftover_test_processes(BUNDLE / 'oxyd.exe', started))
