"""Regression für CEFs Prozess-Singleton beim zweiten Oxyd-Start.

CEF 158 öffnet ohne OnAlreadyRunningAppRelaunch ein zweites, Chrome-stiliges
Fenster. Der Test startet zwei sichtbare Instanzen mit demselben isolierten
Profil und verlangt, dass der zweite Prozess ohne neues Fenster beendet wird.
"""
from __future__ import annotations

import ctypes
from ctypes import wintypes
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

from offline_env import BUNDLE, prepare_env

user32 = ctypes.WinDLL("user32", use_last_error=True)
WNDENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
GW_OWNER = 4
WM_CLOSE = 0x0010

user32.EnumWindows.argtypes = [WNDENUMPROC, wintypes.LPARAM]
user32.EnumWindows.restype = wintypes.BOOL
user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
user32.GetWindowThreadProcessId.restype = wintypes.DWORD
user32.IsWindowVisible.argtypes = [wintypes.HWND]
user32.IsWindowVisible.restype = wintypes.BOOL
user32.GetWindow.argtypes = [wintypes.HWND, wintypes.UINT]
user32.GetWindow.restype = wintypes.HWND
user32.GetWindowTextLengthW.argtypes = [wintypes.HWND]
user32.GetWindowTextLengthW.restype = ctypes.c_int
user32.GetWindowTextW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
user32.GetWindowTextW.restype = ctypes.c_int
user32.GetClassNameW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
user32.GetClassNameW.restype = ctypes.c_int
user32.PostMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
user32.PostMessageW.restype = wintypes.BOOL


def window_info(hwnd: int) -> dict:
    pid = wintypes.DWORD()
    user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    title_buf = ctypes.create_unicode_buffer(user32.GetWindowTextLengthW(hwnd) + 1)
    user32.GetWindowTextW(hwnd, title_buf, len(title_buf))
    class_buf = ctypes.create_unicode_buffer(256)
    user32.GetClassNameW(hwnd, class_buf, len(class_buf))
    return {
        "hwnd": hwnd,
        "pid": pid.value,
        "title": title_buf.value,
        "class": class_buf.value,
    }


def visible_windows(pids: set[int]) -> dict[int, dict]:
    found: dict[int, dict] = {}

    def callback(hwnd, _param):
        info = window_info(int(hwnd))
        if info["pid"] in pids and user32.IsWindowVisible(hwnd) and not user32.GetWindow(hwnd, GW_OWNER):
            found[info["hwnd"]] = info
        return True

    user32.EnumWindows(WNDENUMPROC(callback), 0)
    return found


def wait_for(predicate, timeout: float):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(0.1)
    return None


def stop_process(proc: subprocess.Popen) -> None:
    if proc.poll() is None:
        for hwnd in visible_windows({proc.pid}):
            user32.PostMessageW(hwnd, WM_CLOSE, 0, 0)
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            subprocess.run(
                ["taskkill", "/PID", str(proc.pid), "/T", "/F"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                check=False,
            )
            proc.wait(timeout=5)


def main() -> None:
    base = Path(tempfile.mkdtemp(prefix="oxyd-relaunch-"))
    env = prepare_env(base)
    profile = base / "profile"
    profile.mkdir()
    env.update(
        USERPROFILE=str(profile),
        OXYD_PROFILE="relaunchtest",
        OXYD_NO_ADBLOCK="1",
    )
    exe = BUNDLE / "oxyd.exe"
    logs: list[object] = []
    procs: list[subprocess.Popen] = []
    success = False
    try:
        first_log = open(base / "first.log", "wb")
        logs.append(first_log)
        first = subprocess.Popen(
            [str(exe)], cwd=str(BUNDLE), env=env,
            stdout=first_log, stderr=subprocess.STDOUT,
        )
        procs.append(first)
        before = wait_for(lambda: visible_windows({first.pid}), timeout=20)
        if not before:
            raise AssertionError("Erstes Oxyd-Fenster erschien nicht")
        baseline = set(before)

        second_log = open(base / "second.log", "wb")
        logs.append(second_log)
        second = subprocess.Popen(
            [str(exe)], cwd=str(BUNDLE), env=env,
            stdout=second_log, stderr=subprocess.STDOUT,
        )
        procs.append(second)
        if wait_for(lambda: second.poll() is not None, timeout=15) is None:
            raise AssertionError("Zweiter Oxyd-Prozess beendete sich nicht")

        # Der Callback läuft im ersten Prozess. Kurz nach dem Exit des zweiten
        # Prozesses darf deshalb kein weiteres sichtbares Fenster auftauchen.
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            after = visible_windows({first.pid})
            new = {hwnd: info for hwnd, info in after.items() if hwnd not in baseline}
            if new:
                raise AssertionError(f"Zweiter Start erzeugte neue Fenster: {list(new.values())}")
            if not baseline.issubset(after):
                raise AssertionError("Das bestehende Oxyd-Fenster verschwand beim zweiten Start")
            time.sleep(0.1)

        success = True
        print("OK: Zweiter Start wird ohne Chromium-Fenster an die laufende Oxyd-Instanz abgefangen")
    finally:
        for proc in reversed(procs):
            stop_process(proc)
        for log in logs:
            log.close()
        if success:
            shutil.rmtree(base, ignore_errors=True)
        else:
            print(f"Testprotokolle: {base}")


if __name__ == "__main__":
    main()
