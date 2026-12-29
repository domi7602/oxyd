"""Offline-Alltagstest: moderne Chrome-artige Oxyd-Dialoge, Berechtigungen,
Downloads, PDF-Druck/Toast, HTTP Basic Auth, Lesezeichen-Editor und beforeunload.

Laeuft komplett offline mit lokalen HTTP-Servern auf 127.0.0.1 und in Temp-Verzeichnissen
(USERPROFILE, APPDATA, LOCALAPPDATA, TMP/TEMP sind isoliert; Downloads und PDFs landen dort
und werden danach entfernt). Keine externen Netzwerkzugriffe, keine echten Druckauftraege
(nur PDF-Export) und keine Hardware-Voraussetzungen.

Geprueft wird:
A) Echtes sichtbares Fenster (RuntimeStyle::ALLOY, moderne Oxyd-Dialoge via CDP "Oxyd Dialog",
   waehrend ausdruecklich KEIN alter Win32-#32770-, OxydPromptDialogWindow- oder WinForms-Dialog
   erscheint):
   1. alert() oeffnet modernen Tab-Modal (dataset.kind === "alert") und kehrt nach Klick auf
      #btn-primary zurueck (kein Einfrieren).
   2. confirm() liefert True bei #btn-primary und False bei #btn-secondary.
   3. prompt() prueft Initialwert in #field-value, nimmt bearbeiteten Text entgegen und
      liefert None bei #btn-secondary.
   4. Notification.requestPermission() oeffnet Permission-Bubble (dataset.kind === "permission")
      mit Origin und Berechtigungstext (#btn-primary "Zulassen" -> "granted", auf zweitem
      Origin #btn-secondary "Blockieren" -> "denied").
   5. Kamera-Anfrage (video: true): mit Permission-Bubble -> immer #btn-secondary ("Blockieren")
      ergibt NotAllowedError ohne Stream; ohne Webcam (z. B. CI) -> sofortiger Geraetefehler
      statt Haengen.
   6. Dateidownload ohne Speichern-Dialog direkt in <USERPROFILE>\\Downloads.
   7. Strg+P exportiert als PDF in den Downloads-Ordner und zeigt einen modernen, nicht-
      blockierenden Toast (dataset.kind === "toast", "PDF gespeichert", #btn-action vorhanden),
      der ueber #btn-close sauber schliesst – ohne Win32-#32770-Dialog.
      window.print() laeuft ueber den in on_context_created injizierten Shim
      (vor Inline-Skripten, auch in iframes, nicht ueberschreibbar) ohne Einfrieren
      und STILL als PDF (kein Popup/Toast); ungueltige/gefaelschte oxyd-print-URLs
      loesen nichts aus.
      Alert-Spam (7 Alerts): hoechstens 5 sichtbare Dialoge, der Rest laeuft ohne
      Klicken durch (Seite blockiert nicht).
   8. beforeunload-Dialog nach echter User-Aktivierung: #btn-secondary ("Bleiben") verhindert
      die Navigation, #btn-primary ("Verlassen") laesst sie zu.
   9. HTTP Basic Auth (/auth-test -> 401 WWW-Authenticate Basic realm="OxydAuthTest"):
      Abbrechen (#btn-secondary) haengt nicht und authentifiziert nicht; Anmeldung ueber
      dataset.kind === "auth" (#field-user / #field-pass / #btn-primary) laedt "AUTH_OK".
  10. Moderner Lesezeichen-Editor-Bubble (dataset.kind === "bookmark"): Strg+D speichert,
      Klick auf den gespeicherten Stern ("Oxyd Lesezeichen-Stern") oeffnet die Bubble mit
      #field-title/#field-url/#field-folder, Umbenennen auf "Oxyd Umbenannt" aktualisiert
      bookmarks.json und die Lesezeichenleiste (ohne Win32/PowerShell), und #btn-danger
      ("Entfernen") loescht das Lesezeichen sauber.
  11. In einer eigenen Session (Lifecycle): externe Navigation bei offenem Alert wartet auf
      die Dialogantwort und laeuft dann durch; Fenster-WM_CLOSE bei offenem Modal verzoegert
      den Close stabil und beendet nach #btn-primary komplett ohne Taskkill und ohne Restprozesse.
  12. In einer eigenen Session (Modal-Queue, Tab-Sichtbarkeit, Eingabegrenzen, WM_CLOSE;
      komplett ohne SendInput): Tab-Modals werden beim Tabwechsel tablokal aus-/eingeblendet
      (bleiben offen, nicht im Hintergrund-Tab sichtbar). Zwei weitere alert() aus Tab B und
      Tab C warten FIFO hinter Modals A (kein Stapeln, Reihenfolge A -> B -> C, danach auch
      bei >1 Queue-Eintrag kein Steckenbleiben). Das Mausrad ueber der Tab-Leiste wechselt Tabs
      vor/zurueck mit Umlauf (CDP mouseWheel, kein SendInput). prompt() nimmt 16.384 CJK-Zeichen (an
      maxlength-Grenze, maximale URL-Kodierlaenge) vollstaendig an; ueberlange programmatische
      Eingaben zeigen einen sichtbaren Hinweis und sperren die Buttons nicht. Ein auf einem
      Hintergrund-Tab verborgener Modal wird bei Fenster-WM_CLOSE wieder sichtbar gemacht,
      haelt den Close und beendet nach OK ohne Taskkill.
  13. In einer eigenen Session (Ordner-Pfade, ohne SendInput): Die Lesezeichenleiste
      gruppiert verschachtelte Ordner-Pfade ("Arbeit/Projekte/Tief") nach der obersten
      Ebene; Ordner-freie Lesezeichen bleiben direkte Eintraege.
B) Headless-Modus (oxyd-cli up):
   - alert()/confirm() haengen nicht (confirm -> false), beforeunload blockiert `goto`
     nicht (Ziel-URL wird erreicht) und Berechtigungen antworten sofort mit "denied".
   - window.print() ist ein No-op ohne PDF-Dateischreiben (isoliertes USERPROFILE).
   - HTTP 401 Basic Auth (/auth-test) wird im Headless sofort sauber abgebrochen ohne
     Haengen und ohne Dialog.

Aufruf (nach scripts/build-win.ps1):
    $env:PYTHONIOENCODING = "utf-8"
    python tests/dialogs.py
"""
import base64
from contextlib import ExitStack
import ctypes
from ctypes import wintypes
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
import struct
import sys
import tempfile
import threading
import time
import urllib.parse

import desktop as d
from offline_env import BUNDLE, cli, free_port, prepare_env

user32 = d.user32
WM_CLOSE = 0x0010
DIALOG_TITLE = 'Oxyd Dialog'
AUTH_EXPECTED_HEADER = 'Basic ' + base64.b64encode(b'oxyduser:secret42').decode('ascii')

user32.GetWindowTextW.argtypes = [wintypes.HWND, ctypes.c_wchar_p, ctypes.c_int]
user32.GetWindowTextW.restype = ctypes.c_int
user32.PostMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
user32.PostMessageW.restype = wintypes.BOOL
user32.IsWindow.argtypes = [wintypes.HWND]
user32.IsWindow.restype = wintypes.BOOL
user32.IsWindowVisible.argtypes = [wintypes.HWND]
user32.IsWindowVisible.restype = wintypes.BOOL
user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
user32.GetWindowThreadProcessId.restype = wintypes.DWORD
user32.EnumWindows.argtypes = [ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM), wintypes.LPARAM]
user32.EnumWindows.restype = wintypes.BOOL

GetClassNameW = user32.GetClassNameW
GetClassNameW.argtypes = [wintypes.HWND, ctypes.c_wchar_p, ctypes.c_int]
GetClassNameW.restype = ctypes.c_int

WNDENUM = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)

PAGE = """<!doctype html><html><head><meta charset="utf-8"><title>Dialog-Test</title></head>
<body style="padding:30px">
<h1>Dialog-Test</h1>
<button id="clickme" onclick="window.__userActivated = true; window.addEventListener('beforeunload', function(e){ e.preventDefault(); e.returnValue = ''; });">Aktivieren</button>
<a id="dl" href="/dl">DL</a>
</body></html>"""

DIALOG_SNAPSHOT_JS = """(() => {
    const r = document.documentElement;
    if (!r || r.dataset.ready !== '1') return null;
    const text = id => {
        const el = document.getElementById(id);
        return (el && !el.hidden && !el.closest('[hidden]')) ? (el.textContent || '') : '';
    };
    const val = id => {
        const el = document.getElementById(id);
        return (el && !el.hidden && !el.closest('[hidden]')) ? el.value : null;
    };
    const vis = id => {
        const el = document.getElementById(id);
        return !!(el && !el.hidden && !el.closest('[hidden]'));
    };
    return {
        ready: true,
        kind: r.dataset.kind || '',
        title: text('dialog-title'),
        subtitle: text('dialog-subtitle'),
        message: text('dialog-message'),
        value: val('field-value'),
        field_title: val('field-title'),
        field_url: val('field-url'),
        field_folder: val('field-folder'),
        field_user: val('field-user'),
        field_pass: val('field-pass'),
        has_primary: vis('btn-primary'),
        has_secondary: vis('btn-secondary'),
        has_danger: vis('btn-danger'),
        has_action: vis('btn-action'),
        has_close: vis('btn-close'),
        primary_label: text('btn-primary'),
        secondary_label: text('btn-secondary'),
        danger_label: text('btn-danger'),
        action_label: text('btn-action'),
        has_field_title: vis('field-title'),
        has_field_url: vis('field-url'),
        has_field_folder: vis('field-folder'),
        has_field_user: vis('field-user'),
        has_field_pass: vis('field-pass'),
    };
})()"""


class Handler(BaseHTTPRequestHandler):
    def handle_one_request(self):
        try:
            super().handle_one_request()
        except (ConnectionResetError, BrokenPipeError, TimeoutError):
            # Seitenwechsel schliesst laufende Sockets clientseitig abrupt ab – harmlos.
            self.close_connection = True

    def do_GET(self):
        if self.path.startswith('/dl'):
            body = b'OXYD-DIALOG-DOWNLOAD-INHALT\n'
            self.send_response(200)
            self.send_header('Content-Type', 'application/octet-stream')
            self.send_header('Content-Disposition', 'attachment; filename="oxyd-dialog-dl-test.txt"')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if self.path.startswith('/early'):
            body = (
                '<!doctype html><html><head><meta charset="utf-8"><title>Early</title>'
                '<script>window.__shimBeforeInline = window.__oxydPrintShimmed === true;</script>'
                '</head><body>Early</body></html>'
            ).encode('utf-8')
            self.send_response(200)
            self.send_header('Content-Type', 'text/html; charset=utf-8')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if self.path.startswith('/auth-test'):
            if self.headers.get('Authorization') == AUTH_EXPECTED_HEADER:
                body = (
                    '<!doctype html><html><head><meta charset="utf-8"><title>Auth OK</title></head>'
                    '<body>AUTH_OK</body></html>'
                ).encode('utf-8')
                self.send_response(200)
                self.send_header('Content-Type', 'text/html; charset=utf-8')
                self.send_header('Cache-Control', 'no-store')
                self.send_header('Content-Length', str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            else:
                body = b'Unauthorized'
                self.send_response(401)
                self.send_header('WWW-Authenticate', 'Basic realm="OxydAuthTest"')
                self.send_header('Content-Type', 'text/plain; charset=utf-8')
                self.send_header('Cache-Control', 'no-store')
                self.send_header('Content-Length', str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            return
        body = PAGE.encode('utf-8')
        self.send_response(200)
        self.send_header('Content-Type', 'text/html; charset=utf-8')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_args):
        pass


class SiteServer(ThreadingHTTPServer):
    daemon_threads = True


def hwnd_text(h: int) -> str:
    t = ctypes.create_unicode_buffer(1024)
    user32.GetWindowTextW(wintypes.HWND(h), t, 1024)
    return t.value


def hwnd_cls(h: int) -> str:
    c = ctypes.create_unicode_buffer(128)
    GetClassNameW(wintypes.HWND(h), c, 128)
    return c.value


class PROCESSENTRY32W(ctypes.Structure):
    _fields_ = [
        ('dwSize', wintypes.DWORD),
        ('cntUsage', wintypes.DWORD),
        ('th32ProcessID', wintypes.DWORD),
        ('th32DefaultHeapID', ctypes.c_size_t),
        ('th32ModuleID', wintypes.DWORD),
        ('cntThreads', wintypes.DWORD),
        ('th32ParentProcessID', wintypes.DWORD),
        ('pcPriClassBase', ctypes.c_long),
        ('dwFlags', wintypes.DWORD),
        ('szExeFile', ctypes.c_wchar * 260),
    ]


kernel32 = ctypes.WinDLL('kernel32', use_last_error=True)
kernel32.CreateToolhelp32Snapshot.argtypes = [wintypes.DWORD, wintypes.DWORD]
kernel32.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
kernel32.Process32FirstW.argtypes = [wintypes.HANDLE, ctypes.POINTER(PROCESSENTRY32W)]
kernel32.Process32FirstW.restype = wintypes.BOOL
kernel32.Process32NextW.argtypes = [wintypes.HANDLE, ctypes.POINTER(PROCESSENTRY32W)]
kernel32.Process32NextW.restype = wintypes.BOOL
kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
kernel32.CloseHandle.restype = wintypes.BOOL


def all_process_pairs() -> list[tuple[int, int]]:
    snap = kernel32.CreateToolhelp32Snapshot(0x00000002, 0)  # TH32CS_SNAPPROCESS
    invalid = wintypes.HANDLE(-1).value
    if snap is None or snap == invalid:
        return []
    out: list[tuple[int, int]] = []
    try:
        entry = PROCESSENTRY32W()
        entry.dwSize = ctypes.sizeof(PROCESSENTRY32W)
        if kernel32.Process32FirstW(snap, ctypes.byref(entry)):
            while True:
                out.append((int(entry.th32ProcessID), int(entry.th32ParentProcessID)))
                if not kernel32.Process32NextW(snap, ctypes.byref(entry)):
                    break
    finally:
        kernel32.CloseHandle(snap)
    return out


def our_tree_pids(root_pid: int) -> set[int]:
    out = {root_pid}
    pairs = all_process_pairs()
    changed = True
    while changed:
        changed = False
        for pid, ppid in pairs:
            if ppid in out and pid not in out:
                out.add(pid)
                changed = True
    return out


_PID_CACHE: dict[int, tuple[float, set[int]]] = {}


def cached_tree_pids(root_pid: int, max_age: float = 0.25) -> set[int]:
    now = time.time()
    ts, pids = _PID_CACHE.get(root_pid, (0.0, set()))
    if now - ts > max_age:
        pids = our_tree_pids(root_pid)
        _PID_CACHE[root_pid] = (now, pids)
    return pids


def find_dialog(root_pid: int, title_part: str | None = None, cls_name: str | None = None) -> int:
    pids = cached_tree_pids(root_pid, max_age=0.05)
    found = []

    def cb(hwnd, _lp):
        h = int(hwnd)
        if user32.IsWindowVisible(wintypes.HWND(h)):
            p = wintypes.DWORD()
            user32.GetWindowThreadProcessId(wintypes.HWND(h), ctypes.byref(p))
            if p.value in pids:
                t = hwnd_text(h)
                c = hwnd_cls(h)
                if (title_part is None or title_part.lower() in t.lower()) and (cls_name is None or c == cls_name):
                    found.append(h)
        return True

    user32.EnumWindows(WNDENUM(cb), 0)
    return found[0] if found else 0


def open_legacy_dialog_summary(root_pid: int) -> list[str]:
    pids = cached_tree_pids(root_pid, max_age=0.05)
    out = []

    def cb(hwnd, _lp):
        h = int(hwnd)
        if user32.IsWindowVisible(wintypes.HWND(h)):
            p = wintypes.DWORD()
            user32.GetWindowThreadProcessId(wintypes.HWND(h), ctypes.byref(p))
            if p.value in pids:
                cls = hwnd_cls(h)
                if cls in ('#32770', 'OxydPromptDialogWindow') or cls.startswith('WindowsForms10.'):
                    out.append(f'{cls}:{hwnd_text(h)!r}')
        return True

    user32.EnumWindows(WNDENUM(cb), 0)
    return out


def assert_no_legacy_dialogs(root_pid: int, context: str = '') -> None:
    """Beweist, dass kein alter grauer Win32-#32770-, OxydPromptDialogWindow-
    oder WinForms-Dialog im Prozessbaum existiert."""
    suffix = f' ({context})' if context else ''
    h32770 = find_dialog(root_pid, None, '#32770')
    assert h32770 == 0, f'Veralteter Win32-#32770-Dialog offen{suffix}: {hwnd_text(h32770)!r}'
    hprompt = find_dialog(root_pid, None, 'OxydPromptDialogWindow')
    assert hprompt == 0, f'Veralteter OxydPromptDialogWindow-Dialog offen{suffix}: {hwnd_text(hprompt)!r}'
    legacy = open_legacy_dialog_summary(root_pid)
    assert not legacy, f'Veraltete Win32-/WinForms-Dialoge offen{suffix}: {legacy}'


def close_open_legacy_dialogs(root_pid: int) -> None:
    for cls_name in ('OxydPromptDialogWindow', '#32770'):
        deadline = time.time() + 3
        while time.time() < deadline:
            h = find_dialog(root_pid, None, cls_name)
            if not h:
                break
            user32.PostMessageW(wintypes.HWND(h), WM_CLOSE, 0, 0)
            time.sleep(0.15)


def cdp_eval_gesture(ws_url: str, expr: str, timeout: float = 8.0):
    res = d.cdp_request(
        ws_url,
        'Runtime.evaluate',
        {'expression': expr, 'returnByValue': True, 'userGesture': True},
        timeout,
    )
    return res.get('result', {}).get('value')


def dialog_targets(port: str) -> list[dict]:
    out = []
    for t in d.all_targets(port):
        if t.get('type') != 'page':
            continue
        if t.get('title') == DIALOG_TITLE and t.get('webSocketDebuggerUrl'):
            out.append(t)
    return out


def bookmarks_bar_target(port: str) -> dict | None:
    for t in d.all_targets(port):
        if t.get('type') == 'page' and t.get('title') == 'Oxyd Lesezeichen':
            return t
    return None


def find_ready_dialog(
    port: str,
    root_pid: int,
    expected_kind: str | None = None,
    *,
    exclude_ids: set[str] | None = None,
) -> dict | None:
    excluded = exclude_ids or set()
    for t in dialog_targets(port):
        tid = t.get('id')
        ws_url = t.get('webSocketDebuggerUrl')
        if not tid or not ws_url or tid in excluded:
            continue
        try:
            info = cdp_eval_gesture(ws_url, DIALOG_SNAPSHOT_JS, timeout=3.0)
        except (OSError, ConnectionError, RuntimeError, ValueError):
            continue
        if not isinstance(info, dict) or not info.get('ready'):
            continue
        if expected_kind is not None and info.get('kind') != expected_kind:
            continue
        assert_no_legacy_dialogs(root_pid, f'Oxyd Dialog kind={info.get("kind")}')
        return {'id': tid, 'ws_url': ws_url, 'info': info}
    return None


def open_oxyd_dialog_summary(port: str) -> list[dict]:
    summary: list[dict] = []
    try:
        targets = dialog_targets(port)
    except Exception:  # noqa: BLE001
        return summary
    for t in targets:
        ws_url = t.get('webSocketDebuggerUrl')
        entry = {'id': t.get('id'), 'title': t.get('title')}
        if ws_url:
            try:
                snap = cdp_eval_gesture(ws_url, DIALOG_SNAPSHOT_JS, timeout=2.0)
                entry['snapshot'] = snap
            except Exception as exc:  # noqa: BLE001
                entry['err'] = str(exc)[:120]
        summary.append(entry)
    return summary


def wait_dialog(
    port: str,
    root_pid: int,
    expected_kind: str,
    *,
    exclude_ids: set[str] | None = None,
    timeout: float = 10.0,
) -> dict:
    deadline = time.time() + timeout
    last_error = None
    while time.time() < deadline:
        try:
            dlg = find_ready_dialog(port, root_pid, expected_kind, exclude_ids=exclude_ids)
            if dlg is not None:
                return dlg
        except AssertionError:
            raise
        except Exception as exc:  # noqa: BLE001
            last_error = exc
        time.sleep(0.08)
    raise AssertionError(
        f'Timeout ({timeout}s) beim Warten auf Oxyd Dialog kind={expected_kind!r}; '
        f'offen={open_oxyd_dialog_summary(port)}; legacy={open_legacy_dialog_summary(root_pid)}; '
        f'letzter Fehler={last_error}'
    )


def wait_dialog_closed(port: str, target_id: str, timeout: float = 8.0) -> None:
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            if all(t.get('id') != target_id for t in dialog_targets(port)):
                return
        except Exception:  # noqa: BLE001
            pass
        time.sleep(0.05)
    raise AssertionError(
        f'Oxyd Dialog {target_id!r} schloss sich nicht innerhalb von {timeout}s: '
        f'{open_oxyd_dialog_summary(port)}'
    )


def wait_no_dialogs(port: str, timeout: float = 6.0) -> None:
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            if not dialog_targets(port):
                return
        except Exception:  # noqa: BLE001
            pass
        time.sleep(0.05)
    raise AssertionError(f'Es sind noch Oxyd-Dialoge offen: {open_oxyd_dialog_summary(port)}')


def dialog_set_field(ws_url: str, field_id: str, value: str) -> None:
    expr = f"""(() => {{
        const el = document.getElementById({json.dumps(field_id)});
        if (!el || el.hidden || el.closest('[hidden]')) {{
            throw new Error('Feld nicht sichtbar: ' + {json.dumps(field_id)});
        }}
        el.focus();
        el.value = {json.dumps(value)};
        el.dispatchEvent(new Event('input', {{ bubbles: true }}));
        el.dispatchEvent(new Event('change', {{ bubbles: true }}));
        return el.value;
    }})()"""
    actual = cdp_eval_gesture(ws_url, expr, timeout=8.0)
    assert actual == value, f'Feld #{field_id} erhielt {actual!r} statt {value!r}'


def dialog_click(port: str, dlg: dict, btn_id: str, *, wait_closed: bool = True) -> None:
    expr = f"""(() => {{
        const btn = document.getElementById({json.dumps(btn_id)});
        if (!btn || btn.hidden || btn.disabled || btn.closest('[hidden]')) {{
            throw new Error('Button nicht klickbar: ' + {json.dumps(btn_id)});
        }}
        btn.click();
        return 'clicked';
    }})()"""
    try:
        res = cdp_eval_gesture(dlg['ws_url'], expr, timeout=8.0)
        assert res == 'clicked', f'Klick auf #{btn_id} lieferte {res!r}'
    except (OSError, ConnectionError):
        # Beim Klick schliesst Oxyd das Dialogfenster sofort; falls der WebSocket waehrend
        # der Antwort bereits abgebaut wurde, zaehlt das Verschwinden des Targets.
        if not wait_closed:
            return
    if wait_closed:
        wait_dialog_closed(port, dlg['id'], timeout=8.0)


def close_open_all_dialogs(port: str, root_pid: int) -> None:
    try:
        for t in dialog_targets(port):
            ws_url = t.get('webSocketDebuggerUrl')
            if not ws_url:
                continue
            for btn_id in ('btn-close', 'btn-secondary', 'btn-primary'):
                try:
                    cdp_eval_gesture(
                        ws_url,
                        f"(() => {{ const b = document.getElementById({json.dumps(btn_id)}); "
                        "if (b && !b.hidden && !b.disabled) { b.click(); return true; } return false; })()",
                        timeout=2.0,
                    )
                    break
                except Exception:  # noqa: BLE001
                    continue
    except Exception:  # noqa: BLE001
        pass
    close_open_legacy_dialogs(root_pid)


class Cdp:
    """Kleiner WebSocket-CDP-Client (stdlib) mit userGesture und awaitPromise."""

    def __init__(self, ws_url: str):
        parsed = urllib.parse.urlparse(ws_url)
        self.sock = socket.create_connection((parsed.hostname, parsed.port), timeout=15)
        key = base64.b64encode(os.urandom(16)).decode('ascii')
        path = parsed.path + (('?' + parsed.query) if parsed.query else '')
        self.sock.sendall(
            f'GET {path} HTTP/1.1\r\nHost: {parsed.hostname}:{parsed.port}\r\n'
            f'Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n'
            'Sec-WebSocket-Version: 13\r\n\r\n'.encode('ascii')
        )
        buf = b''
        while b'\r\n\r\n' not in buf:
            buf += self.sock.recv(4096)
        self.rest = buf.split(b'\r\n\r\n', 1)[1]
        self.id = 0

    def close(self):
        try:
            self.sock.close()
        except OSError:
            pass

    def _send(self, text: str) -> None:
        data = text.encode('utf-8')
        hdr = bytearray([0x81])
        n = len(data)
        if n < 126:
            hdr.append(0x80 | n)
        elif n < 65536:
            hdr.append(0x80 | 126)
            hdr.extend(struct.pack('!H', n))
        else:
            hdr.append(0x80 | 127)
            hdr.extend(struct.pack('!Q', n))
        mask = os.urandom(4)
        hdr.extend(mask)
        self.sock.sendall(bytes(hdr) + bytes(c ^ mask[i % 4] for i, c in enumerate(data)))

    def _rx(self, n: int) -> bytes:
        while len(self.rest) < n:
            ch = self.sock.recv(65536)
            if not ch:
                raise ConnectionError('CDP-Verbindung geschlossen')
            self.rest += ch
        out, self.rest = self.rest[:n], self.rest[n:]
        return out

    def _recv_msg(self) -> dict:
        msg = bytearray()
        while True:
            b0, b1 = self._rx(2)
            fin = bool(b0 & 0x80)
            opcode = b0 & 0x0F
            ln = b1 & 0x7F
            if ln == 126:
                (ln,) = struct.unpack('!H', self._rx(2))
            elif ln == 127:
                (ln,) = struct.unpack('!Q', self._rx(8))
            mask = self._rx(4) if (b1 & 0x80) else None
            payload = self._rx(ln)
            if mask:
                payload = bytes(c ^ mask[i % 4] for i, c in enumerate(payload))
            if opcode == 0x9:
                continue
            if opcode == 0x8:
                raise ConnectionError('CDP-WebSocket geschlossen')
            if opcode in (0, 1, 2):
                msg.extend(payload)
                if fin:
                    return json.loads(msg.decode('utf-8'))

    def call(self, method: str, params: dict | None = None, timeout: float = 15) -> dict:
        self.id += 1
        rid = self.id
        self._send(json.dumps({'id': rid, 'method': method, 'params': params or {}}))
        self.sock.settimeout(timeout)
        while True:
            m = self._recv_msg()
            if m.get('id') == rid:
                if 'error' in m:
                    raise RuntimeError(str(m['error']))
                return m.get('result', {})

    def eval(self, expr: str, timeout: float = 10):
        r = self.call(
            'Runtime.evaluate',
            {'expression': expr, 'returnByValue': True, 'userGesture': True, 'awaitPromise': True},
            timeout,
        )
        if 'exceptionDetails' in r:
            raise RuntimeError(str(r['exceptionDetails'])[:300])
        return r.get('result', {}).get('value')


def run_async(c: Cdp, expr: str, timeout: float = 12) -> tuple[threading.Thread, dict]:
    box: dict = {}

    def worker():
        try:
            box['r'] = c.eval(expr, timeout)
        except Exception as exc:  # noqa: BLE001 - Fehler wird im Hauptthread bewertet
            box['err'] = str(exc)[:250]

    t = threading.Thread(target=worker, daemon=True)
    t.start()
    return t, box


def wait_result(t: threading.Thread, box: dict, label: str):
    t.join(timeout=15)
    assert not t.is_alive(), f'Timeout beim JS-Ausdruck {label}: {box}'
    if 'err' in box:
        raise AssertionError(f'JS-Fehler bei {label}: {box["err"]}')
    return box.get('r')


def phase_window(tmp: Path) -> None:
    site1 = SiteServer(('127.0.0.1', 0), Handler)
    site2 = SiteServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=site1.serve_forever, daemon=True).start()
    threading.Thread(target=site2.serve_forever, daemon=True).start()
    url1 = f'http://127.0.0.1:{site1.server_port}/'
    url2 = f'http://127.0.0.1:{site2.server_port}/'

    env = prepare_env(tmp / 'win-env')
    env['OXYD_PROFILE'] = 'uitest'
    # USERPROFILE isolieren, damit Downloads und PDFs garantiert im Temp-Baum landen.
    up = tmp / 'fake-userprofile'
    up.mkdir(parents=True, exist_ok=True)
    env['USERPROFILE'] = str(up)
    bookmarks_file = Path(env['APPDATA']) / 'Oxyd' / 'uitest.bookmarks.json'

    started_after = time.time()
    b = d.Browser(env, 'dialogs-test')
    c1 = c2 = None
    try:
        d.wait_until('CDP und Fenster', lambda: d.all_targets(b.port) or None, timeout=30)
        b.wait_ready()
        d.force_foreground(b.hwnd)
        ws = d.user_tabs(b.port)[0]['webSocketDebuggerUrl']
        c1 = Cdp(ws)
        c2 = Cdp(ws)
        c1.call('Page.enable')
        c1.call('Page.navigate', {'url': url1})
        d.wait_until('Seite geladen', lambda: c1.eval('document.readyState') == 'complete', timeout=10)
        time.sleep(0.4)

        # 1) alert
        t, box = run_async(c1, "alert('Hallo Oxyd'); 'fertig'")
        dlg = wait_dialog(b.port, b.proc.pid, 'alert', timeout=10)
        assert 'Hallo Oxyd' in dlg['info']['message'], f'Unerwartete Alert-Nachricht: {dlg["info"]}'
        assert dlg['info']['has_primary'], f'Primary-Button fehlt im Alert: {dlg["info"]}'
        dialog_click(b.port, dlg, 'btn-primary')
        assert wait_result(t, box, 'alert') == 'fertig'
        assert_no_legacy_dialogs(b.proc.pid, 'nach alert')
        print('OK: alert() zeigt modernen Oxyd-Dialog (kind=alert, kein #32770) und kehrt nach OK zurueck', flush=True)

        # 2) confirm
        t, box = run_async(c1, "confirm('Ja?')")
        dlg = wait_dialog(b.port, b.proc.pid, 'confirm', timeout=10)
        assert 'Ja?' in dlg['info']['message'], f'Unerwartete Confirm-Nachricht: {dlg["info"]}'
        assert dlg['info']['has_primary'] and dlg['info']['has_secondary'], f'Buttons fehlen im Confirm: {dlg["info"]}'
        dialog_click(b.port, dlg, 'btn-primary')
        assert wait_result(t, box, 'confirm ok') is True

        t, box = run_async(c1, "confirm('Nein?')")
        dlg = wait_dialog(b.port, b.proc.pid, 'confirm', timeout=10)
        assert 'Nein?' in dlg['info']['message'], f'Unerwartete Confirm-Nachricht 2: {dlg["info"]}'
        dialog_click(b.port, dlg, 'btn-secondary')
        assert wait_result(t, box, 'confirm cancel') is False
        assert_no_legacy_dialogs(b.proc.pid, 'nach confirm')
        print('OK: confirm() liefert True (#btn-primary) und False (#btn-secondary)', flush=True)

        # 3) prompt
        t, box = run_async(c1, "prompt('Wie heisst du?', 'StandardName')")
        dlg = wait_dialog(b.port, b.proc.pid, 'prompt', timeout=10)
        assert 'Wie heisst du?' in dlg['info']['message'], f'Unerwartete Prompt-Nachricht: {dlg["info"]}'
        assert dlg['info']['value'] == 'StandardName', f'Unerwarteter Initialwert in #field-value: {dlg["info"]}'
        dialog_set_field(dlg['ws_url'], 'field-value', 'Dominik Antwort 42')
        dialog_click(b.port, dlg, 'btn-primary')
        assert wait_result(t, box, 'prompt ok') == 'Dominik Antwort 42'

        t, box = run_async(c1, "prompt('Nochmal?')")
        dlg = wait_dialog(b.port, b.proc.pid, 'prompt', timeout=10)
        dialog_click(b.port, dlg, 'btn-secondary')
        assert wait_result(t, box, 'prompt cancel') is None
        assert_no_legacy_dialogs(b.proc.pid, 'nach prompt')
        # Zeitmarke nach den 5 bisherigen JS-Dialogen (1 alert + 2 confirm + 2 prompt),
        # damit das 10-s-Rate-Limit-Fenster fuer den Spam-Test 7c garantiert frei ist.
        js_dialog_window_mark = time.monotonic()
        print('OK: prompt() fuellt #field-value (kein OxydPromptDialogWindow) und liefert None bei Abbrechen', flush=True)

        # 4) Notification-Berechtigung (auf zwei Origins: Zulassen -> granted, Blockieren -> denied)
        t, box = run_async(c1, 'Notification.requestPermission()')
        dlg = wait_dialog(b.port, b.proc.pid, 'permission', timeout=10)
        perm1_text = f"{dlg['info']['title']} {dlg['info']['message']}"
        assert f'127.0.0.1:{site1.server_port}' in perm1_text, f'Origin fehlt im Permission-Dialog: {dlg["info"]}'
        assert 'benachrichtigung' in perm1_text.lower(), f'Berechtigungstext fehlt: {dlg["info"]}'
        assert dlg['info']['primary_label'] == 'Zulassen', f'Primary-Label falsch: {dlg["info"]}'
        assert dlg['info']['secondary_label'] == 'Blockieren', f'Secondary-Label falsch: {dlg["info"]}'
        dialog_click(b.port, dlg, 'btn-primary')
        assert wait_result(t, box, 'notification ja') == 'granted'

        c1.call('Page.navigate', {'url': url2})
        d.wait_until('Zweite Origin geladen', lambda: c1.eval('document.readyState') == 'complete', timeout=10)
        time.sleep(0.3)
        t, box = run_async(c1, 'Notification.requestPermission()')
        dlg = wait_dialog(b.port, b.proc.pid, 'permission', timeout=10)
        perm2_text = f"{dlg['info']['title']} {dlg['info']['message']}"
        assert f'127.0.0.1:{site2.server_port}' in perm2_text, f'Origin 2 fehlt im Permission-Dialog: {dlg["info"]}'
        assert 'benachrichtigung' in perm2_text.lower(), f'Berechtigungstext 2 fehlt: {dlg["info"]}'
        dialog_click(b.port, dlg, 'btn-secondary')  # Blockieren
        assert wait_result(t, box, 'notification nein') == 'denied'
        assert_no_legacy_dialogs(b.proc.pid, 'nach Notification-Permission')
        print('OK: Notification-Berechtigung zeigt Permission-Bubble (Zulassen=granted, Blockieren=denied)', flush=True)

        # 5) Kamera-Anfrage: mit Permission-Bubble -> immer Blockieren (kein Stream),
        #    ohne Webcam -> sofortiger Geraetefehler statt Haengen
        t, box = run_async(
            c1,
            "(async () => { try { const s = await navigator.mediaDevices.getUserMedia({video: true}); s.getTracks().forEach(x => x.stop()); return 'STREAM'; } catch (e) { return e.name; } })()",
        )
        cam_res = d.wait_until(
            'Media-Permission-Bubble oder sofortiges Promise-Ende',
            lambda: find_ready_dialog(b.port, b.proc.pid, 'permission') or (not t.is_alive() and 'done' or None),
            timeout=10,
        )
        if isinstance(cam_res, dict):
            cam_text = f"{cam_res['info']['title']} {cam_res['info']['message']}"
            assert f'127.0.0.1:{site2.server_port}' in cam_text, f'Origin fehlt im Kamera-Dialog: {cam_res["info"]}'
            assert any(word in cam_text.lower() for word in ('kamera', 'medien')), (
                f'Kamera-/Medientext fehlt im Permission-Dialog: {cam_res["info"]}'
            )
            dialog_click(b.port, cam_res, 'btn-secondary')  # Immer Blockieren!
            gum = wait_result(t, box, 'camera blockieren')
            assert gum == 'NotAllowedError', f'Nach Blockieren erwartet NotAllowedError, bekam: {gum!r}'
            assert_no_legacy_dialogs(b.proc.pid, 'nach Kamera-Blockieren')
            print('OK: Kamera-Anfrage zeigt Permission-Bubble und respektiert Blockieren (NotAllowedError, kein Stream)', flush=True)
        else:
            assert_no_legacy_dialogs(b.proc.pid, 'Kamera ohne Dialog')
            gum = wait_result(t, box, 'camera ohne Dialog')
            assert gum in ('NotFoundError', 'NotAllowedError', 'NotReadableError'), f'Unerwartetes Kamera-Ergebnis: {gum!r}'
            print(f'OK: Kamera-Anfrage haengt nicht auch ohne angeschlossene Kamera ({gum})', flush=True)

        # 6) Download direkt in <USERPROFILE>/Downloads ohne Dialog.
        c1.call('Page.navigate', {'url': url1})
        d.wait_until('Seite erneut geladen', lambda: c1.eval('document.readyState') == 'complete', timeout=10)
        dl_dir = up / 'Downloads'
        c1.eval("document.getElementById('dl').click()")
        expected_file = dl_dir / 'oxyd-dialog-dl-test.txt'
        d.wait_until(
            'Download-Datei im Downloads-Ordner',
            lambda: expected_file.is_file() and expected_file.stat().st_size > 10 or None,
            timeout=10,
        )
        time.sleep(0.5)
        assert_no_legacy_dialogs(b.proc.pid, 'Standard-Download')
        assert not dialog_targets(b.port), f'Unerwarteter Oxyd-Dialog beim Standard-Download: {open_oxyd_dialog_summary(b.port)}'
        assert expected_file.read_bytes() == b'OXYD-DIALOG-DOWNLOAD-INHALT\n', 'Download-Inhalt stimmt nicht'
        print(f'OK: Download ohne Dialog direkt im Downloads-Ordner ({expected_file})', flush=True)

        # 7) Strg+P -> PDF-Export + moderner nicht-blockierender Toast (kein #32770).
        wait_no_dialogs(b.port, timeout=4)
        before_ctrlp_pdfs = set(dl_dir.glob('*.pdf')) if dl_dir.exists() else set()
        d.type_key(b.hwnd, ord('P'), ctrl=True)
        dlg_toast = wait_dialog(b.port, b.proc.pid, 'toast', timeout=15)
        assert 'PDF gespeichert' in dlg_toast['info']['title'], f'Unerwarteter PDF-Toast-Titel: {dlg_toast["info"]}'
        assert dlg_toast['info']['has_action'], f'#btn-action fehlt im PDF-Toast: {dlg_toast["info"]}'
        assert dlg_toast['info']['has_close'], f'#btn-close fehlt im PDF-Toast: {dlg_toast["info"]}'
        # Nicht-blockierend: Seite reagiert waehrend der Toast noch offen ist.
        assert c1.eval('1 + 1') == 2, 'PDF-Toast blockierte die Webseite'
        new_ctrlp_pdfs = d.wait_until(
            'PDF-Datei aus Strg+P im Downloads-Ordner',
            lambda: list(set(dl_dir.glob('*.pdf')) - before_ctrlp_pdfs) or None,
            timeout=10,
        )
        assert len(new_ctrlp_pdfs) == 1, f'Erwartet genau 1 neue PDF durch Strg+P, gefunden: {new_ctrlp_pdfs}'
        pdf_file = new_ctrlp_pdfs[0].resolve()
        assert pdf_file.is_relative_to(up.resolve()), f'PDF ausserhalb isoliertem Profil: {pdf_file}'
        assert pdf_file.name in dlg_toast['info']['message'], (
            f'PDF-Dateiname {pdf_file.name!r} fehlt im Toast-Text: {dlg_toast["info"]["message"]!r}'
        )
        data = pdf_file.read_bytes()
        assert data.startswith(b'%PDF') and len(data) > 1000, f'Ungueltige PDF-Datei ({len(data)} Bytes)'
        dialog_click(b.port, dlg_toast, 'btn-close')
        wait_no_dialogs(b.port, timeout=5)
        assert_no_legacy_dialogs(b.proc.pid, 'nach PDF-Toast')
        print(f'OK: Strg+P speichert PDF ({len(data)} Bytes) mit modernem Toast (kind=toast, #btn-action, #btn-close)', flush=True)

        # 7b) window.print()-Shim (in on_context_created synchron im Renderer):
        #     - schon vor Inline-Skript im <head> aktiv (kein Ladezeit-Race),
        #     - in iframes aktiv, unveraenderbar und Token nicht auf window,
        #     - ignoriert gefaelschte oxyd-print-URLs ohne Token,
        #     - echtes window.print() laeuft auch mit ueberschriebenem window.Image
        #       (Closure hielt ImgCtor) STILL als PDF ohne Toast/Dialog durch.
        c1.call('Page.navigate', {'url': url1 + 'early'})
        d.wait_until('Early-Seite geladen', lambda: c1.eval('document.readyState') == 'complete' or None, timeout=10)
        assert c1.eval('window.__shimBeforeInline') is True, 'window.print-Shim kam zu spaet (Inline-<script> war schon vor dem Shim dran)!'
        c1.call('Page.navigate', {'url': url1})
        d.wait_until('Zurueck auf Startseite', lambda: c1.eval('location.href') == url1 and c1.eval('document.readyState') == 'complete' or None, timeout=10)
        d.wait_until('window.print-Shim injiziert', lambda: c1.eval('window.__oxydPrintShimmed === true') or None, timeout=8)

        immutable = c1.eval(
            "(() => { const orig = window.print; try { window.print = () => 'x'; } catch (_) {} return orig === window.print && typeof window.print === 'function'; })()"
        )
        assert immutable, 'window.print laesst sich ueberschreiben (Shim nicht hart genug)!'
        assert 'oxyd-print' not in c1.eval('window.print.toString()'), 'Token ist ueber window.print.toString() sichtbar!'
        leaked = c1.eval(
            "Object.getOwnPropertyNames(window).filter(k => { try { return typeof window[k] === 'string' && window[k].includes('oxyd-print:'); } catch (_) { return false; } }).length"
        )
        assert leaked == 0, 'Das oxyd-print-Token liegt als String auf window!'

        iframe_ok = c1.eval(
            "(() => { const f = document.createElement('iframe'); f.src = 'about:blank'; document.body.appendChild(f); return 'added'; })()"
        )
        assert iframe_ok == 'added'
        d.wait_until('iframe-Shim aktiv', lambda: c1.eval("document.querySelector('iframe').contentWindow.__oxydPrintShimmed === true") or None, timeout=8)
        before_pdfs = set(dl_dir.glob('*.pdf'))

        # Gefaelschte oxyd-print-URLs ohne Token loesen nichts aus.
        c1.eval("(() => { const im = new Image(); im.src = 'oxyd-print://export?token=forged&p=1'; document.body.appendChild(im); return 'sent'; })()")
        time.sleep(2.0)
        assert not dialog_targets(b.port), f'Gefaelschte oxyd-print-Anfrage oeffnete einen Dialog: {open_oxyd_dialog_summary(b.port)}'
        assert_no_legacy_dialogs(b.proc.pid, 'forged oxyd-print')
        assert set(dl_dir.glob('*.pdf')) == before_pdfs, 'Gefaelschte oxyd-print-Anfrage hat eine PDF-Datei erzeugt!'

        # Echtes window.print() mit boesem window.Image-Override -> Closure-ImgCtor schuetzt, PDF entsteht STILL.
        c1.eval("window.__savedImage = window.Image; window.Image = function() { throw new Error('Image ueberschrieben'); }; 'trap-set'")
        c1.eval("window.print(); window.__afterPrint = true; 'eval-fertig'")
        c1.eval("window.Image = window.__savedImage; delete window.__savedImage; 'restored'")
        assert c1.eval('window.__afterPrint') is True, 'Seite blockiert nach window.print()'
        new_pdfs = d.wait_until('Stille window.print()-PDF im Downloads-Ordner', lambda: list(set(dl_dir.glob('*.pdf')) - before_pdfs) or None, timeout=15)
        assert len(new_pdfs) == 1, f'Erwartet genau 1 neue PDF durch window.print(), gefunden: {new_pdfs}'
        pdf2 = new_pdfs[0].resolve()
        assert pdf2.is_relative_to(up.resolve()) and pdf2.read_bytes().startswith(b'%PDF'), f'Ungueltige window.print()-PDF: {pdf2}'
        time.sleep(0.5)
        assert not dialog_targets(b.port), f'Skript-window.print() oeffnete trotz Still-Export einen Dialog: {open_oxyd_dialog_summary(b.port)}'
        assert_no_legacy_dialogs(b.proc.pid, 'window.print silent')

        # Direkt danach: weitere window.print()-Aufrufe aus Hauptframe UND iframe muessen
        # nicht einfrieren, keine Dialoge oeffnen und wegen der 15-s-Bremse KEINE weiteren PDFs erzeugen.
        after_burst = set(dl_dir.glob('*.pdf'))
        burst = c1.eval(
            "(() => { const w = document.querySelector('iframe').contentWindow; for (let i = 0; i < 5; i++) { window.print(); w.print(); } return 'burst-done'; })()"
        )
        assert burst == 'burst-done', 'window.print()-Schleife hat die Seite blockiert'
        time.sleep(2.0)
        assert set(dl_dir.glob('*.pdf')) == after_burst, '15-s-Skriptbremse hat nicht gehalten: weitere PDFs wurden erzeugt'
        assert not dialog_targets(b.port), f'Nach window.print()-Schleife ist ein Dialog offen: {open_oxyd_dialog_summary(b.port)}'
        assert_no_legacy_dialogs(b.proc.pid, 'window.print burst')
        print(f'OK: window.print() (vor Inline-Skript aktiv, Image-Trap-sicher) schreibt still PDF ({pdf2.name}); iframe-fest, gedrosselt und Token-geschuetzt', flush=True)

        # 7c) Alert-Spam-Schutz: 7 Alerts duerfen hoechstens 5 sichtbare Dialoge zeigen;
        #     die uebrigen 2 muessen ohne eigenes Wegklicken durchlaufen.
        remaining_window = 10.5 - (time.monotonic() - js_dialog_window_mark)
        if remaining_window > 0:
            time.sleep(remaining_window)
        c1.call('Page.navigate', {'url': url1 + '?spam-reset=1'})
        d.wait_until('Spam-Testseite geladen', lambda: c1.eval('document.readyState') == 'complete', timeout=10)
        time.sleep(0.3)
        t_spam, box_spam = run_async(c1, "for (let i = 0; i < 7; i++) alert('Spam ' + i); '7-alerts-verarbeitet'", timeout=30)
        shown_dialogs = 0
        handled_ids: set[str] = set()
        spam_deadline = time.time() + 20
        while time.time() < spam_deadline and t_spam.is_alive():
            dlg_sp = find_ready_dialog(b.port, b.proc.pid, 'alert', exclude_ids=handled_ids)
            if dlg_sp:
                handled_ids.add(dlg_sp['id'])
                shown_dialogs += 1
                assert shown_dialogs <= 5, f'Spam-Bremse verletzt: schon {shown_dialogs} sichtbare Alert-Dialoge aufgegangen (Limit 5)!'
                dialog_click(b.port, dlg_sp, 'btn-primary')
            else:
                time.sleep(0.06)
        assert wait_result(t_spam, box_spam, '7-alerts-spam') == '7-alerts-verarbeitet', f'Spam-Loop hat JS blockiert: {box_spam}'
        assert shown_dialogs >= 1, 'Kein einziger Alert-Dialog wurde gezeigt – Spam-Test lief ins Leere'
        wait_no_dialogs(b.port, timeout=5)
        assert_no_legacy_dialogs(b.proc.pid, 'nach Alert-Spam')
        print(f'OK: Alert-Spam (7 Alerts) zeigt nur {shown_dialogs} sichtbare Oxyd-Dialoge (<= 5); Rest laeuft ohne Klick durch', flush=True)

        # 8) beforeunload: echter Klick (User-Aktivierung) auf frischer Seite,
        #    dann Navigation per location.href (wie ein Link-Klick, nicht CDP-Automation).
        c1.call('Page.navigate', {'url': url1})
        d.wait_until('Saubere Seite fuer beforeunload geladen', lambda: c1.eval('location.href') == url1 and c1.eval('document.readyState') == 'complete' or None, timeout=10)
        time.sleep(0.4)

        def click_activate():
            d.force_foreground(b.hwnd)
            r = json.loads(c1.eval("JSON.stringify(document.getElementById('clickme').getBoundingClientRect())"))
            c1.call('Input.dispatchMouseEvent', {'type': 'mouseMoved', 'x': r['x'] + 8, 'y': r['y'] + 8})
            c1.call('Input.dispatchMouseEvent', {'type': 'mousePressed', 'x': r['x'] + 8, 'y': r['y'] + 8, 'button': 'left', 'buttons': 1, 'clickCount': 1})
            c1.call('Input.dispatchMouseEvent', {'type': 'mouseReleased', 'x': r['x'] + 8, 'y': r['y'] + 8, 'button': 'left', 'buttons': 0, 'clickCount': 1})

        activated = False
        for _ in range(3):
            click_activate()
            deadline = time.time() + 3
            while time.time() < deadline:
                if c1.eval('window.__userActivated === true') is True:
                    activated = True
                    break
                time.sleep(0.2)
            if activated:
                break
        assert activated, 'Klick auf #clickme hat Listener nicht aktiviert'
        time.sleep(0.3)

        # Attempt 1: Bleiben (#btn-secondary) -> muss auf url1 bleiben und Dialog schliessen.
        t_bu1, box_bu1 = run_async(c2, f"location.href = {json.dumps(url2 + '?from=1')}; 'started'", timeout=15)
        try:
            dlg_bu1 = wait_dialog(b.port, b.proc.pid, 'beforeunload', timeout=10)
        except Exception as exc:
            raise AssertionError(
                f'beforeunload-Dialog 1 nicht erschienen: {exc}; box={box_bu1}; url={c1.eval("location.href")!r}; '
                f'aktiv={c1.eval("window.__userActivated")!r}'
            ) from exc
        assert dlg_bu1['info']['primary_label'] == 'Verlassen', f'Primary-Label falsch: {dlg_bu1["info"]}'
        assert dlg_bu1['info']['secondary_label'] == 'Bleiben', f'Secondary-Label falsch: {dlg_bu1["info"]}'
        dialog_click(b.port, dlg_bu1, 'btn-secondary')  # Bleiben
        t_bu1.join(timeout=10)
        assert not t_bu1.is_alive(), f'Navigation-Thread 1 haengt nach Bleiben: {box_bu1}'
        time.sleep(0.5)
        now_url = c1.eval('location.href')
        assert now_url == url1, f'Nach Bleiben im beforeunload nicht auf {url1} geblieben: {now_url} (box={box_bu1})'
        wait_no_dialogs(b.port, timeout=4)
        assert_no_legacy_dialogs(b.proc.pid, 'beforeunload Bleiben')

        time.sleep(0.6)
        # Attempt 2: Verlassen (#btn-primary) -> muss auf url2 navigieren.
        t_bu2, box_bu2 = run_async(c2, f"location.href = {json.dumps(url2 + '?from=2')}; 'started'", timeout=15)
        try:
            dlg_bu2 = wait_dialog(b.port, b.proc.pid, 'beforeunload', timeout=10)
        except Exception as exc:
            raise AssertionError(
                f'beforeunload-Dialog 2 nicht erschienen: {exc}; box={box_bu2}; url={c1.eval("location.href")!r}'
            ) from exc
        dialog_click(b.port, dlg_bu2, 'btn-primary')  # Verlassen
        t_bu2.join(timeout=10)
        assert not t_bu2.is_alive(), f'Navigation-Thread 2 haengt nach Verlassen: {box_bu2}'
        d.wait_until(
            'Zu url2 navigiert',
            lambda: (u := c1.eval('location.href')) != url1 and u.startswith(url2) or None,
            timeout=10,
        )
        wait_no_dialogs(b.port, timeout=4)
        assert_no_legacy_dialogs(b.proc.pid, 'beforeunload Verlassen')
        print('OK: beforeunload zeigt modernen Dialog (#btn-secondary Bleiben / #btn-primary Verlassen)', flush=True)

        # 9) HTTP Basic Auth (dataset.kind === 'auth'):
        #    a) Abbrechen (#btn-secondary) auf site2/auth-test -> kein AUTH_OK, kein Haengen.
        #    b) Anmelden (#field-user / #field-pass / #btn-primary) auf site1/auth-test -> AUTH_OK.
        def start_nav(target_url: str) -> tuple[threading.Thread, dict]:
            nav_box: dict = {}

            def worker():
                try:
                    nav_box['r'] = c2.call('Page.navigate', {'url': target_url}, timeout=20)
                except Exception as exc:  # noqa: BLE001
                    nav_box['err'] = str(exc)[:250]

            th = threading.Thread(target=worker, daemon=True)
            th.start()
            return th, nav_box

        auth_cancel_url = url2 + 'auth-test'
        t_auth_c, box_auth_c = start_nav(auth_cancel_url)
        dlg_auth_c = wait_dialog(b.port, b.proc.pid, 'auth', timeout=10)
        auth_c_text = f"{dlg_auth_c['info']['title']} {dlg_auth_c['info']['subtitle']} {dlg_auth_c['info']['message']}"
        assert '127.0.0.1' in auth_c_text, f'Host fehlt im Auth-Dialog: {dlg_auth_c["info"]}'
        assert 'OxydAuthTest' in auth_c_text, f'Realm fehlt im Auth-Dialog: {dlg_auth_c["info"]}'
        assert dlg_auth_c['info']['has_field_user'] and dlg_auth_c['info']['has_field_pass'], (
            f'Auth-Eingabefelder fehlen: {dlg_auth_c["info"]}'
        )
        dialog_click(b.port, dlg_auth_c, 'btn-secondary')
        t_auth_c.join(timeout=12)
        assert not t_auth_c.is_alive(), f'Auth-Cancel-Navigation haengt: {box_auth_c}'
        d.wait_until(
            '401-Seite nach Auth-Abbruch geladen',
            lambda: c1.eval('location.href') == auth_cancel_url and c1.eval('document.readyState') == 'complete' or None,
            timeout=10,
        )
        canceled_body = c1.eval('document.body ? document.body.innerText : ""') or ''
        assert 'AUTH_OK' not in canceled_body, f'Auth-Abbruch duerfte nicht authentifizieren: {canceled_body!r}'
        wait_no_dialogs(b.port, timeout=4)

        auth_url = url1 + 'auth-test'
        t_auth, box_auth = start_nav(auth_url)
        dlg_auth = wait_dialog(b.port, b.proc.pid, 'auth', timeout=10)
        auth_text = f"{dlg_auth['info']['title']} {dlg_auth['info']['subtitle']} {dlg_auth['info']['message']}"
        assert '127.0.0.1' in auth_text, f'Host fehlt im Auth-Dialog: {dlg_auth["info"]}'
        assert 'OxydAuthTest' in auth_text, f'Realm fehlt im Auth-Dialog: {dlg_auth["info"]}'
        dialog_set_field(dlg_auth['ws_url'], 'field-user', 'oxyduser')
        dialog_set_field(dlg_auth['ws_url'], 'field-pass', 'secret42')
        dialog_click(b.port, dlg_auth, 'btn-primary')
        t_auth.join(timeout=15)
        assert not t_auth.is_alive(), f'Auth-Navigation haengt nach Anmelden: {box_auth}'
        assert 'err' not in box_auth, f'Auth-Navigation fehlgeschlagen: {box_auth}'
        d.wait_until(
            'Authentifizierte Seite zeigt AUTH_OK',
            lambda: (
                c1.eval('location.href') == auth_url
                and c1.eval('document.readyState') == 'complete'
                and 'AUTH_OK' in (c1.eval('document.body ? document.body.innerText : ""') or '')
            ) or None,
            timeout=10,
        )
        wait_no_dialogs(b.port, timeout=4)
        assert_no_legacy_dialogs(b.proc.pid, 'nach HTTP Basic Auth')
        print('OK: HTTP Basic Auth zeigt modernen Auth-Dialog (Abbrechen + Anmeldung -> AUTH_OK)', flush=True)

        # 10) Moderner Lesezeichen-Editor-Bubble (dataset.kind === 'bookmark'):
        #     Strg+D speichert sofort, Klick auf den gespeicherten Stern ("Oxyd Lesezeichen-Stern")
        #     oeffnet die moderne Editor-Bubble (kein Win32/PowerShell), Titel aendern speichert in
        #     bookmarks.json und aktualisiert die Lesezeichenleiste, #btn-danger entfernt sauber.
        c1.call('Page.navigate', {'url': url1})
        d.wait_until(
            'Seite fuer Lesezeichen-Editor geladen',
            lambda: c1.eval('location.href') == url1 and c1.eval('document.readyState') == 'complete' or None,
            timeout=10,
        )
        time.sleep(0.3)

        def star_saved() -> bool | None:
            star = d.star_target(b.port)
            if not star or not star.get('webSocketDebuggerUrl'):
                return None
            val = d.cdp_eval(
                star['webSocketDebuggerUrl'],
                "document.getElementById('star').classList.contains('saved')",
            )
            return val if isinstance(val, bool) else None

        def bookmark_title_in_file() -> str | None:
            if not bookmarks_file.exists():
                return None
            try:
                entries = json.loads(bookmarks_file.read_text(encoding='utf-8'))
            except json.JSONDecodeError:
                return None
            for title, link in entries:
                if link == url1:
                    return title
            return None

        def bookmark_bar_has_title(expected: str) -> bool:
            bar = bookmarks_bar_target(b.port)
            if not bar or not bar.get('webSocketDebuggerUrl'):
                return False
            raw = d.cdp_eval(
                bar['webSocketDebuggerUrl'],
                "JSON.stringify(Array.from(document.querySelectorAll('.bookmark .title')).map(el => el.textContent))",
            )
            return isinstance(raw, str) and expected in json.loads(raw)

        # Mit Strg+D speichern (Fokus bleibt im Hauptfenster, kein Dialog).
        d.type_key(b.hwnd, ord('D'), ctrl=True)
        d.wait_until('Lesezeichen in bookmarks.json gespeichert', lambda: bookmark_title_in_file() is not None, timeout=8)
        d.wait_until('Stern-Button als gespeichert markiert', lambda: star_saved() is True, timeout=8)
        assert_no_legacy_dialogs(b.proc.pid, 'nach Strg+D')

        # Gespeicherten Stern per CDP anklicken -> moderner Lesezeichen-Editor oeffnet sich.
        d.force_foreground(b.hwnd)
        star = d.wait_until('Stern-Overlay bereit', lambda: d.star_target(b.port) or None, timeout=8)
        cdp_eval_gesture(star['webSocketDebuggerUrl'], "document.getElementById('star').click(); 'clicked'")
        dlg_bm = wait_dialog(b.port, b.proc.pid, 'bookmark', timeout=10)
        assert dlg_bm['info']['has_field_title'], f'#field-title fehlt im Lesezeichen-Editor: {dlg_bm["info"]}'
        assert dlg_bm['info']['has_field_url'], f'#field-url fehlt im Lesezeichen-Editor: {dlg_bm["info"]}'
        assert dlg_bm['info']['field_url'] == url1, f'Unerwartete URL im Lesezeichen-Editor: {dlg_bm["info"]}'
        assert dlg_bm['info']['has_field_folder'], f'#field-folder fehlt im Lesezeichen-Editor: {dlg_bm["info"]}'
        assert dlg_bm['info']['has_primary'], f'#btn-primary fehlt im Lesezeichen-Editor: {dlg_bm["info"]}'
        dialog_set_field(dlg_bm['ws_url'], 'field-title', 'Oxyd Umbenannt')
        dialog_click(b.port, dlg_bm, 'btn-primary')
        wait_no_dialogs(b.port, timeout=5)
        assert_no_legacy_dialogs(b.proc.pid, 'nach Lesezeichen umbenennen')

        d.wait_until(
            'Umbenanntes Lesezeichen in bookmarks.json',
            lambda: bookmark_title_in_file() == 'Oxyd Umbenannt' or None,
            timeout=8,
        )
        d.wait_until(
            'Umbenanntes Lesezeichen in Lesezeichenleiste sichtbar',
            lambda: bookmark_bar_has_title('Oxyd Umbenannt') or None,
            timeout=8,
        )

        # Editor erneut ueber den Stern oeffnen -> geaenderter Titel ist vorbelegt; #btn-danger entfernt sauber.
        d.force_foreground(b.hwnd)
        star = d.wait_until('Stern-Overlay bereit (2)', lambda: d.star_target(b.port) or None, timeout=8)
        cdp_eval_gesture(star['webSocketDebuggerUrl'], "document.getElementById('star').click(); 'clicked'")
        dlg_bm2 = wait_dialog(b.port, b.proc.pid, 'bookmark', timeout=10)
        assert dlg_bm2['info']['field_title'] == 'Oxyd Umbenannt', (
            f'Gespeicherter Titel nicht vorbelegt: {dlg_bm2["info"]}'
        )
        assert dlg_bm2['info']['has_danger'], f'#btn-danger ("Entfernen") fehlt im Lesezeichen-Editor: {dlg_bm2["info"]}'
        dialog_click(b.port, dlg_bm2, 'btn-danger')
        wait_no_dialogs(b.port, timeout=5)
        d.wait_until(
            'Lesezeichen per #btn-danger entfernt',
            lambda: bookmarks_file.exists() and json.loads(bookmarks_file.read_text(encoding='utf-8')) == [] or None,
            timeout=8,
        )
        d.wait_until('Stern-Button wieder ungespeichert', lambda: star_saved() is False, timeout=8)
        assert_no_legacy_dialogs(b.proc.pid, 'nach Lesezeichen entfernen')
        print('OK: Moderner Lesezeichen-Editor-Bubble (kind=bookmark) benennt um (bookmarks.json + Leiste) und entfernt via #btn-danger ohne Win32/PowerShell', flush=True)

        b.close_clean()
        assert b.proc.poll() is not None, 'Browser-Prozess beendete sich nicht sauber'
    except Exception:
        try:
            close_open_all_dialogs(b.port, b.proc.pid)
        except Exception:
            pass
        b.kill_hard()
        raise
    finally:
        if c1:
            c1.close()
        if c2:
            c2.close()
        site1.shutdown()
        site2.shutdown()
        site1.server_close()
        site2.server_close()

    leftovers = d.leftover_test_processes(BUNDLE / 'oxyd.exe', started_after)
    assert not leftovers, f'Restprozesse nach Fenster-Dialogtest: {leftovers}'
    print('OK: Fenster-Dialogtest ohne Restprozesse beendet', flush=True)


def phase_dialog_lifecycle(tmp: Path) -> None:
    """Eigene Browser-Session mit frischem DIALOG_TIMES-Zaehler (keine Kollision mit
    dem Spam-Test-Fenster, hier kommen nur 2 Alerts im 10-s-Fenster vor):
    1) Externe Page.navigate bei offenem Alert wartet (Chromium Load-Deferrer) und
       laeuft nach Nutzer-OK (#btn-primary) sauber durch.
    2) Fenster-WM_CLOSE bei offenem modalem Alert: CEF haelt den Close verzoegert
       bis zur Dialogantwort (try_close_browser -> 0, kein Abreissen des Dialogs);
       nach Nutzer-OK schliesst sich der Browser komplett und ohne Taskkill-
       Fallback von selbst (keine Dialog- oder Prozess-Reste)."""
    site = SiteServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=site.serve_forever, daemon=True).start()
    url = f'http://127.0.0.1:{site.server_port}/'
    env = prepare_env(tmp / 'close-env')
    env['OXYD_PROFILE'] = 'uitest'
    started_after = time.time()
    b = d.Browser(env, 'dialogs-close')
    c1 = c2 = c3 = None
    try:
        d.wait_until('CDP und Fenster (Lifecycle-Test)', lambda: d.all_targets(b.port) or None, timeout=30)
        b.wait_ready()
        d.force_foreground(b.hwnd)
        ws = d.user_tabs(b.port)[0]['webSocketDebuggerUrl']
        c1 = Cdp(ws)
        c2 = Cdp(ws)
        c3 = Cdp(ws)
        c1.call('Page.navigate', {'url': url})
        d.wait_until('Seite fuer Lifecycle-Test geladen', lambda: c1.eval('document.readyState') == 'complete' or None, timeout=10)

        # A) Externe Navigation bei offenem Alert wartet auf OK und laeuft dann durch.
        t_ext, box_ext = run_async(c1, "alert('Bitte beantworten'); 'ext-fertig'", timeout=15)
        dlg_ext = wait_dialog(b.port, b.proc.pid, 'alert', timeout=10)
        ext_target = url + '?after-alert=1'
        nav_box: dict = {}

        def do_nav():
            try:
                nav_box['r'] = c2.call('Page.navigate', {'url': ext_target}, timeout=20)
            except Exception as exc:  # noqa: BLE001
                nav_box['err'] = str(exc)[:200]

        t_nav = threading.Thread(target=do_nav, daemon=True)
        t_nav.start()
        time.sleep(0.5)
        assert any(t.get('id') == dlg_ext['id'] for t in dialog_targets(b.port)), (
            'Alert-Dialog wurde ohne Antwort geschlossen'
        )
        assert_no_legacy_dialogs(b.proc.pid, 'Lifecycle Alert vor Antwort')
        dialog_click(b.port, dlg_ext, 'btn-primary')
        # Navigation darf den alten JS-Kontext vor der eval-Antwort zerstoeren; deshalb
        # URL/Reaktivitaet unabhaengig auf c3 pruefen und t_ext nur auf Terminierung joinen.
        d.wait_until('Neue Seite nach Alert-Antwort reagiert', lambda: c3.eval('location.href') == ext_target and c3.eval('2 + 3') == 5 or None, timeout=15)
        t_ext.join(timeout=20)
        assert not t_ext.is_alive(), f'Alert-JS-Thread beendete sich nach OK nicht: {box_ext}'
        t_nav.join(timeout=25)
        assert not t_nav.is_alive(), f'Page.navigate blieb nach Dialogantwort haengen: {nav_box}'
        wait_no_dialogs(b.port, timeout=4)
        assert_no_legacy_dialogs(b.proc.pid, 'Lifecycle nach Navigation')
        print('OK: Externe Navigation wartet sauber auf Alert-Antwort und laeuft nach OK ohne Haenger durch', flush=True)

        # B) WM_CLOSE mit offenem modalem Alert (2. Alert im 10-s-Fenster, unter Limit 5):
        #    CEF verzoegert den Fenster-Close bis zur Dialogantwort (laut try_close_browser-
        #    Vertrag: kein Zerstoeren des Dialogs, automatisches Fortsetzen des Schliessens
        #    nach OK). Ohne Taskkill-Fallback muss der Prozess nach OK ganz von selbst enden.
        t_al, box_al = run_async(c1, "alert('Offen beim Schliessen')", timeout=15)
        dlg_al = wait_dialog(b.port, b.proc.pid, 'alert', timeout=10)
        user32.PostMessageW(wintypes.HWND(b.hwnd), WM_CLOSE, 0, 0)
        time.sleep(0.8)
        assert b.proc.poll() is None and any(t.get('id') == dlg_al['id'] for t in dialog_targets(b.port)), (
            'Offener modaler Dialog wurde beim verzoegerten Fenster-Close nicht stabil gehalten'
        )
        assert_no_legacy_dialogs(b.proc.pid, 'Lifecycle WM_CLOSE mit offenem Alert')
        t0 = time.time()
        # Nach dem Klick schliesst sich der Browser (inkl. CDP) sofort selbst -> wait_closed=False.
        dialog_click(b.port, dlg_al, 'btn-primary', wait_closed=False)
        t_al.join(timeout=8)
        assert not t_al.is_alive(), f'Alert-Thread beendete sich nach OK beim Schliessen nicht: {box_al}'
        b.proc.wait(timeout=10)
        dt_s = time.time() - t0
        assert b.proc.poll() is not None, 'Browser-Prozess beendete sich nach Dialogantwort nicht ohne Taskkill'
        b.close_clean()  # schliesst nur noch die Log-Datei
        print(f'OK: Fenster-WM_CLOSE haelt offenen Modal stabil und beendet nach OK komplett ohne Taskkill ({dt_s:.1f} s)', flush=True)
    except Exception:
        try:
            close_open_all_dialogs(b.port, b.proc.pid)
        except Exception:
            pass
        b.kill_hard()
        raise
    finally:
        if c1:
            c1.close()
        if c2:
            c2.close()
        if c3:
            c3.close()
        site.shutdown()
        site.server_close()

    leftovers = d.leftover_test_processes(BUNDLE / 'oxyd.exe', started_after)
    assert not leftovers, f'Restprozesse nach Lifecycle-Dialogtest: {leftovers}'


def visible_modal_window_flags(root_pid: int, main_hwnd: int) -> list[bool]:
    """IsWindowVisible aller Modal-Rahmen (Chrome_WidgetWin_1 ausser Hauptfenster)."""
    user32.IsWindowVisible.argtypes = [wintypes.HWND]
    user32.IsWindowVisible.restype = wintypes.BOOL
    user32.GetClassNameW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
    user32.GetClassNameW.restype = ctypes.c_int
    flags: list[bool] = []

    def cb(h, _lp):
        p = wintypes.DWORD()
        user32.GetWindowThreadProcessId(h, ctypes.byref(p))
        if p.value == root_pid and int(h) != main_hwnd:
            cls = ctypes.create_unicode_buffer(64)
            user32.GetClassNameW(h, cls, 64)
            if cls.value == 'Chrome_WidgetWin_1':
                flags.append(bool(user32.IsWindowVisible(h)))
        return True

    user32.EnumWindows(d.WNDENUMPROC(cb), 0)
    return flags


def tab_strip_ws(port: str) -> str:
    t = next(x for x in d.all_targets(port) if x.get('title') == 'Oxyd Tab-Leiste')
    return t['webSocketDebuggerUrl']


def wheel_tab_strip(ws_url: str, delta_y: int, x: int = 120, y: int = 18) -> None:
    """Mausrad ueber der Tab-Leiste ausloesen (CDP Input.dispatchMouseEvent, kein SendInput)."""
    d.cdp_request(ws_url, 'Input.dispatchMouseEvent', {
        'type': 'mouseWheel', 'x': x, 'y': y, 'deltaX': 0, 'deltaY': delta_y,
    })


def phase_modal_queue_and_tab_visibility(tmp: Path) -> None:
    """Tablokale Modal-Sichtbarkeit, FIFO-Queue (>1 Item), Eingabegrenzen und WM_CLOSE ohne SendInput."""
    site = SiteServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=site.serve_forever, daemon=True).start()
    url = f'http://127.0.0.1:{site.server_port}/'
    env = prepare_env(tmp / 'modal-queue-env')
    env['OXYD_PROFILE'] = 'uitest'
    started_after = time.time()
    b = d.Browser(env, 'dialogs-modal-queue')
    t_a = t_b = t_c = None
    cleaned_up = False

    def strip_active_is(index: int) -> bool | None:
        return cdp_eval_gesture(
            tab_strip_ws(b.port),
            f"!!(document.querySelectorAll('.tab')[{index}] && document.querySelector('.tab.active') === document.querySelectorAll('.tab')[{index}])",
        ) or None

    def one_modal_with_flags(exclude_ids: set[str], expected_visible: bool) -> bool | None:
        targets = dialog_targets(b.port)
        return (
            len(targets) == 1
            and targets[0]['id'] not in exclude_ids
            and visible_modal_window_flags(b.proc.pid, b.hwnd) == [expected_visible]
        ) or None

    try:
        d.wait_until('CDP und Fenster (Modal-Queue)', lambda: d.all_targets(b.port) or None, timeout=30)
        b.wait_ready()
        port = b.port
        first_tab = d.user_tabs(port)[0]
        t_a = Cdp(first_tab['webSocketDebuggerUrl'])
        c1 = Cdp(first_tab['webSocketDebuggerUrl'])
        try:
            c1.call('Page.navigate', {'url': url})
            d.wait_until('Seite Modal-Queue geladen', lambda: c1.eval('document.readyState') == 'complete' or None, timeout=10)
        finally:
            c1.close()

        # 1) Modal A in Tab A oeffnen; ueber echte Tab-Leisten-Buttons Tab B und Tab C oeffnen.
        t_alert_a, box_a = run_async(t_a, "alert('Modal A im ersten Tab'); 'A-done'", timeout=20)
        dlg_a = wait_dialog(port, b.proc.pid, 'alert', timeout=10)
        d.wait_until(
            'Modal A initial sichtbar',
            lambda: visible_modal_window_flags(b.proc.pid, b.hwnd) == [True] or None,
            timeout=5,
        )
        cdp_eval_gesture(tab_strip_ws(port), "document.getElementById('add').click(); 'clicked'")
        d.wait_until('Tab B geoeffnet', lambda: len(d.user_tabs(port)) == 2 or None, timeout=10)
        d.wait_until('Tab B aktiv', lambda: strip_active_is(1), timeout=10)
        d.wait_until(
            'Modal A im Hintergrund verborgen',
            lambda: one_modal_with_flags(set(), False),
            timeout=5,
        )

        # 2) ZWEI Modale aus Tab B und Tab C warten hinter Modal A in der Queue.
        tabs_now = d.user_tabs(port)
        second_tab = next(x for x in tabs_now if x['id'] != first_tab['id'])
        t_b = Cdp(second_tab['webSocketDebuggerUrl'])
        t_alert_b, box_b = run_async(t_b, "alert('Modal B aus Warteschlange 1'); 'B-done'", timeout=20)
        time.sleep(0.4)
        assert len(dialog_targets(port)) == 1, f'Modal B wurde statt Queue gezeigt: {dialog_targets(port)}'

        cdp_eval_gesture(tab_strip_ws(port), "document.getElementById('add').click(); 'clicked'")
        d.wait_until('Tab C geoeffnet', lambda: len(d.user_tabs(port)) == 3 or None, timeout=10)
        d.wait_until('Tab C aktiv', lambda: strip_active_is(2), timeout=10)
        third_tab = next(x for x in d.user_tabs(port) if x['id'] not in (first_tab['id'], second_tab['id']))
        t_c = Cdp(third_tab['webSocketDebuggerUrl'])
        t_alert_c, box_c = run_async(t_c, "alert('Modal C aus Warteschlange 2'); 'C-done'", timeout=20)
        time.sleep(1.2)
        open_targets = dialog_targets(port)
        assert len(open_targets) == 1 and open_targets[0]['id'] == dlg_a['id'], (
            f'Wartende Modale wurden statt Queue gezeigt/gestapelt: {open_targets}'
        )
        assert visible_modal_window_flags(b.proc.pid, b.hwnd) == [False], 'Modal-Fenster unerwartet sichtbar'
        assert_no_legacy_dialogs(b.proc.pid, 'Modal-Queue zwei wartende')

        # 3) FIFO: A -> B -> C (insbesondere darf das 2. Queue-Item nach Pop nicht stecken bleiben).
        cdp_eval_gesture(tab_strip_ws(port), "document.querySelectorAll('.tab .open')[0].click(); 'ok'")
        d.wait_until('Tab A wieder aktiv', lambda: strip_active_is(0), timeout=10)
        d.wait_until(
            'Modal A wieder sichtbar',
            lambda: one_modal_with_flags(set(), True) and dialog_targets(port)[0]['id'] == dlg_a['id'] or None,
            timeout=5,
        )
        dialog_click(port, dlg_a, 'btn-primary', wait_closed=True)
        assert wait_result(t_alert_a, box_a, 'alert A') == 'A-done'

        d.wait_until('Queue-Item 1 (B) geoeffnet und im Hintergrund verborgen', lambda: one_modal_with_flags({dlg_a['id']}, False), timeout=10)
        cdp_eval_gesture(tab_strip_ws(port), "document.querySelectorAll('.tab .open')[1].click(); 'ok'")
        d.wait_until('Tab B fuer Queue-Item 1 aktiv', lambda: strip_active_is(1), timeout=10)
        dlg_b = wait_dialog(port, b.proc.pid, 'alert', timeout=10)
        assert 'Modal B aus Warteschlange 1' in dlg_b['info']['message'], f'FIFO verletzt (nicht B): {dlg_b["info"]}'
        assert len(dialog_targets(port)) == 1, 'Queue-Item C wurde parallel mit B gezeigt'
        d.wait_until('Modal B sichtbar', lambda: visible_modal_window_flags(b.proc.pid, b.hwnd) == [True] or None, timeout=5)
        dialog_click(port, dlg_b, 'btn-primary', wait_closed=True)
        assert wait_result(t_alert_b, box_b, 'alert B') == 'B-done'

        d.wait_until('Queue-Item 2 (C) nach B geoeffnet (kein Queue-Deadlock)', lambda: one_modal_with_flags({dlg_a['id'], dlg_b['id']}, False), timeout=10)
        cdp_eval_gesture(tab_strip_ws(port), "document.querySelectorAll('.tab .open')[2].click(); 'ok'")
        d.wait_until('Tab C fuer Queue-Item 2 aktiv', lambda: strip_active_is(2), timeout=10)
        dlg_c = wait_dialog(port, b.proc.pid, 'alert', timeout=10)
        assert 'Modal C aus Warteschlange 2' in dlg_c['info']['message'], f'Falscher 3. Modal-Text: {dlg_c["info"]}'
        d.wait_until('Modal C sichtbar', lambda: visible_modal_window_flags(b.proc.pid, b.hwnd) == [True] or None, timeout=5)
        dialog_click(port, dlg_c, 'btn-primary', wait_closed=True)
        assert wait_result(t_alert_c, box_c, 'alert C') == 'C-done'
        wait_no_dialogs(port, timeout=4)
        assert_no_legacy_dialogs(b.proc.pid, 'nach FIFO-Queue mit 2 wartenden')

        # 3b) Mausrad ueber der Tab-Leiste wechselt Tabs vor/zurueck mit Umlauf:
        #     Tab C (2) -> Rad nach unten -> Tab A (0) -> Rad nach oben -> Tab C (2)
        #     -> Rad nach unten -> Tab A (0) -> Tab B (1) -> Tab C (2).
        for delta_y, target in ((100, 0), (-100, 2), (100, 0), (100, 1), (100, 2)):
            wheel_tab_strip(tab_strip_ws(port), delta_y)
            d.wait_until(
                f'Mausrad {delta_y:+d} aktiviert Tab {target}',
                lambda target=target: strip_active_is(target),
                timeout=8,
            )
        print('OK: Mausrad ueber der Tab-Leiste wechselt Tabs vor/zurueck mit Umlauf', flush=True)

        # 4) Echte maxlength-Grenze (16.384 CJK-Zeichen = worst-case 9x URL-Kodierung) vollstaendig.
        t_lp, box_lp = run_async(t_c, "prompt('CJK Grenze', '')", timeout=15)
        dlg_lp = wait_dialog(port, b.proc.pid, 'prompt', timeout=10)
        max_len = cdp_eval_gesture(dlg_lp['ws_url'], "document.getElementById('field-value').maxLength")
        assert max_len == 16384, f'Unerwartetes maxlength auf #field-value: {max_len}'
        cdp_eval_gesture(
            dlg_lp['ws_url'],
            "document.getElementById('field-value').value = '中'.repeat(16384); 'filled'",
        )
        dialog_click(port, dlg_lp, 'btn-primary', wait_closed=True)
        long_val = wait_result(t_lp, box_lp, 'prompt 16384 CJK')
        assert long_val == '中' * 16384, (
            f'CJK-Grenzeingabe nicht vollstaendig: Typ={type(long_val).__name__} '
            f'Laenge={len(long_val) if isinstance(long_val, str) else None}'
        )

        # 5) Ueberlange programmatische Eingabe (>240 KiB URL): sichtbarer Hinweis, kein Button-Lock.
        t_g, box_g = run_async(t_c, "prompt('Grenztest Hinweis', '')", timeout=15)
        dlg_g = wait_dialog(port, b.proc.pid, 'prompt', timeout=10)
        cdp_eval_gesture(
            dlg_g['ws_url'],
            "document.getElementById('field-value').value = '中'.repeat(40000); 'filled'",
        )
        dialog_click(port, dlg_g, 'btn-primary', wait_closed=False)
        time.sleep(0.4)
        assert any(t.get('id') == dlg_g['id'] for t in dialog_targets(port)), 'Dialog nach Ueberlaengen-Guard verschwunden'
        hint_visible = cdp_eval_gesture(
            dlg_g['ws_url'],
            "(() => { const h = document.getElementById('form-hint'); return !!h && !h.hidden && h.textContent.length > 0; })()",
        )
        assert hint_visible, 'Kein sichtbarer Hinweis beim Ueberlaengen-Guard'
        cdp_eval_gesture(dlg_g['ws_url'], "document.getElementById('field-value').value = 'kurz-ok'; 'fixed'")
        dialog_click(port, dlg_g, 'btn-primary', wait_closed=True)
        assert wait_result(t_g, box_g, 'prompt nach Ueberlaengen-Guard') == 'kurz-ok', 'Buttons blieben nach Guard gesperrt'
        wait_no_dialogs(port, timeout=4)
        assert_no_legacy_dialogs(b.proc.pid, 'nach Prompt-Grenzen')

        # 6) Auf Hintergrund-Tab verborgenes Modal + WM_CLOSE: Modal wird wieder sichtbar,
        #    Fenster-Close wartet und beendet nach OK von selbst ohne Taskkill.
        cdp_eval_gesture(tab_strip_ws(port), "document.querySelectorAll('.tab .open')[0].click(); 'ok'")
        d.wait_until('Tab A fuer verstecktes Modal aktiv', lambda: strip_active_is(0), timeout=10)
        t_wc, box_wc = run_async(t_a, "alert('Modal beim WM_CLOSE im Hintergrund'); 'wc-done'", timeout=20)
        dlg_wc = wait_dialog(port, b.proc.pid, 'alert', timeout=10)
        d.wait_until('Modal A2 initial sichtbar', lambda: visible_modal_window_flags(b.proc.pid, b.hwnd) == [True] or None, timeout=5)
        cdp_eval_gesture(tab_strip_ws(port), "document.querySelectorAll('.tab .open')[1].click(); 'ok'")
        d.wait_until('Tab B fuer verstecktes Modal aktiv', lambda: strip_active_is(1), timeout=10)
        d.wait_until(
            'Modal A2 im Hintergrund verborgen',
            lambda: one_modal_with_flags(set(), False),
            timeout=5,
        )
        user32.PostMessageW(wintypes.HWND(b.hwnd), WM_CLOSE, 0, 0)
        time.sleep(0.8)
        assert b.proc.poll() is None, 'Browser schloss trotz offenem verborgenem Modal ohne Antwort'
        d.wait_until(
            'Verborgenes blockierendes Modal bei WM_CLOSE wieder sichtbar',
            lambda: visible_modal_window_flags(b.proc.pid, b.hwnd) == [True] or None,
            timeout=5,
        )
        assert_no_legacy_dialogs(b.proc.pid, 'WM_CLOSE mit zuvor verborgenem Modal')
        dlg_wc_now = find_ready_dialog(port, b.proc.pid, 'alert')
        assert dlg_wc_now and dlg_wc_now['id'] == dlg_wc['id'], f'Modal beim WM_CLOSE vertauscht: {dlg_wc_now}'
        dialog_click(port, dlg_wc_now, 'btn-primary', wait_closed=False)
        t_wc.join(timeout=8)
        assert not t_wc.is_alive(), f'Alert-Thread beim WM_CLOSE nicht beendet: {box_wc}'
        b.proc.wait(timeout=5)
        assert b.proc.poll() is not None, 'Browser nach OK auf wieder sichtbarem Modal nicht geschlossen'
        assert box_wc.get('r') == 'wc-done', f'Unerwartetes Alert-Ergebnis: {box_wc}'
        b.close_clean()
        cleaned_up = True
    except Exception:
        if not cleaned_up:
            try:
                b.kill_hard()
            except Exception:  # noqa: BLE001
                pass
        raise
    finally:
        if t_a:
            t_a.close()
        if t_b:
            t_b.close()
        if t_c:
            t_c.close()
        site.shutdown()
        site.server_close()

    leftovers = d.leftover_test_processes(BUNDLE / 'oxyd.exe', started_after)
    assert not leftovers, f'Restprozesse nach Modal-Queue-Test: {leftovers}'
    print(
        'OK: Tab-Modals tablokal beim Tabwechsel, 2 wartende Modale FIFO ohne Deadlock/Stapeln, '
        '16.384-CJK-Prompt vollstaendig, Ueberlaenge mit Hinweis ohne Button-Lock, '
        'WM_CLOSE zeigt verstecktes Modal und schliesst sauber nach OK',
        flush=True,
    )


def phase_bookmark_folders(tmp: Path) -> None:
    """Lesezeichen-Ordner als Pfade: Leiste gruppiert nach oberster Ebene (CDP, kein SendInput)."""
    site = SiteServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=site.serve_forever, daemon=True).start()
    base = f'http://127.0.0.1:{site.server_port}'
    env = prepare_env(tmp / 'bookmark-folders-env')
    env['OXYD_PROFILE'] = 'foldertest'
    profile_dir = Path(env['APPDATA']) / 'Oxyd'
    profile_dir.mkdir(parents=True, exist_ok=True)
    # Vorbelegen: verschachtelte und flache Ordner-Pfade plus ein Ordner-freies Lesezeichen.
    (profile_dir / 'foldertest.bookmarks.json').write_text(json.dumps([
        ['Projekt-Link', f'{base}/b'],
        ['Direkt in Arbeit', f'{base}/a'],
        ['Tief verschachtelt', f'{base}/c'],
        ['Privat', f'{base}/d'],
        ['Ohne Ordner', f'{base}/e'],
    ]), encoding='utf-8')
    (profile_dir / 'foldertest.bookmark-folders.json').write_text(json.dumps({
        f'{base}/b': 'Arbeit/Projekte',
        f'{base}/a': 'Arbeit',
        f'{base}/c': 'Arbeit/Projekte/Tief',
        f'{base}/d': 'Privat',
    }), encoding='utf-8')
    started_after = time.time()
    b = d.Browser(env, 'bookmark-folders')
    try:
        b.wait_ready()
        bar = d.wait_until('Lesezeichenleiste', lambda: bookmarks_bar_target(b.port))
        ws = bar['webSocketDebuggerUrl']
        folders = d.wait_until('Ordner-Buttons nach oberster Ebene gruppiert', lambda: (
            d.cdp_eval(ws, """(() => {
                const buttons = [...document.querySelectorAll('#bar .folder')];
                if (!buttons.length) return null;
                return JSON.stringify(buttons.map(btn => ({
                    label: btn.querySelector('.title').textContent,
                    folder: btn.dataset.folder,
                    title: btn.title,
                })));
            })()""") or None))
        entries = json.loads(folders)
        assert [e['label'] for e in entries] == ['Arbeit', 'Privat'], (
            f'Ordner-Gruppierung falsch: {entries}'
        )
        assert entries[0]['folder'] == 'Arbeit', entries
        # Tooltip des ersten "Arbeit"-Eintrags zeigt dessen vollen Pfad.
        assert entries[0]['title'] == 'Arbeit/Projekte', entries
        assert entries[1]['folder'] == 'Privat' and entries[1]['title'] == 'Privat', entries
        loose = d.cdp_eval(
            ws,
            "JSON.stringify([...document.querySelectorAll('#bar .bookmark .title')].map(el => el.textContent))",
        )
        assert json.loads(loose) == ['Ohne Ordner'], f'Ordner-freie Lesezeichen falsch: {loose}'
        print('OK: Lesezeichenleiste gruppiert Ordner-Pfade nach oberster Ebene', flush=True)
    finally:
        b.close_clean()
        site.shutdown()
        site.server_close()
    leftovers = d.leftover_test_processes(BUNDLE / 'oxyd.exe', started_after)
    assert not leftovers, f'Restprozesse nach Ordner-Gruppierungstest: {leftovers}'


def phase_headless() -> None:
    with tempfile.TemporaryDirectory(prefix='oxyd-headless-dialogs-', ignore_cleanup_errors=True) as tmp_s:
        tmp = Path(tmp_s)
        env = prepare_env(tmp)
        # Auch Headless isolieren: ein defekter window.print()-Pfad darf NIE ins echte
        # Downloads-Verzeichnis schreiben (der Test prueft ausdruecklich das No-op).
        up = tmp / 'fake-userprofile'
        up.mkdir(parents=True, exist_ok=True)
        env['USERPROFILE'] = str(up)
        port = free_port()
        site = SiteServer(('127.0.0.1', 0), Handler)
        threading.Thread(target=site.serve_forever, daemon=True).start()
        url = f'http://127.0.0.1:{site.server_port}/'

        try:
            cli(env, port, 'up', '--url', url, '--bundle', str(BUNDLE))
            time.sleep(0.8)
            r = cli(env, port, 'eval', "alert('auto'); String(confirm('auto'))")[0]
            assert r == 'false', f'Headless alert/confirm blockierten oder lieferten falsches Ergebnis: {r!r}'

            # beforeunload blockiert goto nicht und die neue URL wird tatsaechlich geladen.
            cli(env, port, 'eval', "window.addEventListener('beforeunload', e => { e.preventDefault(); e.returnValue = 'x'; }); 'armed'")
            cli(env, port, 'goto', url + '?after-unload=1')
            href = cli(env, port, 'eval', 'location.href')[0]
            assert href.endswith('?after-unload=1'), f'Headless goto landete nicht auf Ziel-URL: {href!r}'

            # Berechtigung im Headless wird sofort abgelehnt statt ewig offen zu bleiben.
            notif = cli(env, port, 'eval', "Promise.race([Notification.requestPermission(), new Promise(r => setTimeout(() => r('TIMEOUT'), 2000))])")[0]
            assert notif == 'denied', f'Headless Notification-Permission haengt oder ist nicht denied: {notif!r}'

            # window.print() im Headless: kein Haengen und ausdruecklich KEINE PDF-Datei.
            r_print = cli(env, port, 'eval', "window.print(); 'headless-print-ok'")[0]
            assert r_print == 'headless-print-ok', f'Headless window.print() blockierte oder fehlgeschlagen: {r_print!r}'
            time.sleep(0.5)
            assert not list(up.glob('Downloads/*.pdf')), 'Headless window.print() schrieb eine PDF statt No-op'

            # HTTP 401 Basic Auth im Headless: sauberer Abbruch ohne Haengen und ohne Dialog.
            cli(env, port, 'goto', url + 'auth-test')
            auth_href = cli(env, port, 'eval', 'location.href')[0]
            assert auth_href.endswith('/auth-test'), f'Headless goto auf /auth-test landete nicht dort: {auth_href!r}'
            auth_body = cli(env, port, 'eval', 'document.body ? document.body.innerText.trim() : ""')[0]
            assert 'AUTH_OK' not in auth_body, f'Headless 401 haette nicht authentifiziert sein duerfen: {auth_body!r}'
            assert not dialog_targets(port), f'Headless 401 oeffnete unerwartet einen Dialog: {open_oxyd_dialog_summary(port)}'
            assert cli(env, port, 'eval', '1 + 1')[0] == '2', 'Headless-Browser nach 401 nicht mehr reaktiv'

            print(
                'OK: Headless-Modus beantwortet alert/confirm, beforeunload, Berechtigungen und 401-Auth '
                'ohne Haengen; window.print() ist No-op ohne Dateischreiben',
                flush=True,
            )
        finally:
            try:
                cli(env, port, 'down')
            except Exception as exc:  # noqa: BLE001
                print(f'Warnung: oxyd-cli down meldete: {exc}', file=sys.stderr, flush=True)
            site.shutdown()
            site.server_close()


def main() -> int:
    with ExitStack() as stack:
        tmp = Path(stack.enter_context(tempfile.TemporaryDirectory(ignore_cleanup_errors=True)))
        phase_window(tmp)
        phase_dialog_lifecycle(tmp)
        phase_modal_queue_and_tab_visibility(tmp)
        phase_bookmark_folders(tmp)
    phase_headless()
    print('\nALLE DIALOG- UND ALLTAGS-TESTS GRUEN (offline)')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
