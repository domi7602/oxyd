"""Gemeinsame Offline-Testumgebung fuer Windows-Integrationstests (stdlib only).

Isoliert APPDATA, LOCALAPPDATA, TMP und TEMP in ein Temp-Verzeichnis und legt
Platzhalter fuer alle 9 Filterlisten an, damit der Browser nichts aus dem Netz laedt.
"""
import os
from pathlib import Path
import socket
import subprocess

ROOT = Path(__file__).resolve().parents[1]
CLI = ROOT / 'target/release/oxyd-cli.exe'
BUNDLE = Path(os.environ.get('OXYD_BUNDLE', ROOT / 'target/bundle'))

FILTER_FILES = (
    'easylist.txt',
    'easyprivacy.txt',
    'badware.txt',
    'pgl.txt',
    'ubo-filters.txt',
    'ubo-quick-fixes.txt',
    'ubo-privacy.txt',
    'ubo-unbreak.txt',
    'ubo-filters-general.txt',
)


def prepare_env(base: Path) -> dict:
    appdata = base / 'appdata'
    local = base / 'local'
    temp = base / 'temp'
    filters = local / 'Oxyd' / 'filters'
    for d in (appdata, local, temp, filters):
        d.mkdir(parents=True, exist_ok=True)
    for name in FILTER_FILES:
        (filters / name).write_text('! offline placeholder\n' * 200, encoding='utf-8')

    env = dict(os.environ)
    env['APPDATA'] = str(appdata)
    env['LOCALAPPDATA'] = str(local)
    env['TMP'] = str(temp)
    env['TEMP'] = str(temp)
    for key in (
        'OXYD_AGENT_PORT',
        'OXYD_SESSION_DIR',
        'OXYD_TOR_PORT',
        'OXYD_TOR_STATUS',
        'OXYD_TOR_NO_DOWNLOAD',
        'OXYD_TOR_TRANSPORT',
        'OXYD_TOR_BRIDGES',
        'OXYD_TOR_FIXTURE_DIR',
        'OXYD_PROFILE',
        'OXYD_HEADLESS',
        'OXYD_VIEWPORT',
        'OXYD_CONTROL_SOCKET',
        'OXYD_UPDATE_MANIFEST_URL',
        'OXYD_UPDATE_PUBLIC_KEY',
    ):
        env.pop(key, None)
    return env


def free_port() -> str:
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return str(sock.getsockname()[1])


def cli(env: dict, port: str, *args, fail: bool = False) -> tuple[str, str]:
    proc = subprocess.run(
        [str(CLI), '--port', str(port), *args],
        env=env,
        cwd=str(ROOT),
        text=True,
        encoding='utf-8',
        errors='replace',
        capture_output=True,
        timeout=60,
    )
    assert (proc.returncode != 0) == fail, (args, proc.stdout, proc.stderr)
    return proc.stdout.strip(), proc.stderr.strip()
