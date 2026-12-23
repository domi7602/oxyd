"""Offline: Ein falsches CEF im Cache darf nicht einmal ins Bundle kopiert werden."""
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]


def main():
    manifest = ROOT / 'oxyd/Cargo.toml'
    version = tomllib.loads(manifest.read_text(encoding='utf-8'))['dependencies']['cef']['version']
    cef = version.split('+')[1]
    with tempfile.TemporaryDirectory() as tmp:
        repo = Path(tmp)
        (repo / 'scripts').mkdir()
        (repo / 'oxyd').mkdir()
        shutil.copy(ROOT / 'scripts/build-win.ps1', repo / 'scripts')
        shutil.copy(manifest, repo / 'oxyd')
        shutil.copy(ROOT / 'Cargo.lock', repo)
        cache = repo / '.cef' / cef / 'cef_windows_x86_64'
        cache.mkdir(parents=True)
        # Real Windows version resource, wrong product. Never load the DLL.
        shutil.copyfile(Path(os.environ['SystemRoot']) / 'System32/kernel32.dll', cache / 'libcef.dll')

        def rejected(reason, *flags):
            result = subprocess.run(
                ['pwsh', '-NoProfile', '-NonInteractive', '-File', 'scripts/build-win.ps1',
                 '-SkipCefDownload', *flags], cwd=repo, capture_output=True,
                encoding='utf-8', errors='replace', timeout=60,
            )
            output = result.stdout + result.stderr
            assert result.returncode != 0 and reason in output, output
            assert not (repo / 'target/bundle/libcef.dll').exists(), output

        rejected('CEF-Version in ', '-SkipBuild')
        rejected('CEF-Version in ')
        (cache / 'libcef.dll').unlink()
        rejected(f'CEF-Version {cef} fehlt')
        cache.rmdir()
        pending = repo / '.cef' / f'{cef}.pending'
        # Simulate extraction and the build index without Cargo or network access.
        cold = r'''
        function cargo {
            if (-not (Test-Path "$cefRoot/$cefVer.pending")) { throw 'Missing pending marker' }
            New-Item -ItemType Directory -Force $cefReleaseDir | Out-Null
            Set-Content -LiteralPath $lib -Value 'fixture'
            Set-Content -LiteralPath "$cefReleaseDir/archive.json" -Value '{"name":"test.zip"}'
            Set-Content -LiteralPath "$cefRoot/$cefVer/test.zip" -Value 'abc' -NoNewline
            $global:LASTEXITCODE = 0
        }
        function Get-Item($LiteralPath) {
            if ($LiteralPath -like '*libcef.dll') { return @{VersionInfo=@{ProductVersion=$cefVer}} }
            Microsoft.PowerShell.Management\Get-Item -LiteralPath $LiteralPath
        }
        function Invoke-RestMethod {
            $file = @{type='minimal'; name='test.zip'; size=3; sha1=$env:TEST_SHA1}
            return @{windows64=@{versions=@(@{cef_version="$cefVer+test"; files=@($file)})}}
        }
        & ./scripts/build-win.ps1
        '''
        def cold_run(sha1, reason):
            result = subprocess.run(
                ['pwsh', '-NoProfile', '-NonInteractive', '-Command', cold], cwd=repo,
                env=dict(os.environ, TEST_SHA1=sha1), capture_output=True,
                encoding='utf-8', errors='replace', timeout=60,
            )
            output = result.stdout + result.stderr
            assert result.returncode != 0 and reason in output, output

        cold_run('bad', 'SHA-1 des CEF-Archivs')
        rejected(pending.name, '-SkipBuild')
        rejected(pending.name)
        assert pending.is_file()
        cache.parent.rename(repo / 'failed-cache')
        pending.unlink()
        # SHA-1 of abc: verification passes, bundling stops at the absent bootstrap.
        cold_run('a9993e364706816aba3e25717850c26c9cd0d89d', 'bootstrap.exe nicht im CEF-Archiv')
        assert not pending.exists()
        (repo / 'target/bundle/libcef.dll').unlink()
        lock = repo / 'Cargo.lock'
        original = lock.read_text(encoding='utf-8')
        for name in ('cef', 'cef-dll-sys'):
            entry = f'name = "{name}"\nversion = "{version.lstrip("=")}"'
            assert entry in original
            lock.write_text(original.replace(entry, entry.replace('+' + cef, '+0.0.0')), encoding='utf-8')
            rejected(f'Cargo.lock muss {name} ')
    print('OK: falsche DLL, fehlender Cache und abweichende CEF-Bindings abgewiesen')


if __name__ == '__main__':
    main()
