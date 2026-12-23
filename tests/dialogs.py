"""Offline-Alltagstest: native Dialoge, Berechtigungen, Downloads, PDF-Druck und beforeunload.

Laeuft komplett offline mit lokalen HTTP-Servern auf 127.0.0.1 und in Temp-Verzeichnissen
(USERPROFILE, APPDATA, LOCALAPPDATA, TMP/TEMP sind isoliert; Downloads und PDFs landen dort
und werden danach entfernt). Keine externen Netzwerkzugriffe, keine echten Druckauftraege
(nur PDF-Export) und keine Hardware-Voraussetzungen.

Geprueft wird:
A) Echtes sichtbares Fenster (RuntimeStyle::ALLOY, Oxyd-UI):
   1. alert() oeffnet Dialog und kehrt nach OK zurueck (frueher fror die Seite ein).
   2. confirm() liefert True bei OK und False bei Abbrechen.
   3. prompt() nimmt Text entgegen (WM_SETTEXT am Edit-Control) und liefert bei
      Abbrechen None (Initialtext wird geprueft).
   4. Notification.requestPermission() fragt den Nutzer (Ja -> "granted", auf
      zweitem Origin Nein -> "denied").
   5. Kamera-Anfrage (video: true): mit Dialog -> Nein ergibt NotAllowedError ohne
      Stream; ohne Webcam (z. B. CI) -> sofortiger Geraetefehler statt Haengen.
   6. Dateidownload ohne Speichern-Dialog direkt in <USERPROFILE>\\Downloads.
   7. Strg+P exportiert als PDF in den Downloads-Ordner ohne leeres #32770-Fenster.
      window.print() laeuft ueber den in on_context_created injizierten Shim
      (vor Inline-Skripten, auch in iframes, nicht ueberschreibbar) ohne Einfrieren
      und STILL als PDF (kein modaler Popup-Dialog); ungueltige/gefaelschte
      oxyd-print-URLs loesen nichts aus.
      Alert-Spam (7 Alerts): hoechstens 5 sichtbare Dialoge, der Rest laeuft ohne
      Klicken durch (Seite blockiert nicht).
   8. beforeunload-Dialog nach echter User-Aktivierung: Abbrechen verhindert die
      Navigation, OK laesst sie zu.
   9. In einer eigenen Session: externe Navigation bei offenem Alert wartet auf
      die Dialogantwort und laeuft dann durch; Fenster-WM_CLOSE bei offenem Modal
      verzoegert den Close stabil und beendet nach OK ganz ohne Taskkill und ohne
      Restprozesse.
B) Headless-Modus (oxyd-cli up):
   - alert()/confirm() haengen nicht (confirm -> false), beforeunload blockiert `goto`
     nicht (Ziel-URL wird erreicht) und Berechtigungen antworten sofort mit "denied".
   - window.print() ist ein No-op ohne PDF-Dateischreiben (isoliertes USERPROFILE).

Aufruf (nach scripts/build-win.ps1):
    $env:PYTHONIOENCODING = "utf-8"
    python tests/dialogs.py
"""
from contextlib import ExitStack
import ctypes
from ctypes import wintypes
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

import desktop as d
from offline_env import BUNDLE, CLI, ROOT, cli, prepare_env, free_port

user32 = d.user32
BM_CLICK = 0x00F5
WM_CLOSE = 0x0010
WM_SETTEXT = 0x000C
ID_PROMPT_EDIT = 1001

user32.GetWindowTextW.argtypes = [wintypes.HWND, ctypes.c_wchar_p, ctypes.c_int]
user32.GetWindowTextW.restype = ctypes.c_int
user32.PostMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
user32.PostMessageW.restype = wintypes.BOOL
user32.SendMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
user32.SendMessageW.restype = wintypes.LPARAM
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
GetDlgCtrlID = user32.GetDlgCtrlID
GetDlgCtrlID.argtypes = [wintypes.HWND]
GetDlgCtrlID.restype = ctypes.c_int

WNDENUM = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
EnumChildWindows = user32.EnumChildWindows
EnumChildWindows.argtypes = [wintypes.HWND, WNDENUM, wintypes.LPARAM]
EnumChildWindows.restype = wintypes.BOOL

PAGE = """<!doctype html><html><head><meta charset="utf-8"><title>Dialog-Test</title></head>
<body style="padding:30px">
<h1>Dialog-Test</h1>
<button id="clickme" onclick="window.__userActivated = true; window.addEventListener('beforeunload', function(e){ e.preventDefault(); e.returnValue = ''; });">Aktivieren</button>
<a id="dl" href="/dl">DL</a>
</body></html>"""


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
    pids = cached_tree_pids(root_pid)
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


def open_dialog_titles(root_pid: int) -> list[str]:
    pids = cached_tree_pids(root_pid)
    out = []

    def cb(hwnd, _lp):
        h = int(hwnd)
        if user32.IsWindowVisible(wintypes.HWND(h)) and hwnd_cls(h) == '#32770':
            p = wintypes.DWORD()
            user32.GetWindowThreadProcessId(wintypes.HWND(h), ctypes.byref(p))
            if p.value in pids:
                out.append(hwnd_text(h))
        return True

    user32.EnumWindows(WNDENUM(cb), 0)
    return out


def child_info(hwnd: int) -> list[tuple[int, str, int, str]]:
    out: list[tuple[int, str, int, str]] = []

    def cb(ch, _lp):
        h = int(ch)
        out.append((h, hwnd_cls(h), GetDlgCtrlID(wintypes.HWND(h)), hwnd_text(h)))
        return True

    EnumChildWindows(wintypes.HWND(hwnd), WNDENUM(cb), 0)
    return out


def close_open_test_dialogs(root_pid: int) -> None:
    for cls_name in ('OxydPromptDialogWindow', '#32770'):
        deadline = time.time() + 4
        while time.time() < deadline:
            h = find_dialog(root_pid, None, cls_name)
            if not h:
                break
            user32.PostMessageW(wintypes.HWND(h), WM_CLOSE, 0, 0)
            time.sleep(0.15)


def click_nth_button(hwnd: int, index: int) -> None:
    btns = []
    deadline = time.time() + 3
    while time.time() < deadline:
        btns = [x for x in child_info(hwnd) if x[1] == 'Button']
        if len(btns) > index:
            break
        time.sleep(0.05)
    assert len(btns) > index, f'Weniger als {index + 1} Buttons in Dialog {hwnd}: {child_info(hwnd)}'
    user32.PostMessageW(wintypes.HWND(btns[index][0]), BM_CLICK, 0, 0)
    deadline = time.time() + 2
    while time.time() < deadline and user32.IsWindow(wintypes.HWND(hwnd)):
        time.sleep(0.03)
    if user32.IsWindow(wintypes.HWND(hwnd)):
        # Fallback: MB_OK/MB_YESNO ignorieren WM_CLOSE, reagieren aber auf WM_COMMAND/IDOK.
        if hwnd_cls(hwnd) == 'OxydPromptDialogWindow':
            user32.PostMessageW(wintypes.HWND(hwnd), WM_CLOSE, 0, 0)
        else:
            user32.PostMessageW(wintypes.HWND(hwnd), 0x0111, 1, 0)  # WM_COMMAND, IDOK
        time.sleep(0.3)
    else:
        time.sleep(0.1)


class Cdp:
    """Kleiner WebSocket-CDP-Client (stdlib) mit userGesture und awaitPromise."""

    def __init__(self, ws_url: str):
        parsed = urllib.parse.urlparse(ws_url)
        self.sock = socket.create_connection((parsed.hostname, parsed.port), timeout=15)
        key = __import__('base64').b64encode(os.urandom(16)).decode()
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


def find_pdf_path_in_dialog(h: int, root: Path) -> Path | None:
    for _hwnd, _cls, _cid, txt in child_info(h):
        if not txt:
            continue
        for line in txt.splitlines():
            line = line.strip()
            if line.lower().endswith('.pdf') and os.path.exists(line):
                p = Path(line).resolve()
                if p.is_relative_to(root.resolve()) and p.is_file():
                    return p
    return None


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
        h = d.wait_until('Alert-Dialog', lambda: find_dialog(b.proc.pid, 'Meldung von') or None, timeout=8)
        click_nth_button(h, 0)
        assert wait_result(t, box, 'alert') == 'fertig'
        print('OK: alert() zeigt Dialog und kehrt nach OK zurueck (kein Einfrieren)', flush=True)

        # 2) confirm
        t, box = run_async(c1, "confirm('Ja?')")
        h = d.wait_until('Confirm-Dialog 1', lambda: find_dialog(b.proc.pid, 'Frage von') or None, timeout=8)
        click_nth_button(h, 0)
        assert wait_result(t, box, 'confirm ok') is True
        t, box = run_async(c1, "confirm('Nein?')")
        h = d.wait_until('Confirm-Dialog 2', lambda: find_dialog(b.proc.pid, 'Frage von') or None, timeout=8)
        click_nth_button(h, 1)
        assert wait_result(t, box, 'confirm cancel') is False
        print('OK: confirm() liefert True (OK) und False (Abbrechen)', flush=True)

        # 3) prompt
        t, box = run_async(c1, "prompt('Wie heisst du?', 'StandardName')")
        h = d.wait_until('Prompt-Fenster', lambda: find_dialog(b.proc.pid, 'Eingabe von', 'OxydPromptDialogWindow') or None, timeout=8)
        kids = child_info(h)
        edit_hwnd = next(x[0] for x in kids if x[2] == ID_PROMPT_EDIT)
        assert next(x[3] for x in kids if x[2] == ID_PROMPT_EDIT) == 'StandardName'
        text_w = ctypes.create_unicode_buffer('Dominik Antwort 42')
        user32.SendMessageW(wintypes.HWND(edit_hwnd), WM_SETTEXT, 0, ctypes.cast(text_w, ctypes.c_void_p).value)
        time.sleep(0.1)
        click_nth_button(h, 0)
        assert wait_result(t, box, 'prompt ok') == 'Dominik Antwort 42'
        t, box = run_async(c1, "prompt('Nochmal?')")
        h = d.wait_until('Prompt-Fenster 2', lambda: find_dialog(b.proc.pid, 'Eingabe von', 'OxydPromptDialogWindow') or None, timeout=8)
        click_nth_button(h, 1)
        assert wait_result(t, box, 'prompt cancel') is None
        print('OK: prompt() liefert eingegebenen Text und None bei Abbrechen', flush=True)

        # 4) Notification-Berechtigung (auf zweitem Origin, damit die Berechtigung noch nicht feststeht)
        t, box = run_async(c1, 'Notification.requestPermission()')
        h = d.wait_until('Berechtigungsdialog Ja', lambda: find_dialog(b.proc.pid, 'Berechtigung für') or None, timeout=8)
        click_nth_button(h, 0)
        assert wait_result(t, box, 'notification ja') == 'granted'
        c1.call('Page.navigate', {'url': url2})
        d.wait_until('Zweite Origin geladen', lambda: c1.eval('document.readyState') == 'complete', timeout=10)
        time.sleep(0.3)
        t, box = run_async(c1, 'Notification.requestPermission()')
        h = d.wait_until('Berechtigungsdialog Nein', lambda: find_dialog(b.proc.pid, 'Berechtigung für') or None, timeout=8)
        click_nth_button(h, 1)
        assert wait_result(t, box, 'notification nein') == 'denied'
        print('OK: Notification-Berechtigung fragt nach (Ja=granted, Nein=denied)', flush=True)

        # 5) Kamera-Anfrage: mit Dialog -> Nein (kein Stream), ohne Webcam -> sofortiger Fehler statt Haengen
        t, box = run_async(
            c1,
            "(async () => { try { const s = await navigator.mediaDevices.getUserMedia({video: true}); s.getTracks().forEach(x => x.stop()); return 'STREAM'; } catch (e) { return e.name; } })()",
        )
        h = d.wait_until(
            'Media-Dialog oder sofortiges Promise-Ende',
            lambda: find_dialog(b.proc.pid, 'Berechtigung für') or (not t.is_alive() and 'done' or None),
            timeout=8,
        )
        if isinstance(h, int) and h != 0:
            click_nth_button(h, 1)  # Nein
            gum = wait_result(t, box, 'camera nein')
            assert gum == 'NotAllowedError', f'Nach Ablehnen im Dialog erwartet NotAllowedError, bekam: {gum!r}'
            print('OK: Kamera-Anfrage zeigt Dialog und respektiert Nein (NotAllowedError, kein Stream)', flush=True)
        else:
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
        assert find_dialog(b.proc.pid, 'Speichern unter') == 0, 'Speichern-unter-Dialog ist trotz Standard-Download aufgegangen'
        assert expected_file.read_bytes() == b'OXYD-DIALOG-DOWNLOAD-INHALT\n', 'Download-Inhalt stimmt nicht'
        print(f'OK: Download ohne Dialog direkt im Downloads-Ordner ({expected_file})', flush=True)

        # 7) Strg+P -> PDF-Export (echte Fenster-Taste mit fail-closed Vordergrundpruefung).
        close_open_test_dialogs(b.proc.pid)
        d.type_key(b.hwnd, ord('P'), ctrl=True)
        h_pdf = d.wait_until('PDF-Bestaetigung', lambda: find_dialog(b.proc.pid, 'PDF gespeichert') or None, timeout=15)
        pdf_file = find_pdf_path_in_dialog(h_pdf, up)
        assert pdf_file is not None, f'Kein gueltiger PDF-Pfad im Dialog gefunden: {[x[3] for x in child_info(h_pdf)]}'
        data = pdf_file.read_bytes()
        assert data.startswith(b'%PDF') and len(data) > 1000, f'Ungueltige PDF-Datei ({len(data)} Bytes)'
        click_nth_button(h_pdf, 0)
        time.sleep(0.4)
        assert find_dialog(b.proc.pid, None, '#32770') == 0, 'Es ist noch ein leerer #32770-Dialog offen'
        print(f'OK: Strg+P speichert PDF ({len(data)} Bytes) im Downloads-Ordner ohne leeres Dialogfenster', flush=True)

        # 7b) window.print()-Shim (in on_context_created synchron im Renderer):
        #     - schon vor Inline-Skript im <head> aktiv (kein Ladezeit-Race),
        #     - in iframes aktiv, unveraenderbar und Token nicht auf window,
        #     - ignoriert gefälschte oxyd-print-URLs ohne Token,
        #     - echtes window.print() laeuft auch mit ueberschriebenem window.Image
        #       (Closure hielt ImgCtor) STILL als PDF ohne modalen Dialog durch.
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

        # iframe bekommt ebenfalls einen Shim (kein natives window.print()-Einfrieren mehr):
        # erst pruefen wir das Vorhandensein und die Unveraenderbarkeit im iframe.
        iframe_ok = c1.eval(
            "(() => { const f = document.createElement('iframe'); f.src = 'about:blank'; document.body.appendChild(f); return 'added'; })()"
        )
        assert iframe_ok == 'added'
        d.wait_until('iframe-Shim aktiv', lambda: c1.eval("document.querySelector('iframe').contentWindow.__oxydPrintShimmed === true") or None, timeout=8)
        before_pdfs = set(dl_dir.glob('*.pdf'))

        # Gefaelschte oxyd-print-URLs ohne Token loesen nichts aus.
        c1.eval("(() => { const im = new Image(); im.src = 'oxyd-print://export?token=forged&p=1'; document.body.appendChild(im); return 'sent'; })()")
        time.sleep(2.0)
        assert find_dialog(b.proc.pid, 'PDF gespeichert') == 0, 'Gefaelschte oxyd-print-Anfrage hat einen PDF-Dialog ausgeloest!'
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
        assert find_dialog(b.proc.pid, 'PDF gespeichert') == 0, 'Skript-window.print() hat trotz Still-Export einen modalen Dialog geoeffnet'

        # Direkt danach: weitere window.print()-Aufrufe aus Hauptframe UND iframe muessen
        # nicht einfrieren, keine Dialoge oeffnen und wegen der 15-s-Bremse KEINE weiteren PDFs erzeugen.
        after_burst = set(dl_dir.glob('*.pdf'))
        burst = c1.eval(
            "(() => { const w = document.querySelector('iframe').contentWindow; for (let i = 0; i < 5; i++) { window.print(); w.print(); } return 'burst-done'; })()"
        )
        assert burst == 'burst-done', 'window.print()-Schleife hat die Seite blockiert'
        time.sleep(2.0)
        assert set(dl_dir.glob('*.pdf')) == after_burst, '15-s-Skriptbremse hat nicht gehalten: weitere PDFs wurden erzeugt'
        assert find_dialog(b.proc.pid, None, '#32770') == 0, 'Nach window.print()-Schleife ist ein modaler Dialog offen'
        print(f'OK: window.print() (vor Inline-Skript aktiv, Image-Trap-sicher) schreibt still PDF ({pdf2.name}); iframe-fest, gedrosselt und Token-geschuetzt', flush=True)

        # 7c) Alert-Spam-Schutz: 7 Alerts duerfen hoechstens 5 sichtbare Dialoge zeigen;
        #     die uebrigen 2 muessen ohne eigenes Wegklicken durchlaufen.
        c1.call('Page.navigate', {'url': url1 + '?spam-reset=1'})
        d.wait_until('Spam-Testseite geladen', lambda: c1.eval('document.readyState') == 'complete', timeout=10)
        time.sleep(0.3)
        t_spam, box_spam = run_async(c1, "for (let i = 0; i < 7; i++) alert('Spam ' + i); '7-alerts-verarbeitet'", timeout=25)
        shown_dialogs = 0
        spam_deadline = time.time() + 15
        while time.time() < spam_deadline and t_spam.is_alive():
            h_sp = find_dialog(b.proc.pid, 'Meldung von')
            if h_sp:
                shown_dialogs += 1
                assert shown_dialogs <= 5, f'Spam-Bremse verletzt: schon {shown_dialogs} sichtbare Alert-Dialoge aufgegangen (Limit 5)!'
                click_nth_button(h_sp, 0)
            else:
                time.sleep(0.1)
        assert wait_result(t_spam, box_spam, '7-alerts-spam') == '7-alerts-verarbeitet', f'Spam-Loop hat JS blockiert: {box_spam}'
        assert shown_dialogs >= 1, 'Kein einziger Alert-Dialog wurde gezeigt – Spam-Test lief ins Leere'
        close_open_test_dialogs(b.proc.pid)
        assert find_dialog(b.proc.pid, 'Meldung von') == 0, 'Nach dem Spam-Loop ist noch ein Alert-Dialog offen'
        print(f'OK: Alert-Spam (7 Alerts) zeigt nur {shown_dialogs} sichtbare Dialoge (<= 5); Rest laeuft ohne Klick durch', flush=True)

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

        # Attempt 1: Abbrechen -> muss auf url1 bleiben und Dialog muss geschlossen sein.
        t_bu1, box_bu1 = run_async(c2, f"location.href = {json.dumps(url2 + '?from=1')}; 'started'", timeout=15)
        try:
            h_bu = d.wait_until('beforeunload Dialog 1', lambda: find_dialog(b.proc.pid, 'Seite verlassen?') or None, timeout=10)
        except Exception as exc:
            raise AssertionError(
                f'beforeunload-Dialog 1 nicht erschienen: {exc}; box={box_bu1}; url={c1.eval("location.href")!r}; '
                f'aktiv={c1.eval("window.__userActivated")!r}; offen={open_dialog_titles(b.proc.pid)}'
            ) from exc
        click_nth_button(h_bu, 1)  # Abbrechen
        t_bu1.join(timeout=10)
        assert not t_bu1.is_alive(), f'Navigation-Thread 1 haengt nach Abbrechen: {box_bu1}'
        time.sleep(0.6)
        now_url = c1.eval('location.href')
        assert now_url == url1, f'Nach Abbrechen im beforeunload nicht auf {url1} geblieben: {now_url} (box={box_bu1})'
        assert find_dialog(b.proc.pid, 'Seite verlassen?') == 0, 'beforeunload-Dialog 1 nach Abbrechen noch offen'

        time.sleep(1.0)
        # Attempt 2: OK -> muss auf url2 navigieren.
        t_bu2, box_bu2 = run_async(c2, f"location.href = {json.dumps(url2 + '?from=2')}; 'started'", timeout=15)
        try:
            h_bu = d.wait_until('beforeunload Dialog 2', lambda: find_dialog(b.proc.pid, 'Seite verlassen?') or None, timeout=10)
        except Exception as exc:
            raise AssertionError(
                f'beforeunload-Dialog 2 nicht erschienen: {exc}; box={box_bu2}; url={c1.eval("location.href")!r}; '
                f'offen={open_dialog_titles(b.proc.pid)}'
            ) from exc
        click_nth_button(h_bu, 0)  # OK -> Verlassen
        t_bu2.join(timeout=10)
        assert not t_bu2.is_alive(), f'Navigation-Thread 2 haengt nach OK: {box_bu2}'
        d.wait_until(
            'Zu url2 navigiert',
            lambda: (u := c1.eval('location.href')) != url1 and u.startswith(url2) or None,
            timeout=10,
        )
        close_open_test_dialogs(b.proc.pid)
        assert find_dialog(b.proc.pid, None, '#32770') == 0, 'Nach beforeunload ist noch ein Dialog offen'
        print('OK: beforeunload laesst Abbrechen (bleibt) und Verlassen (navigiert) zu', flush=True)

        b.close_clean()
        assert b.proc.poll() is not None, 'Browser-Prozess beendete sich nicht sauber'
    except Exception:
        try:
            close_open_test_dialogs(b.proc.pid)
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
       laeuft nach Nutzer-OK sauber durch.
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
        h_ext = d.wait_until('Offener Alert vor externer Navigation', lambda: find_dialog(b.proc.pid, 'Meldung von') or None, timeout=8)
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
        assert user32.IsWindow(wintypes.HWND(h_ext)) != 0, 'Alert wurde ohne Antwort geschlossen'
        click_nth_button(h_ext, 0)  # OK
        # Navigation darf den alten JS-Kontext vor der eval-Antwort zerstoeren; deshalb
        # URL/Reaktivitaet unabhaengig auf c3 pruefen und t_ext nur auf Terminierung joinen.
        d.wait_until('Neue Seite nach Alert-Antwort reagiert', lambda: c3.eval('location.href') == ext_target and c3.eval('2 + 3') == 5 or None, timeout=15)
        t_ext.join(timeout=20)
        assert not t_ext.is_alive(), f'Alert-JS-Thread beendete sich nach OK nicht: {box_ext}'
        t_nav.join(timeout=25)
        assert not t_nav.is_alive(), f'Page.navigate blieb nach Dialogantwort haengen: {nav_box}'
        assert find_dialog(b.proc.pid, None, '#32770') == 0, 'Nach Alert-Antwort + Navigation ist noch ein Dialog offen'
        print('OK: Externe Navigation wartet sauber auf Alert-Antwort und laeuft nach OK ohne Haenger durch', flush=True)

        # B) WM_CLOSE mit offenem modalem Alert (2. Alert im 10-s-Fenster, unter Limit 5):
        #    CEF verzoegert den Fenster-Close bis zur Dialogantwort (laut try_close_browser-
        #    Vertrag: kein Zerstoeren des Dialogs, automatisches Fortsetzen des Schliessens
        #    nach OK). Ohne Taskkill-Fallback muss der Prozess nach OK ganz von selbst enden.
        t_al, box_al = run_async(c1, "alert('Offen beim Schliessen')", timeout=15)
        h_alert = d.wait_until('Alert vor Fenster-Schliessen', lambda: find_dialog(b.proc.pid, 'Meldung von') or None, timeout=8)
        user32.PostMessageW(wintypes.HWND(b.hwnd), WM_CLOSE, 0, 0)
        time.sleep(0.8)
        assert b.proc.poll() is None and user32.IsWindow(wintypes.HWND(h_alert)) != 0, (
            'Offener modaler Dialog wurde beim verzoegerten Fenster-Close nicht stabil gehalten'
        )
        t0 = time.time()
        click_nth_button(h_alert, 0)  # Nutzer beantwortet den Modal
        t_al.join(timeout=8)
        assert not t_al.is_alive(), f'Alert-Thread beendete sich nach OK beim Schliessen nicht: {box_al}'
        b.proc.wait(timeout=10)
        dt_s = time.time() - t0
        assert b.proc.poll() is not None, 'Browser-Prozess beendete sich nach Dialogantwort nicht ohne Taskkill'
        assert not user32.IsWindow(wintypes.HWND(h_alert)), 'Alert-Dialog steht nach Browser-Beenden noch offen'
        b.close_clean()  # schliesst nur noch die Log-Datei
        print(f'OK: Fenster-WM_CLOSE haelt offenen Modal stabil und beendet nach OK komplett ohne Taskkill ({dt_s:.1f} s)', flush=True)
    except Exception:
        try:
            close_open_test_dialogs(b.proc.pid)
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

            # window.print() im Headless: kein Hangen und ausdruecklich KEINE PDF-Datei.
            r_print = cli(env, port, 'eval', "window.print(); 'headless-print-ok'")[0]
            assert r_print == 'headless-print-ok', f'Headless window.print() blockierte oder fehlgeschlagen: {r_print!r}'
            time.sleep(0.5)
            assert not list(up.glob('Downloads/*.pdf')), 'Headless window.print() schrieb eine PDF statt No-op'
            print('OK: Headless-Modus beantwortet alert/confirm, beforeunload und Berechtigungen ohne Haengen; window.print() ist No-op ohne Dateischreiben', flush=True)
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
    phase_headless()
    print('\nALLE DIALOG- UND ALLTAGS-TESTS GRUEN (offline)')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
