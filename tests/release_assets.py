"""Offline-Regressionen für Windows-Installer und Release-Artefakte."""
from pathlib import Path
import re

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
    assert "oxyd-update-sign" in release, "Release signiert das Update-Manifest nicht"
    assert "OXYD_UPDATE_SIGNING_KEY" in release, "Release nutzt kein Signatur-Secret"
    assert "update.json.sig" in release, "Detached-Update-Signatur fehlt im Release"
    assert "gh release upload updates" in release, "Signierter Update-Kanal wird nicht aktualisiert"
    assert "gh release edit updates --latest=false" in release, (
        "Ein bereits vorhandener Update-Kanal muss aus der Latest-Auswahl entfernt werden"
    )
    update_create = next(
        (line.strip() for line in release.splitlines() if line.strip().startswith("gh release create updates ")),
        "",
    )
    assert "--latest=false" in update_create, "Ein neuer Update-Kanal darf nie Latest werden"
    versioned_view = "gh release view $tag --json assets"
    assert versioned_view in release, "Release-Wiederholung erkennt kein vorhandenes versioniertes Release"
    assert release.index(versioned_view) < release.index("gh release create @releaseArgs"), (
        "Das versionierte Release muss vor dem Create-Versuch geprüft werden"
    )
    assert "$existingRelease.assets" in release and "$assetName" in release and "$_.size -gt 0" in release, (
        "Bei Wiederholung müssen alle benötigten Remote-Assets mit Größe geprüft werden"
    )
    assert "gh release upload $tag" not in release, (
        "Ein vorhandenes versioniertes Release darf bei Wiederholung nicht verändert werden"
    )
    assert "concurrency: release-v${{ needs.version.outputs.value }}" not in release, (
        "Versionierte Parallelität erlaubt ein Überschreiben neuer Update-Manifeste durch ältere"
    )
    assert "group: oxyd-release-publish" in release and "cancel-in-progress: false" in release, (
        "Alle Update-Veröffentlichungen müssen global geordnet und ohne Abbruch laufen"
    )
    assert "gh release download updates --pattern update.json" in release, (
        "Der bisherige Update-Zeiger muss für den Monotonie-Vergleich gelesen werden"
    )
    assert "$hasUpdateManifest" in release and release.index("gh release download updates") > release.index("$hasUpdateManifest"), (
        "Ein neu angelegter Kanal ohne update.json muss beim Retry hochgeladen werden können"
    )
    assert "gh release view updates --json assets" in release, (
        "Vor dem Download muss geprüft werden, ob der Kanal bereits ein Manifest besitzt"
    )
    semver_guard = "$candidateVersion -lt $currentVersion"
    assert "[System.Management.Automation.SemanticVersion]" in release and semver_guard in release, (
        "Update-Manifeste brauchen einen echten SemVer-Vergleich statt Stringvergleich"
    )
    assert release.index(semver_guard) < release.index("gh release upload updates"), (
        "Der SemVer-Schutz muss vor dem Clobber-Upload greifen"
    )
    guard_to_upload = release.split(semver_guard, 1)[1].split("gh release upload updates", 1)[0]
    assert "exit 0" in guard_to_upload, "Ein älteres Manifest muss ohne Upload erfolgreich übersprungen werden"
    assert "$candidateVersion -le $currentVersion" not in release, (
        "Eine Wiederholung derselben Version muss weiterhin erlaubt sein"
    )
    ci = read(".github/workflows/ci.yml")
    assert "python tests/update.py" in ci, "Offline-Update-Test fehlt in der CI"
    update_test_build = "cargo build --release --locked -p oxyd-cli --features update-test --target-dir target/update-test"
    assert update_test_build in ci, "CI baut kein separates Update-Test-CLI mit aktiviertem Test-Feature"
    assert ci.index(update_test_build) < ci.index("python tests/update.py"), (
        "Das Update-Test-CLI muss vor tests/update.py gebaut werden"
    )
    for workflow_name, content in (
        ("ci.yml", ci),
        ("release.yml", release),
    ):
        for line in content.splitlines():
            stripped = line.strip()
            if not stripped.startswith("- uses:") and not stripped.startswith("uses:"):
                continue
            ref = stripped.split("uses:", 1)[1].strip().split()[0]
            if ref.startswith("./"):
                continue
            assert re.fullmatch(r"[^@\s]+@[0-9a-f]{40}", ref), (
                f"{workflow_name}: Action muss auf einen Commit-SHA gepinnt sein: {ref}"
            )

    build_marker = "name: Update-Signaturwerkzeug bauen"
    sign_marker = "name: Signiertes Update-Manifest erzeugen"
    assert build_marker in release and sign_marker in release, (
        "Signaturwerkzeug-Build und Signatur müssen getrennte Steps sein"
    )
    assert release.index(build_marker) < release.index(sign_marker)
    build_step = release.split(build_marker, 1)[1].split(sign_marker, 1)[0]
    sign_step = release.split(sign_marker, 1)[1].split("- uses:", 1)[0]
    assert "cargo build" in build_step and "OXYD_UPDATE_SIGNING_KEY" not in build_step, (
        "Der Rust-Build darf das Signatur-Secret nicht sehen"
    )
    assert "OXYD_UPDATE_SIGNING_KEY" in sign_step and "cargo build" not in sign_step, (
        "Das Secret darf nur der fertige Signier-Step erhalten"
    )
    windows_job = release.split("  windows:", 1)[1].split("  publish:", 1)[0]
    assert 'CARGO_INCREMENTAL: "0"' in windows_job and 'RUST_MIN_STACK: "33554432"' in windows_job, (
        "Release-Build braucht die dokumentierten Windows-Rust-Einstellungen"
    )
    assert ".digest" in release and "sha256:$($localHash)" in release, (
        "Ein vorhandenes versioniertes Release muss per Asset-Digest geprüft werden"
    )
    assert "$existingManifestHash" in release and "$candidateManifestHash" in release, (
        "Gleiche Version darf nur mit byteidentischem Manifest erneut veröffentlicht werden"
    )
    assert "$hasUpdateSignature" in release and "$candidateSignatureHash" in release and "$signatureMatches" in release, (
        "Auch eine vorhandene update.json.sig muss per SHA-256-Digest geprüft werden"
    )
    signature_upload = next(
        (line.strip() for line in release.splitlines() if "gh release upload updates 'dist/update.json.sig'" in line),
        "",
    )
    assert "--clobber" in signature_upload, "Eine fehlende oder falsche Signatur muss ersetzbar sein"
    signing_step = release.split("name: Signiertes Update-Manifest erzeugen", 1)[1]
    assert "oxyd-update-sign.exe pubkey --key $keyFile" in signing_step, (
        "Release muss den öffentlichen Schlüssel aus dem Secret ableiten"
    )
    assert "$embeddedPublicKey" in signing_step and "$derivedPublicKey" in signing_step, (
        "Release muss den abgeleiteten mit dem eingebetteten Public Key vergleichen"
    )
    assert "'^0{64}$'" in signing_step, "Platzhalter-Public-Key muss den Release abbrechen"
    print("OK: Installer-Icon, Altdateien, Upgrade-/Deinstallationstest und Release-Stage")


if __name__ == "__main__":
    main()
