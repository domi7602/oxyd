"""Offline-Regressionen für Windows-Installer und Release-Artefakte."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(relative: str) -> str:
    return (ROOT / relative).read_text(encoding="utf-8")


def main() -> None:
    build = read("scripts/build-win.ps1")
    assert "cefsimple.ico" in build and "target\\bundle\\oxyd.ico" in build, (
        "Build muss das bestätigte externe ICO mit SHA-256-Prüfung ins Bundle kopieren"
    )
    assert "Where-Object { $_.Name -ne 'oxyd.ico' }" in build, (
        "Build muss alte Bundle-Dateien entfernen und das gesperrte ICO schützen"
    )
    assert "$existingHash -eq $srcHash" in build, (
        "Ein unverändertes ICO darf bei Explorer-Sperre nicht überschrieben werden"
    )

    inno = read("scripts/install-inno-setup.ps1")
    assert "6.7.4" in inno and "A549929319F9120716677C685535CA4671E4B937B5FDC87E2585F32D8EB30E8C" in inno

    installer = read("scripts/oxyd.iss")
    assert 'UninstallDisplayIcon={app}\\oxyd.ico' in installer
    assert 'IconFilename: "{app}\\oxyd.ico"' in installer
    assert 'UninstallDisplayIcon={app}\\oxyd.exe' not in installer
    assert 'DefaultDirName={localappdata}\\Programs\\Oxyd' in installer
    assert 'UsePreviousAppDir=yes' in installer
    assert 'DisableDirPage=auto' in installer
    assert 'UsePreviousTasks=yes' in installer
    assert 'PrivilegesRequiredOverridesAllowed' not in installer
    assert 'SetupIconFile={#StageDir}\\oxyd.ico' in installer
    assert 'notimestamp' in installer
    assert 'Flags: checkedonce' in installer
    assert 'WorkingDir: "{app}"' in installer
    assert 'CloseApplicationsFilter=oxyd.exe,oxyd-cli.exe,bootstrap.exe,bootstrapc.exe,oxyd_helper.exe' in installer
    assert "#ifndef AppName" in installer and '#define AppName "Oxyd"' in installer
    assert 'AppVerName={#AppName} {#AppVersion}' in installer, (
        "AppVerName muss AppName verwenden, damit der isolierte Test keine echten Oxyd-Deinstallationseinträge erzeugt"
    )
    assert '#ifndef AppId' in installer and '#define AppId "{{8D6B4A2F-5E19-4C7A-9F31-7A2E9C4D1B80}"' in installer
    assert '8D6B4A2F-5E19-4C7A-9F31-7A2E9C4D1B80}}' not in installer, (
        "Inno Setup entescapet '}}' nicht; AppId muss mit einem einzelnen '}' enden"
    )
    assert 'Name: "startmenuicons"' in installer
    assert "[InstallDelete]" in installer
    for obsolete in ("bootstrap.exe", "bootstrapc.exe", "oxyd_helper.exe"):
        assert f'Name: "{{app}}\\{obsolete}"' in installer, f"Altdatei fehlt: {obsolete}"

    assert (ROOT / "scripts/build-installer.ps1").is_file()
    assert (ROOT / "scripts/test-installer.ps1").is_file()
    builder = read("scripts/build-installer.ps1")
    assert "0.0.0-legacy" in builder and "/DAppName=Oxyd Installer Test" in builder and "/DAppId=$testAppId" in builder
    assert "'{{2F4D6A8C-9B1E-4C7A-8D2F-6A3C5B7D9E10}'" in builder
    assert "2F4D6A8C-9B1E-4C7A-8D2F-6A3C5B7D9E10}}" not in builder, (
        "Inno Setup entescapet '}}' nicht; testAppId muss mit einem einzelnen '}' enden"
    )
    tester = read("scripts/test-installer.ps1")
    assert "/TASKS=!startmenuicons,!desktopicon" in tester
    assert "Oxyd Installer Test" in tester and "LegacyInstaller" in tester and "ExpectedVersion" in tester
    assert "$leaf -notlike 'oxyd-installer-*'" in tester
    assert "oxyd-cli.exe" in tester
    for workflow in ("ci.yml", "release.yml"):
        content = read(f".github/workflows/{workflow}")
        assert "build-installer.ps1" in content, f"{workflow} baut den Installer nicht zentral"
        assert "-Test" in content, f"{workflow} testet den Installer nicht isoliert"
        assert "install-inno-setup.ps1" in content, f"{workflow} pinnt Inno Setup nicht"
        assert "choco install innosetup" not in content, f"{workflow} installiert Inno Setup ungepinnt"

    release = read(".github/workflows/release.yml")
    assert "'oxyd.ico'" in release, "Release-Stage prüft das externe Icon nicht"
    print("OK: Installer-Icon, Altdateien, Upgrade-/Deinstallationstest und Release-Stage")


if __name__ == "__main__":
    main()
