"""Windows-Desktopfenster-UI-Automatisierungstest (offline, echte Fenster-Tasten).

Startet das echte, sichtbare Desktopfenster (nicht headless) in einer isolierten
Umgebung und steuert es mit Win32-SendInput-Tastatureingaben:
1. Strg+L fokussiert die Adressleiste; URL eintippen + Enter navigiert.
2. Strg+T oeffnet einen neuen Tab; Strg+Tab wechselt den sichtbaren Tab.
3. Strg+D setzt/entfernt Lesezeichen (Datei und Stern-Button im Fenster).
4. Strg+W schliesst den Tab; Strg+Shift+T oeffnet ihn wieder.
5. Eingabe ohne Pause direkt nach Strg+L (ein Input-Batch) verliert kein Zeichen.
6. Esc schliesst Adressleisten-Vorschlaege und setzt danach Adresse auf die aktuelle
   Seite zurueck; der Fokus geht an den Seiteninhalt, ohne zu navigieren.
7. Hover-URL-Statusblase: CDP-Maus ueber einen Link zeigt das Ziel unten links
   (GDI-Pixelvergleich), die Blase flackert nicht (mouseenter/-leave-Zaehler)
   und verschwindet beim Wegbewegen.
8. Absturz-Wiederherstellung: Kill haelt das Sitzungsjournal fest, Strg+Shift+T
   stellt Tabs und aktiven Tab im neuen Fenster wieder her; sauberes Schliessen
   loescht das Journal. Keine Restprozesse nach dem Test.
"""
from contextlib import ExitStack
import ctypes
from ctypes import wintypes
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import base64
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
import urllib.request
import urllib.parse

from offline_env import BUNDLE, prepare_env, free_port

user32 = ctypes.WinDLL('user32', use_last_error=True)
kernel32 = ctypes.WinDLL('kernel32', use_last_error=True)

OVERLAY_TITLES = {
    'Oxyd Lesezeichen',
    'Oxyd Lesezeichen-Stern',
    'Oxyd Tab-Leiste',
    'Oxyd Tabs-Menü',
    'Oxyd Dialog',
}

KEYEVENTF_KEYUP = 0x0002
KEYEVENTF_UNICODE = 0x0004
VK_CONTROL = 0x11
VK_SHIFT = 0x10
VK_MENU = 0x12
VK_RETURN = 0x0D
VK_TAB = 0x09
WM_CLOSE = 0x0010


class KEYBDINPUT(ctypes.Structure):
    _fields_ = [
        ('wVk', wintypes.WORD),
        ('wScan', wintypes.WORD),
        ('dwFlags', wintypes.DWORD),
        ('time', wintypes.DWORD),
        ('dwExtraInfo', ctypes.c_size_t),
    ]


class MOUSEINPUT(ctypes.Structure):
    _fields_ = [
        ('dx', wintypes.LONG),
        ('dy', wintypes.LONG),
        ('mouseData', wintypes.DWORD),
        ('dwFlags', wintypes.DWORD),
        ('time', wintypes.DWORD),
        ('dwExtraInfo', ctypes.c_size_t),
    ]


class HARDWAREINPUT(ctypes.Structure):
    _fields_ = [
        ('uMsg', wintypes.DWORD),
        ('wParamL', wintypes.WORD),
        ('wParamH', wintypes.WORD),
    ]


class INPUTUNION(ctypes.Union):
    _fields_ = [('ki', KEYBDINPUT), ('mi', MOUSEINPUT), ('hi', HARDWAREINPUT)]


class INPUT(ctypes.Structure):
    _fields_ = [('type', wintypes.DWORD), ('u', INPUTUNION)]


WNDENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)

user32.SendInput.argtypes = [wintypes.UINT, ctypes.POINTER(INPUT), ctypes.c_int]
user32.SendInput.restype = wintypes.UINT
user32.PostMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
user32.PostMessageW.restype = wintypes.BOOL
user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
user32.GetWindowThreadProcessId.restype = wintypes.DWORD
user32.IsWindowVisible.argtypes = [wintypes.HWND]
user32.IsWindowVisible.restype = wintypes.BOOL
user32.GetWindow.argtypes = [wintypes.HWND, wintypes.UINT]
user32.GetWindow.restype = wintypes.HWND
user32.ShowWindow.argtypes = [wintypes.HWND, ctypes.c_int]
user32.ShowWindow.restype = wintypes.BOOL
user32.BringWindowToTop.argtypes = [wintypes.HWND]
user32.BringWindowToTop.restype = wintypes.BOOL
user32.SetForegroundWindow.argtypes = [wintypes.HWND]
user32.SetForegroundWindow.restype = wintypes.BOOL
user32.GetForegroundWindow.argtypes = []
user32.GetForegroundWindow.restype = wintypes.HWND
user32.AttachThreadInput.argtypes = [wintypes.DWORD, wintypes.DWORD, wintypes.BOOL]
user32.AttachThreadInput.restype = wintypes.BOOL
user32.EnumWindows.argtypes = [WNDENUMPROC, wintypes.LPARAM]
user32.EnumWindows.restype = wintypes.BOOL
kernel32.GetCurrentThreadId.argtypes = []
kernel32.GetCurrentThreadId.restype = wintypes.DWORD


def foreground_is(hwnd: int) -> bool:
    return (user32.GetForegroundWindow() or 0) == hwnd


def assert_foreground(hwnd: int) -> None:
    """Fail-closed direkt vor SendInput: nur senden, wenn unser Fenster vorne ist."""
    if not foreground_is(hwnd):
        raise AssertionError(
            f'Testfenster {hwnd} ist nicht Vordergrund ({user32.GetForegroundWindow()})'
        )


def _send_events(hwnd: int | None, events: list[tuple[int, int, int]]) -> None:
    if not events:
        return
    if hwnd is not None:
        assert_foreground(hwnd)
    arr = (INPUT * len(events))()
    for i, (vk, scan, flags) in enumerate(events):
        arr[i].type = 1  # INPUT_KEYBOARD
        arr[i].u.ki = KEYBDINPUT(vk, scan, flags, 0, 0)
    sent = user32.SendInput(len(arr), arr, ctypes.sizeof(INPUT))
    if sent != len(arr):
        raise RuntimeError(
            f'SendInput {sent}/{len(arr)} fehlgeschlagen (Vordergrund ok): {ctypes.get_last_error()}'
        )


def _key_events(vk: int, ctrl: bool = False, shift: bool = False, alt: bool = False) -> list[tuple[int, int, int]]:
    ev: list[tuple[int, int, int]] = []
    if ctrl:
        ev.append((VK_CONTROL, 0, 0))
    if shift:
        ev.append((VK_SHIFT, 0, 0))
    if alt:
        ev.append((VK_MENU, 0, 0))
    ev.append((vk, 0, 0))
    ev.append((vk, 0, KEYEVENTF_KEYUP))
    if alt:
        ev.append((VK_MENU, 0, KEYEVENTF_KEYUP))
    if shift:
        ev.append((VK_SHIFT, 0, KEYEVENTF_KEYUP))
    if ctrl:
        ev.append((VK_CONTROL, 0, KEYEVENTF_KEYUP))
    return ev


def send_key(hwnd: int, vk: int, ctrl: bool = False, shift: bool = False, alt: bool = False) -> None:
    try:
        _send_events(hwnd, _key_events(vk, ctrl, shift, alt))
    except Exception:
        # Keine logisch klemmenden Modifier-Tasten hinterlassen (best-effort).
        ups = []
        if ctrl:
            ups.append((VK_CONTROL, 0, KEYEVENTF_KEYUP))
        if shift:
            ups.append((VK_SHIFT, 0, KEYEVENTF_KEYUP))
        if alt:
            ups.append((VK_MENU, 0, KEYEVENTF_KEYUP))
        if ups:
            try:
                _send_events(hwnd, ups)
            except Exception:
                pass
        raise


def _text_events(text: str) -> list[tuple[int, int, int]]:
    ev: list[tuple[int, int, int]] = []
    for ch in text:
        ev.append((0, ord(ch), KEYEVENTF_UNICODE))
        ev.append((0, ord(ch), KEYEVENTF_UNICODE | KEYEVENTF_KEYUP))
    return ev


def send_text(hwnd: int, text: str) -> None:
    # KEYEVENTF_UNICODE schickt WM_CHAR direkt, unabhaengig vom Tastaturlayout.
    ev = _text_events(text)
    for i in range(0, len(ev), 40):
        _send_events(hwnd, ev[i:i + 40])


def navigate_via_address(hwnd: int, text: str, pause_after_hotkey: float = 0.4) -> None:
    force_foreground(hwnd)
    send_key(hwnd, ord('L'), ctrl=True)
    if pause_after_hotkey > 0:
        time.sleep(pause_after_hotkey)
    send_text(hwnd, text)
    send_key(hwnd, VK_RETURN)


def main_windows_for_pid(pid: int) -> list[int]:
    res: list[int] = []

    def cb(hwnd, _lp):
        p = wintypes.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(p))
        hwnd_int = int(hwnd)
        if p.value == pid and user32.IsWindowVisible(hwnd_int) and not user32.GetWindow(hwnd_int, 4):
            res.append(hwnd_int)
        return True

    user32.EnumWindows(WNDENUMPROC(cb), 0)
    return res


def force_foreground(hwnd: int) -> None:
    """Bringt nur unser Testfenster in den Vordergrund und prueft das nach."""
    cur = kernel32.GetCurrentThreadId()
    fg = user32.GetForegroundWindow() or 0
    fg_tid = user32.GetWindowThreadProcessId(fg, None) if fg else 0
    t_tid = user32.GetWindowThreadProcessId(hwnd, None)
    user32.AttachThreadInput(cur, fg_tid, True)
    user32.AttachThreadInput(cur, t_tid, True)
    try:
        user32.ShowWindow(hwnd, 9)  # SW_RESTORE
        user32.BringWindowToTop(hwnd)
        user32.SetForegroundWindow(hwnd)
    finally:
        user32.AttachThreadInput(cur, t_tid, False)
        user32.AttachThreadInput(cur, fg_tid, False)
    deadline = time.time() + 3
    while time.time() < deadline:
        if foreground_is(hwnd):
            time.sleep(0.12)
            assert_foreground(hwnd)
            return
        time.sleep(0.05)
    raise AssertionError(f'Testfenster {hwnd} ist nicht im Vordergrund ({user32.GetForegroundWindow()})')


def type_key(hwnd: int, vk: int, ctrl: bool = False, shift: bool = False, alt: bool = False) -> None:
    force_foreground(hwnd)
    send_key(hwnd, vk, ctrl=ctrl, shift=shift, alt=alt)


def all_targets(port: str) -> list[dict]:
    with urllib.request.urlopen(f'http://127.0.0.1:{int(port)}/json/list', timeout=3) as r:
        return json.loads(r.read().decode('utf-8'))


# --- GDI-Fensterbilder (PrintWindow PW_RENDERFULLCONTENT) fuer native Overlays ---

gdi32 = ctypes.WinDLL('gdi32', use_last_error=True)
gdi32.CreateCompatibleDC.argtypes = [wintypes.HDC]
gdi32.CreateCompatibleDC.restype = wintypes.HDC
gdi32.CreateCompatibleBitmap.argtypes = [wintypes.HDC, wintypes.INT, wintypes.INT]
gdi32.CreateCompatibleBitmap.restype = wintypes.HBITMAP
gdi32.SelectObject.argtypes = [wintypes.HDC, wintypes.HGDIOBJ]
gdi32.SelectObject.restype = wintypes.HGDIOBJ
gdi32.DeleteObject.argtypes = [wintypes.HGDIOBJ]
gdi32.DeleteObject.restype = wintypes.BOOL
gdi32.DeleteDC.argtypes = [wintypes.HDC]
gdi32.DeleteDC.restype = wintypes.BOOL
gdi32.GetDIBits.argtypes = [wintypes.HDC, wintypes.HBITMAP, wintypes.UINT, wintypes.UINT,
                            ctypes.c_void_p, ctypes.c_void_p, wintypes.UINT]
gdi32.GetDIBits.restype = wintypes.INT
user32.GetWindowDC.argtypes = [wintypes.HWND]
user32.GetWindowDC.restype = wintypes.HDC
user32.ReleaseDC.argtypes = [wintypes.HWND, wintypes.HDC]
user32.ReleaseDC.restype = wintypes.INT
user32.PrintWindow.argtypes = [wintypes.HWND, wintypes.HDC, wintypes.UINT]
user32.PrintWindow.restype = wintypes.BOOL
user32.GetWindowRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
user32.GetWindowRect.restype = wintypes.BOOL


class _BITMAPINFOHEADER(ctypes.Structure):
    _fields_ = [
        ('biSize', wintypes.DWORD), ('biWidth', wintypes.LONG), ('biHeight', wintypes.LONG),
        ('biPlanes', wintypes.WORD), ('biBitCount', wintypes.WORD),
        ('biCompression', wintypes.DWORD), ('biSizeImage', wintypes.DWORD),
        ('biXPelsPerMeter', wintypes.LONG), ('biYPelsPerMeter', wintypes.LONG),
        ('biClrUsed', wintypes.DWORD), ('biClrImportant', wintypes.DWORD),
    ]


class _BITMAPINFO(ctypes.Structure):
    _fields_ = [('bmiHeader', _BITMAPINFOHEADER), ('bmiColors', wintypes.DWORD * 3)]


def window_pixels(hwnd: int) -> tuple[int, int, bytes]:
    """32bpp-BGRA-Puffer (zeilenweise oben-nach-unten) des Fensters; 0/0 ist links oben."""
    rect = wintypes.RECT()
    if not user32.GetWindowRect(wintypes.HWND(hwnd), ctypes.byref(rect)):
        raise ctypes.WinError(ctypes.get_last_error())
    width, height = rect.right - rect.left, rect.bottom - rect.top
    hdc = user32.GetWindowDC(wintypes.HWND(hwnd))
    mem = gdi32.CreateCompatibleDC(hdc)
    bitmap = gdi32.CreateCompatibleBitmap(hdc, width, height)
    gdi32.SelectObject(mem, bitmap)
    try:
        if not user32.PrintWindow(wintypes.HWND(hwnd), mem, 2):  # PW_RENDERFULLCONTENT
            raise ctypes.WinError(ctypes.get_last_error())
        info = _BITMAPINFO()
        info.bmiHeader = _BITMAPINFOHEADER(
            ctypes.sizeof(_BITMAPINFOHEADER), width, -height, 1, 32, 0,
            width * height * 4, 0, 0, 0, 0,
        )
        buf = (ctypes.c_ubyte * (width * height * 4))()
        lines = gdi32.GetDIBits(mem, bitmap, 0, height, buf, ctypes.byref(info), 0)
        if lines != height:
            raise ctypes.WinError(ctypes.get_last_error())
        return width, height, bytes(buf)
    finally:
        gdi32.DeleteObject(bitmap)
        gdi32.DeleteDC(mem)
        user32.ReleaseDC(wintypes.HWND(hwnd), hdc)


def pixel_crop(pixels: tuple[int, int, bytes], left: int, bottom: int, width: int, height: int) -> bytes:
    """Rechteckiger Ausschnitt: x=left, y=bottom-height .. bottom (von unten gezaehlt)."""
    full_w, full_h, data = pixels
    out = bytearray()
    for row in range(height):
        start = ((full_h - bottom + row) * full_w + left) * 4
        out += data[start:start + width * 4]
    return bytes(out)


def pixel_diff(a: bytes, b: bytes) -> float:
    """Anteil abweichender Bytes (0..1)."""
    if len(a) != len(b):
        raise AssertionError(f'Bildausschnitte unterschiedlich gross: {len(a)} vs {len(b)}')
    changed = sum(1 for x, y in zip(a, b) if x != y)
    return changed / len(a)


def user_tabs(port: str) -> list[dict]:
    """Nur echte Benutzer-Tabs (keine internen Toolbar-/Tab-/Lesezeichen-Overlays)."""
    out = []
    for t in all_targets(port):
        if t.get('type') != 'page':
            continue
        url = t.get('url', '')
        title = t.get('title', '')
        if title in OVERLAY_TITLES and url.startswith('data:text/html;base64,'):
            continue
        out.append(t)
    return out


def star_target(port: str) -> dict | None:
    for t in all_targets(port):
        if t.get('type') == 'page' and t.get('title') == 'Oxyd Lesezeichen-Stern':
            return t
    return None


def _ws_send_frame(sock: socket.socket, opcode: int, payload: bytes) -> None:
    header = bytearray([0x80 | opcode])
    n = len(payload)
    if n < 126:
        header.append(0x80 | n)
    elif n < 65536:
        header.append(0x80 | 126)
        header.extend(struct.pack('!H', n))
    else:
        header.append(0x80 | 127)
        header.extend(struct.pack('!Q', n))
    mask = os.urandom(4)
    header.extend(mask)
    masked = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
    sock.sendall(bytes(header) + masked)


def cdp_eval(ws_url: str, expr: str, timeout: float = 5.0):
    result = cdp_request(ws_url, 'Runtime.evaluate', {'expression': expr, 'returnByValue': True}, timeout)
    return result.get('result', {}).get('value')


def cdp_request(ws_url: str, method: str, params: dict, timeout: float = 5.0):
    """Minimaler CDP-Client (stdlib only), um auch interne UI-Overlays abzufragen."""
    parsed = urllib.parse.urlparse(ws_url)
    host = parsed.hostname or '127.0.0.1'
    port = parsed.port or 80
    path = parsed.path + (f'?{parsed.query}' if parsed.query else '')
    sock = socket.create_connection((host, port), timeout=timeout)
    try:
        sock.settimeout(timeout)
        key = base64.b64encode(os.urandom(16)).decode('ascii')
        handshake = (
            f'GET {path} HTTP/1.1\r\n'
            f'Host: {host}:{port}\r\n'
            'Upgrade: websocket\r\n'
            'Connection: Upgrade\r\n'
            f'Sec-WebSocket-Key: {key}\r\n'
            'Sec-WebSocket-Version: 13\r\n\r\n'
        ).encode('ascii')
        sock.sendall(handshake)
        buf = b''
        while b'\r\n\r\n' not in buf:
            chunk = sock.recv(4096)
            if not chunk:
                raise ConnectionError('CDP-Handshake geschlossen')
            buf += chunk
        head, rest = buf.split(b'\r\n\r\n', 1)
        if b'101' not in head.split(b'\r\n', 1)[0]:
            raise ConnectionError(f'CDP-Handshake fehlgeschlagen: {head[:120]!r}')

        def recv_exact(n: int) -> bytes:
            nonlocal rest
            while len(rest) < n:
                chunk = sock.recv(65536)
                if not chunk:
                    raise ConnectionError('CDP-Verbindung geschlossen')
                rest += chunk
            out, rest = rest[:n], rest[n:]
            return out

        req_id = 1
        req = json.dumps({
            'id': req_id,
            'method': method,
            'params': params,
        }).encode('utf-8')
        _ws_send_frame(sock, 0x1, req)

        message = bytearray()
        while True:
            b0, b1 = recv_exact(2)
            fin = bool(b0 & 0x80)
            opcode = b0 & 0x0F
            length = b1 & 0x7F
            if length == 126:
                (length,) = struct.unpack('!H', recv_exact(2))
            elif length == 127:
                (length,) = struct.unpack('!Q', recv_exact(8))
            mask = recv_exact(4) if (b1 & 0x80) else None
            payload = recv_exact(length)
            if mask:
                payload = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
            if opcode == 0x9:  # Ping -> Pong
                _ws_send_frame(sock, 0xA, payload)
                continue
            if opcode == 0x8:
                raise ConnectionError('CDP-WebSocket wurde geschlossen')
            if opcode in (0x0, 0x1, 0x2):
                message.extend(payload)
                if fin:
                    data = json.loads(bytes(message).decode('utf-8'))
                    message.clear()
                    if data.get('id') != req_id:
                        continue
                    if 'error' in data:
                        raise RuntimeError(f'CDP-Protokollfehler: {data["error"]}')
                    result = data.get('result', {})
                    if 'exceptionDetails' in result:
                        raise RuntimeError(f'JS-Ausnahme: {result["exceptionDetails"]}')
                    return result
    finally:
        try:
            sock.close()
        except OSError:
            pass


def tab_info(port: str) -> list[tuple[str, str, str]]:
    """Liste von (target_id, location.href, visibilityState) der Benutzer-Tabs."""
    result = []
    for t in user_tabs(port):
        tid = t['id']
        try:
            ws_url = t.get('webSocketDebuggerUrl')
            if not ws_url:
                continue
            info = cdp_eval(ws_url, 'JSON.stringify([location.href, document.visibilityState])')
            if not isinstance(info, str):
                raise ValueError(f'Unerwartete CDP-Antwort: {info!r}')
            url, vis = json.loads(info)
            result.append((tid, url, vis))
        except (OSError, ValueError, TypeError, KeyError, RuntimeError, ConnectionError):
            # Tab navigiert gerade oder wurde geschlossen.
            continue
    return result


def visible_url(port: str) -> str:
    urls = [url for _tid, url, vis in tab_info(port) if vis == 'visible']
    assert len(urls) == 1, f'Erwartet genau 1 sichtbaren Tab, gefunden: {urls} ({tab_info(port)})'
    return urls[0]


def active_tab_focused(port: str) -> bool | None:
    """document.hasFocus() im sichtbaren Benutzer-Tab (None, solange nicht ermittelbar)."""
    for t in user_tabs(port):
        ws = t.get('webSocketDebuggerUrl')
        if not ws:
            continue
        try:
            if cdp_eval(ws, 'document.visibilityState') == 'visible':
                return cdp_eval(ws, 'document.hasFocus()') or None
        except (OSError, ValueError, TypeError, KeyError, RuntimeError, ConnectionError):
            continue
    return None


def wait_until(desc: str, fn, timeout: float = 12.0):
    deadline = time.time() + timeout
    last_error = None
    while time.time() < deadline:
        try:
            value = fn()
            if value:
                return value
        except Exception as exc:  # noqa: BLE001 - Retry-Loop fuer transiente CDP-/UI-Zustaende
            last_error = exc
        time.sleep(0.25)
    raise AssertionError(f'Timeout ({timeout}s) bei: {desc}; letzter Fehler: {last_error}')


class Browser:
    def __init__(self, env: dict, label: str, *, extra_args=()):
        self.env = dict(env)
        self.label = label
        self.port = free_port()
        self.env['OXYD_AGENT_PORT'] = self.port
        self.log_path = Path(self.env['TMP']) / f'desktop-{label}.log'
        self.log = open(self.log_path, 'wb')
        self.proc = None
        try:
            self.launch_time = time.perf_counter()
            self.proc = subprocess.Popen(
                [str(BUNDLE / 'oxyd.exe'), *extra_args],
                env=self.env,
                cwd=str(BUNDLE),
                stdout=self.log,
                stderr=self.log,
            )
        except Exception:
            self._close_log()
            raise
        self.hwnd = 0

    def _close_log(self) -> None:
        try:
            self.log.close()
        except Exception:
            pass

    def wait_ready(self) -> None:
        def ready():
            assert self.proc.poll() is None, f'Browser-Prozess beendet (Code {self.proc.returncode})'
            wins = main_windows_for_pid(self.proc.pid)
            if not wins:
                return None
            self.hwnd = wins[0]
            tabs = user_tabs(self.port)
            if not tabs:
                return None
            for _tid, _url, _vis in tab_info(self.port):
                return True
            return None

        wait_until(f'Fenster/CDP Start ({self.label})', ready, timeout=35)
        time.sleep(1.5)

    def _taskkill_tree(self) -> None:
        if self.proc is not None and self.proc.poll() is None:
            subprocess.run(
                ['taskkill.exe', '/F', '/T', '/PID', str(self.proc.pid)],
                capture_output=True, timeout=20, check=False,
            )

    def close_clean(self) -> None:
        try:
            if self.proc is not None and self.proc.poll() is None:
                hwnds = ([self.hwnd] if self.hwnd else []) or main_windows_for_pid(self.proc.pid)
                for hwnd in hwnds:
                    user32.PostMessageW(wintypes.HWND(hwnd), WM_CLOSE, 0, 0)
                try:
                    self.proc.wait(timeout=18 if hwnds else 5)
                except subprocess.TimeoutExpired:
                    for hwnd in main_windows_for_pid(self.proc.pid):
                        user32.PostMessageW(wintypes.HWND(hwnd), WM_CLOSE, 0, 0)
                    try:
                        self.proc.wait(timeout=6)
                    except subprocess.TimeoutExpired:
                        self._taskkill_tree()
                        try:
                            self.proc.wait(timeout=10)
                        except subprocess.TimeoutExpired:
                            pass
        finally:
            self._close_log()

    def kill_hard(self) -> None:
        try:
            subprocess.run(
                ['taskkill.exe', '/F', '/T', '/PID', str(self.proc.pid)],
                capture_output=True, timeout=20, check=False,
            )
            self.proc.wait(timeout=15)
        finally:
            self._close_log()


def leftover_test_processes(bundle_exe: Path, started_after: float) -> list[str]:
    """Noch laufende oxyd.exe-Prozesse aus genau diesem Bundle, die nach Testbeginn starteten."""
    ps_time = time.strftime('%Y-%m-%dT%H:%M:%S', time.localtime(started_after))
    esc_path = str(bundle_exe).replace("'", "''")
    cmd = (
        f"try {{ $start = [datetime]'{ps_time}'; "
        f"Get-Process oxyd -ErrorAction SilentlyContinue | "
        f"Where-Object {{ $_.Path -eq '{esc_path}' -and $_.StartTime -ge $start }} | "
        "Select-Object -ExpandProperty Id } "
        'catch { [Console]::Error.WriteLine($_.Exception.Message); exit 1 }; exit 0'
    )
    proc = subprocess.run(
        ['powershell.exe', '-NoProfile', '-NonInteractive', '-Command', cmd],
        capture_output=True, text=True, encoding='utf-8', errors='replace', timeout=30,
    )
    assert proc.returncode == 0, f'Prozessabfrage fehlgeschlagen: {proc.stderr.strip()}'
    return [line.strip() for line in proc.stdout.splitlines() if line.strip()]


def check_library(tmp: Path, logs: list[Path]):
    """CDP-Klicks nur im Testfenster, kein globales SendInput."""
    env = prepare_env(Path(tmp))
    env.update(OXYD_PROFILE='librarytest', USERPROFILE=str(tmp))
    browser = Browser(env, 'library')
    logs.append(browser.log_path)

    def tab(title):
        return wait_until(title, lambda: next((p for p in user_tabs(browser.port)
                                              if p['title'] == title), None))

    def click(ws, selector):
        rect = wait_until(selector, lambda: cdp_eval(ws, f"""(() => {{
            const node = document.querySelector({json.dumps(selector)});
            if (!node?.offsetWidth) return null;
            node.scrollIntoView({{block: 'center', behavior: 'instant'}});
            return node.getBoundingClientRect().toJSON();
        }})()"""))
        for event in ('mousePressed', 'mouseReleased'):
            cdp_request(ws, 'Input.dispatchMouseEvent', dict(
                type=event, button='left', clickCount=1,
                x=rect['x'] + rect['width']/2, y=rect['y'] + rect['height']/2))

    try:
        browser.wait_ready()
        home = tab('Oxyd')
        click(home['webSocketDebuggerUrl'], '[data-page=settings]')
        manager = tab('Einstellungen')
        ws = manager['webSocketDebuggerUrl']
        for page, title in [('workspaces', 'Arbeitsbereiche'), ('research', 'Recherche'),
                            ('tor-internals', 'Tor-Internals'), ('mods', 'Mods')]:
            click(ws, f'nav [data-page={page}]')
            assert tab(title)['id'] == manager['id'], f'Neuer Tab bei {title}'
        assert {p['id'] for p in user_tabs(browser.port)} == {home['id'], manager['id']}
        image = '[data-bg-mode=image]'
        assert cdp_eval(ws, f"document.querySelector('{image}').disabled")
        path = str(Path(env['LOCALAPPDATA']) / 'Oxyd' / 'mods')
        wait_until('Hinweis zum Mods-Ordner', lambda: path in cdp_eval(
            ws, "el('image-panel').offsetWidth ? el('image-panel').innerText : ''"))
        mod = Path(path) / 'testbild'
        mod.mkdir(parents=True)
        icon = Path(__file__).resolve().parents[1] / 'oxyd/resources/icons/home.png'
        (mod / 'bild.png').write_bytes(icon.read_bytes())
        wallpaper = {mode: {'image': 'bild.png'} for mode in ('light', 'dark')}
        (mod / 'manifest.json').write_text(json.dumps({
            'name': 'Testbild', 'mod': {'payload': {'wallpaper': wallpaper}},
        }), encoding='utf-8')
        click(ws, '#mods-refresh')
        wait_until('Bild verfügbar', lambda: cdp_eval(ws, f"!document.querySelector('{image}').disabled"))
        click(ws, image)
        wait_until('Bild gewählt', lambda: cdp_eval(ws, "state.mods.state.background_image_mod === 'testbild'"))
        cdp_eval(ws, "window.previousTile = document.querySelector('#image-grid button'); true")
        click(ws, '#image-grid button')
        wait_until('Bildauswahl neu aufgebaut', lambda: cdp_eval(ws, '!window.previousTile.isConnected'))
        assert cdp_eval(ws, "document.activeElement.matches('#image-grid button')"), 'Bildfokus verloren'
        click(ws, '[data-page=home]')
        background = "getComputedStyle(document.body).backgroundImage.includes('data:image/png')"
        wait_until('Bild auf Startseite sichtbar', lambda: cdp_eval(ws, background))
        click(ws, '#gear')
        ws = tab('Mods')['webSocketDebuggerUrl']
        replacement = mod.rename(mod.with_name('ersatz'))
        click(ws, '#mods-refresh')
        wait_until('Ersatzbild verfügbar', lambda: cdp_eval(ws, "state.mods.wallpaper_presets[0]?.id === 'ersatz'"))
        selected = f"document.querySelector('{image}').getAttribute('aria-pressed')"
        assert cdp_eval(ws, selected) == 'false', 'Entferntes Bild als ausgewählt markiert'
        click(ws, image)
        wait_until('Ersatzbild gewählt', lambda: cdp_eval(ws, "state.mods.state.background_image_mod === 'ersatz'"))
        (replacement / 'bild.png').unlink()
        click(ws, '#mods-refresh')
        wait_until('Keine Bilder mehr', lambda: cdp_eval(ws, f"document.querySelector('{image}').disabled"))
        assert cdp_eval(ws, selected) == 'false'
        (replacement / 'bild.png').write_bytes(icon.read_bytes())
        click(ws, '#mods-refresh')
        wait_until('Bild wieder verfügbar', lambda: cdp_eval(ws, selected) == 'true')
        tabs_before_shortcuts = {p['id'] for p in user_tabs(browser.port)}
        click(ws, 'nav [data-page=shortcuts]')
        shortcuts_tab = wait_until('Tastenkürzel', lambda: next(
            (p for p in user_tabs(browser.port) if p['title'] == 'Tastenkürzel'), None))
        assert shortcuts_tab['id'] in tabs_before_shortcuts, 'Neuer Tab bei Tastenkürzel'
        assert cdp_eval(ws, """(() => {
            const page = document.getElementById('shortcuts');
            if (!page || page.hidden || !page.offsetWidth) return false;
            const text = page.innerText;
            return ['Strg+L', 'Strg+T', 'Strg+Tab', 'Strg+Umschalt+Tab',
                    'Mausrad über der Tab-Leiste', 'Strg+D', 'Strg+P', 'Strg+S'].every(item => text.includes(item));
        })()"""), 'Tastenkürzel-Seite unvollständig'
        click(ws, 'nav [data-page=settings]')
        tab('Einstellungen')
        click(ws, '#blank')
        wait_until('Leere Startseite gespeichert', lambda: cdp_eval(ws, 'state?.blank'))
        click(ws, '[data-page=home]')
        wait_until('Leere Startseite ohne Zahnrad', lambda: cdp_eval(ws,
            "document.documentElement.classList.contains('blank') && !document.querySelector('#gear').offsetWidth"))
        assert not cdp_eval(ws, background)
        print('OK: Verwaltung in einem Tab, Mods-Leerhinweis und leere Startseite')
    finally:
        browser.close_clean()


def check_status_bar(tmp: Path, logs: list[Path]) -> None:
    """Hover-URL-Statusblase unten links: CDP-Maus + GDI-Pixelvergleich, kein SendInput."""
    port_holder = [0]

    class StatusSite(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path.startswith('/hover-target'):
                body = (b'<!doctype html><html><head><title>Ziel</title></head>'
                        b'<body>Ziel</body></html>')
            else:
                body = (
                    '<!doctype html><html><head><meta charset="utf-8"><title>Status-Hover</title>'
                    '<style>body{margin:0;height:100vh;background:#fff}a{color:#000}</style></head>'
                    '<body><h1>Hover-Testseite</h1>'
                    f'<a id="hover-link" href="http://127.0.0.1:{port_holder[0]}/hover-target" '
                    'style="position:fixed;left:0;right:0;bottom:0;height:60px;display:block">Ganz unten</a>'
                    '<script>const link=document.getElementById("hover-link");'
                    'let enter=0,leave=0;'
                    'link.addEventListener("mouseenter",()=>enter++);'
                    'link.addEventListener("mouseleave",()=>leave++);'
                    'window.__counts=()=>[enter,leave];</script></body></html>'
                ).encode('utf-8')
            self.send_response(200)
            self.send_header('Content-Type', 'text/html; charset=utf-8')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass

    site = ThreadingHTTPServer(('127.0.0.1', 0), StatusSite)
    port_holder[0] = site.server_port
    threading.Thread(target=site.serve_forever, daemon=True).start()
    env = prepare_env(Path(tmp))
    env.update(OXYD_PROFILE='statusbar', USERPROFILE=str(tmp))
    browser = Browser(env, 'status')
    logs.append(browser.log_path)
    try:
        browser.wait_ready()
        first = user_tabs(browser.port)[0]
        ws = first['webSocketDebuggerUrl']
        cdp_request(ws, 'Page.navigate', {'url': f'http://127.0.0.1:{site.server_port}/'})
        wait_until('Hover-Seite geladen', lambda: cdp_eval(ws, 'document.title') == 'Status-Hover')
        inner_h = cdp_eval(ws, 'innerHeight')

        def move(x: float, y: float):
            cdp_request(ws, 'Input.dispatchMouseEvent', {
                'type': 'mouseMoved', 'button': 'none', 'x': x, 'y': y,
            })

        # Der Hover-Punkt liegt im Link, aber rechts vom Blasenbereich.
        time.sleep(0.6)
        strip_before = pixel_crop(window_pixels(browser.hwnd), 0, 56, 320, 56)
        move(400, inner_h - 30)
        time.sleep(0.9)
        strip_hover = pixel_crop(window_pixels(browser.hwnd), 0, 56, 320, 56)
        diff = pixel_diff(strip_before, strip_hover)
        assert diff > 0.02, f'Statusblase nicht erschienen (Pixel-Diff {diff:.2%})'
        assert cdp_eval(ws, 'window.__counts()') == [1, 0], 'mouseenter nicht genau einmal'

        # Halten ohne Flackern: Die deaktivierte Blase laesst Mausereignisse durch.
        time.sleep(1.0)
        assert cdp_eval(ws, 'window.__counts()') == [1, 0], 'Statusblase flackert (leave > 0)'

        # Wegbewegen blendet die Blase aus.
        move(400, 60)
        time.sleep(0.9)
        strip_away = pixel_crop(window_pixels(browser.hwnd), 0, 56, 320, 56)
        assert pixel_diff(strip_before, strip_away) < 0.01, 'Statusblase verschwand nicht'
        assert cdp_eval(ws, 'window.__counts()') == [1, 1], 'mouseleave nicht genau einmal'
        print('OK: Hover-URL-Statusblase erscheint, flackert nicht und verschwindet beim Verlassen')
    finally:
        browser.close_clean()
        site.shutdown()
        site.server_close()


def main():
    assert ctypes.sizeof(INPUT) == 40, f'Unerwartete INPUT-Strukturgroesse: {ctypes.sizeof(INPUT)}'
    started_after = time.time() - 2
    logs: list[Path] = []

    class Site(BaseHTTPRequestHandler):
        def do_GET(self):
            name = self.path.split('?', 1)[0].strip('/') or 'start'
            body = (
                f'<!doctype html><html lang="de"><head><meta charset="utf-8">'
                f'<title>Testseite {name}</title></head><body><h1>Inhalt {name}</h1></body></html>'
            ).encode('utf-8')
            self.send_response(200)
            self.send_header('Content-Type', 'text/html; charset=utf-8')
            self.send_header('Content-Length', str(len(body)))
            self.send_header('Cache-Control', 'no-store')
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass

    with ExitStack() as stack:
        tmp = Path(stack.enter_context(tempfile.TemporaryDirectory(ignore_cleanup_errors=True)))
        site = stack.enter_context(ThreadingHTTPServer(('127.0.0.1', 0), Site))
        threading.Thread(target=site.serve_forever, daemon=True).start()
        stack.callback(site.shutdown)
        base = f'http://127.0.0.1:{site.server_port}'

        env = prepare_env(tmp)
        env['OXYD_PROFILE'] = 'uitest'
        profile_dir = Path(env['APPDATA']) / 'Oxyd'
        journal = profile_dir / 'uitest.session.json'
        bookmarks_file = profile_dir / 'uitest.bookmarks.json'
        history_file = profile_dir / 'uitest.history.json'

        browser: Browser | None = None
        browser2: Browser | None = None

        def close_both():
            for b in (browser2, browser):
                if b is None:
                    continue
                try:
                    b.close_clean()
                except Exception as exc:  # noqa: BLE001
                    print(f'Warnung beim Schliessen von {b.label}: {exc}', file=sys.stderr)
                    try:
                        b._taskkill_tree()
                    finally:
                        b._close_log()

        stack.callback(close_both)

        try:
            # --- Teil 1: Echtes Fenster, Tastenkürzel, Lesezeichen ---
            browser = Browser(env, 'lauf1')
            logs.append(browser.log_path)
            browser.wait_ready()
            assert len(user_tabs(browser.port)) == 1, f'Start: {tab_info(browser.port)}'

            # Strg+L -> URL tippen -> Enter navigiert zum lokalen Server.
            url_a = f'{base}/a'
            url_b = f'{base}/b'
            navigate_via_address(browser.hwnd, url_a)
            wait_until(f'Strg+L Navigation auf {url_a}', lambda: visible_url(browser.port) == url_a)
            wait_until(
                'Verlauf in History-Datei',
                lambda: history_file.exists() and url_a in history_file.read_text(encoding='utf-8'),
            )
            assert len(user_tabs(browser.port)) == 1
            print(f'OK: Strg+L + Adresse eintippen + Enter navigiert ({url_a}), Verlauf gespeichert')

            # Strg+T oeffnet neuen Tab (interne Overlays zaehlen nicht als Benutzer-Tabs).
            type_key(browser.hwnd, ord('T'), ctrl=True)
            wait_until('Strg+T oeffnet 2. Benutzer-Tab', lambda: len(user_tabs(browser.port)) == 2)
            wait_until(
                'Neuer Tab wird sichtbar aktiv',
                lambda: visible_url(browser.port) != url_a,
            )

            # Im neuen Tab per Strg+L auf url_b navigieren.
            navigate_via_address(browser.hwnd, url_b)
            wait_until(f'Neuer Tab auf {url_b}', lambda: visible_url(browser.port) == url_b)

            # Strg+Tab wechselt den sichtbaren Tab im Fenster (2x = wieder zurueck).
            type_key(browser.hwnd, VK_TAB, ctrl=True)
            wait_until('Strg+Tab wechselt auf ersten Tab', lambda: visible_url(browser.port) == url_a)
            type_key(browser.hwnd, VK_TAB, ctrl=True)
            wait_until('Strg+Tab wechselt wieder zurueck', lambda: visible_url(browser.port) == url_b)
            print('OK: Strg+T (neuer Tab, ohne Overlay-Geister-Tabs) und Strg+Tab (Wechsel im Fenster)')

            # Strg+D setzt und entfernt Lesezeichen; Stern-Button spiegelt den Zustand.
            def star_saved() -> bool | None:
                star = star_target(browser.port)
                if not star or not star.get('webSocketDebuggerUrl'):
                    return None
                value = cdp_eval(
                    star['webSocketDebuggerUrl'],
                    "document.getElementById('star').classList.contains('saved')",
                )
                return value if isinstance(value, bool) else None

            type_key(browser.hwnd, ord('D'), ctrl=True)
            wait_until(
                'Lesezeichen in Datei gespeichert',
                lambda: bookmarks_file.exists() and url_b in bookmarks_file.read_text(encoding='utf-8'),
            )
            wait_until('Stern-Button zeigt gespeichert', lambda: star_saved() is True)
            type_key(browser.hwnd, ord('D'), ctrl=True)
            wait_until(
                'Lesezeichen wieder entfernt',
                lambda: json.loads(bookmarks_file.read_text(encoding='utf-8')) == [],
            )
            wait_until('Stern-Button zeigt entfernt', lambda: star_saved() is False)
            print('OK: Strg+D setzt/entfernt Lesezeichen (Datei und Stern-Zustand im Fenster)')

            # Strg+W schliesst aktiven Tab (url_b), Strg+Shift+T oeffnet ihn wieder.
            type_key(browser.hwnd, ord('W'), ctrl=True)
            wait_until('Strg+W schliesst Tab auf 1', lambda: len(user_tabs(browser.port)) == 1)
            wait_until('Nach Strg+W ist Tab A sichtbar', lambda: visible_url(browser.port) == url_a)
            type_key(browser.hwnd, ord('T'), ctrl=True, shift=True)
            wait_until(
                'Strg+Shift+T oeffnet geschlossenen Tab wieder',
                lambda: len(user_tabs(browser.port)) == 2
                and url_b in [u for _i, u, _v in tab_info(browser.port)],
            )
            print('OK: Strg+W schliesst Tab, Strg+Shift+T stellt zuletzt geschlossenen Tab wieder her')

            # Schnelle Eingabe ohne Pause direkt nach Strg+L in EINEM Input-Batch
            # (trifft das 10-ms-Fenster von SelectAllAddress: text == initial).
            url_rapid = f'{base}/rapid'
            force_foreground(browser.hwnd)
            burst = (
                _key_events(ord('L'), ctrl=True)
                + _text_events(url_rapid)
                + [(VK_RETURN, 0, 0), (VK_RETURN, 0, KEYEVENTF_KEYUP)]
            )
            _send_events(browser.hwnd, burst)
            wait_until(
                f'Rapid-Navigation exakt auf {url_rapid}',
                lambda: visible_url(browser.port) == url_rapid,
            )
            print('OK: Eingabe ohne Pause direkt nach Strg+L verliert kein erstes Zeichen')

            # Esc in der Adressleiste: erster Esc schliesst die Vorschlaege,
            # zweiter Esc setzt die Adresse auf die aktuelle Seite zurueck und
            # gibt den Fokus an den Seiteninhalt (keine Navigation).
            type_key(browser.hwnd, ord('L'), ctrl=True)
            time.sleep(0.4)
            send_text(browser.hwnd, 'esc-ruecksetzung')
            type_key(browser.hwnd, 0x1B)
            type_key(browser.hwnd, 0x1B)
            wait_until(
                'Esc setzt Adresse zurueck und fokussiert die Seite',
                lambda: visible_url(browser.port) == url_rapid
                and active_tab_focused(browser.port) is True,
            )
            print('OK: Esc schliesst Vorschlaege, setzt die Adresse zurueck und fokussiert die Seite')

            # --- Teil 2: Sitzungswiederherstellung nach Absturz im Fenster ---
            # Gewuenschten Zustand: zwei Tabs (url_a, url_b), aktiv auf url_b.
            navigate_via_address(browser.hwnd, url_b)
            wait_until(
                'Zwei Tabs A und B offen, B aktiv',
                lambda: visible_url(browser.port) == url_b
                and {u for _i, u, _v in tab_info(browser.port)} == {url_a, url_b}
                and len(user_tabs(browser.port)) == 2,
            )

            def journal_has_both() -> bool:
                if not journal.exists():
                    return False
                try:
                    data = json.loads(journal.read_text(encoding='utf-8'))
                except json.JSONDecodeError:
                    return False
                urls = [u for _sel, window_urls in data for u in window_urls]
                return url_a in urls and url_b in urls

            wait_until('Sitzungsjournal enthaelt A und B', journal_has_both)
            browser.kill_hard()
            assert journal.exists(), 'Journal wurde trotz hartem Kill geloescht'
            saved_journal = journal.read_text(encoding='utf-8')
            assert url_a in saved_journal and url_b in saved_journal
            wait_until(
                'Keine Kindprozesse nach Absturz aktiv',
                lambda: not leftover_test_processes(BUNDLE / 'oxyd.exe', started_after),
                timeout=10,
            )
            print('OK: Hartes Killen haelt Sitzungsjournal fest und laesst keine Kindprozesse zurueck')

            # Neustart im selben Profil; Wiederherstellung nur auf explizite Aktion (Strg+Shift+T).
            browser2 = Browser(env, 'lauf2')
            logs.append(browser2.log_path)
            browser2.wait_ready()
            assert len(user_tabs(browser2.port)) == 1, (
                f'Nach Neustart nicht genau 1 frischer Start-Tab: {tab_info(browser2.port)}'
            )
            assert len(tab_info(browser2.port)) == 1
            assert visible_url(browser2.port) not in (url_a, url_b), (
                f'Sitzung wurde ohne Aktion auto-wiederhergestellt: {tab_info(browser2.port)}'
            )
            type_key(browser2.hwnd, ord('T'), ctrl=True, shift=True)
            wait_until(
                'Strg+Shift+T stellt genau die beiden Snapshot-Tabs wieder her',
                lambda: len(user_tabs(browser2.port)) == 2
                and {u for _i, u, _v in tab_info(browser2.port)} == {url_a, url_b},
                timeout=20,
            )
            wait_until('Wiederhergestellter aktiver Tab ist url_b sichtbar', lambda: visible_url(browser2.port) == url_b)
            print('OK: Strg+Shift+T nach Absturz stellt Tabs und aktiven Tab im Fenster wieder her')

            browser2.close_clean()
            assert browser2.proc.poll() is not None, 'Browser-Prozess beendete sich nicht sauber'
            wait_until('Journal nach sauberem Schliessen geloescht', lambda: not journal.exists())

            check_library(tmp / 'library', logs)
            check_status_bar(tmp / 'status', logs)

            # Keine Restprozesse dieses Testlaufs mehr aktiv.
            wait_until(
                'Keine Restprozesse nach Testende',
                lambda: not leftover_test_processes(BUNDLE / 'oxyd.exe', started_after),
                timeout=10,
            )
            print('OK: Sauberes Schliessen loescht Journal und hinterlaesst keine Restprozesse')
        except BaseException:
            for log_path in logs:
                if log_path.exists():
                    try:
                        content = log_path.read_text(encoding='utf-8', errors='replace')
                        tail = '\n'.join(content.splitlines()[-60:])
                        print(f'--- Log {log_path.name} (letzte 60 Zeilen) ---\n{tail}\n--- Ende Log ---', file=sys.stderr)
                    except OSError:
                        pass
            raise


if __name__ == '__main__':
    main()
