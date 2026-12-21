#!/usr/bin/env python3
"""Per-user Oxyd runtime updates. No root, no changes to running browsers."""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import zipfile
import tempfile
from urllib.request import urlopen

ROOT = Path(__file__).resolve().parents[1]
BUNDLE = ROOT / 'target/bundle'
RUNTIME = Path.home() / '.local/share/oxyd/runtime'
CDN = 'https://cef-builds.spotifycdn.com/'
PACKAGES = {
    'tor': ('usr/bin/tor', 'tor'),
    'snowflake-client': ('usr/bin/snowflake-client', 'snowflake-client'),
    'libevent-2.1-7t64': ('usr/lib/x86_64-linux-gnu/libevent-2.1.so.7', 'libevent-2.1.so.7'),
}


def run(*args, **kwargs):
    return subprocess.check_output(args, text=True, **kwargs).strip()


def update_tor(apply):
    manifest = RUNTIME / 'packages.json'
    old = json.loads(manifest.read_text()) if manifest.exists() else {}
    versions = {}
    for pkg in PACKAGES:
        policy = run('apt-cache', 'policy', pkg, env=dict(os.environ, LC_ALL='C'))
        version = re.search(r'Candidate: (\S+)', policy)[1]
        if version == '(none)':
            raise RuntimeError(f'{pkg}: no Ubuntu candidate')
        if pkg in old and subprocess.call(['dpkg', '--compare-versions', version, 'lt', old[pkg]]) == 0:
            raise RuntimeError(f'{pkg}: refusing downgrade')
        versions[pkg] = version
    print('Ubuntu:', versions)
    if not apply or (old == versions and all((RUNTIME / name).is_file()
                                             for _, name in PACKAGES.values())):
        return
    with tempfile.TemporaryDirectory(dir=RUNTIME) as tmp:
        stage = Path(tmp)
        files = []
        for pkg, (src, dest) in PACKAGES.items():
            package = f'{pkg}={versions[pkg]}'
            work = stage / 'packages' / pkg
            work.mkdir(parents=True)
            run('apt-get', 'download', package, cwd=work)
            archive, = work.glob('*.deb')
            digest = re.search(r'^SHA256: (\w+)$', run('apt-cache', 'show', package), re.M)[1]
            if hashlib.sha256(archive.read_bytes()).hexdigest() != digest:
                raise RuntimeError(f'{pkg}: SHA256 mismatch')
            run('dpkg-deb', '-x', archive, work)
            for source, name in [(src, dest), (f'usr/share/doc/{pkg}/copyright',
                                               pkg.split('-')[0] + '-copyright')]:
                shutil.copy(work / source, stage / name)
                files.append(name)
        run(stage / 'tor', '--version', env=dict(os.environ, LD_LIBRARY_PATH=tmp))
        (stage / manifest.name).write_text(json.dumps(versions))
        for name in files + [manifest.name]:
            (stage / name).replace(RUNTIME / name)


def version(name):
    match = re.fullmatch(r'cef_binary_(\d+\.\d+\.\d+)\+g[0-9a-f]+\+chromium-(\d+(?:\.\d+){3})_linux64_minimal\.tar\.(?:bz2|xz)', name)
    if not match:
        raise ValueError(name)
    return tuple(map(int, (match[2] + '.' + match[1]).split('.')))


def update_cef(apply):
    active = BUNDLE / 'cef-current'
    base = version(json.loads((BUNDLE / 'archive.json').read_text())['name'])
    current = base
    if active.is_dir():
        current = max(base, version(json.loads((active / 'archive.json').read_text())['name']))
    with urlopen(CDN + 'index.json', timeout=30) as response:
        releases = json.load(response)['linux64']['versions']
    candidates = [(version(f['name']), f) for v in releases if v['channel'] == 'stable'
                  and v['cef_version'].startswith(f'{base[0]}.')
                  for f in v['files'] if f['type'] == 'minimal']
    latest, info = max(candidates, key=lambda pair: pair[0])
    print('CEF:', current, 'stable:', latest)
    if not apply or latest < current or (latest == current and (current == base or
            (active / 'oxyd.exe').samefile(BUNDLE / 'oxyd.exe'))):
        return
    with tempfile.TemporaryDirectory(dir=BUNDLE) as tmp:
        work = Path(tmp)
        archive = work / info['name']
        run('curl', '--fail', '--silent', '--show-error', '--proto', '=https',
            '--proto-redir', '=https', '--max-time', '900', '-o', archive, CDN + archive.name)
        with archive.open('rb') as src:
            if archive.stat().st_size != info['size'] or hashlib.file_digest(src, 'sha1').hexdigest() != info['sha1']:
                raise RuntimeError('CEF archive mismatch')
        stage = work / 'bundle'
        stage.mkdir()
        with tarfile.open(archive) as tar:
            for member in tar:
                parts = Path(member.name).parts
                if len(parts) < 3 or parts[1] not in ('Release', 'Resources') or not member.isfile():
                    continue
                if parts[-1] in ('chrome-sandbox', 'oxyd.exe'):
                    continue
                member.name = str(Path(*parts[2:]))
                tar.extract(member, stage, filter='data')
        # Never replace the privileged sandbox helper. Reject incompatible upgrades.
        (stage / 'chrome-sandbox').symlink_to(BUNDLE / 'chrome-sandbox')
        (stage / 'oxyd.exe').hardlink_to(BUNDLE / 'oxyd.exe')
        (stage / 'archive.json').write_text(json.dumps(info))
        run('python3', ROOT / 'tests/sessions.py', cwd=ROOT, timeout=150,
            env=dict(os.environ, OXYD_BUNDLE=str(stage)))
        run('bash', ROOT / 'tests/desktop.sh', cwd=ROOT, timeout=100,
            env=dict(os.environ, OXYD_BUNDLE=str(stage)))
        dest = BUNDLE / f'cef-{info["sha1"]}-{(stage / "oxyd.exe").stat().st_ino}'
        stage.rename(dest)
        link = work / 'current'
        link.symlink_to(dest)
        link.replace(active)


FILTERS = Path.home() / '.local/share/oxyd/filters'
FILTER_SOURCES = {
    'easylist.txt': 'https://easylist.to/easylist/easylist.txt',
    'easyprivacy.txt': 'https://easylist.to/easylist/easyprivacy.txt',
    'badware.txt': 'https://ublockorigin.github.io/uAssets/filters/badware.txt',
    'pgl.txt': 'https://pgl.yoyo.org/adservers/serverlist.php?hostformat=adblockplus&showintro=0&mimetype=plaintext',
    'ubo-filters.txt': 'https://ublockorigin.github.io/uAssets/filters/filters.txt',
    'ubo-quick-fixes.txt': 'https://ublockorigin.github.io/uAssets/filters/quick-fixes.txt',
    'ubo-privacy.txt': 'https://ublockorigin.github.io/uAssets/filters/privacy.txt',
    'ubo-unbreak.txt': 'https://ublockorigin.github.io/uAssets/filters/unbreak.txt',
    'ubo-filters-general.txt': 'https://ublockorigin.github.io/uAssets/filters/filters-general.txt',
}


def valid_filter(path):
    try:
        if path.stat().st_size <= 1024:
            return False
        with path.open(encoding='utf-8') as text:
            return any(line.strip() for line in text)
    except (OSError, UnicodeError):
        return False


def update_filters(apply):
    """Keep the native blocker's lists fresh. The running browser keeps the
    rules it started with; the next start picks up the new files."""
    FILTERS.mkdir(parents=True, exist_ok=True)
    for name, url in FILTER_SOURCES.items():
        target = FILTERS / name
        size = target.stat().st_size if target.exists() else 0
        if not apply:
            print(f'Filter {name}: {size} Bytes')
            continue
        # Same per-list lock and unique temporary name as the browser.
        with (FILTERS / f'.{name}.lock').open('w') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            temp = FILTERS / f'.{name}.{os.getpid()}.download'
            try:
                run('curl', '--fail', '--silent', '--show-error', '--location',
                    '--proto', '=https', '--proto-redir', '=https',
                    '--max-time', '120', '--output', temp, url)
                if not valid_filter(temp):
                    raise RuntimeError(f'{name}: Liste ungültig oder zu klein')
                temp.replace(target)
            finally:
                temp.unlink(missing_ok=True)
        print(f'Filter {name}: {target.stat().st_size} Bytes')


if __name__ == '__main__':
    args = argparse.ArgumentParser()
    args.add_argument('--apply', action='store_true')
    options = args.parse_args()
    RUNTIME.mkdir(parents=True, exist_ok=True)
    with (RUNTIME / 'updates.lock').open('w') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        update_tor(options.apply)
        update_cef(options.apply)
        update_filters(options.apply)