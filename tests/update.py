"""Offline-End-to-End-Test des signierten Auto-Update-Pfads (stdlib only)."""
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading

ROOT = Path(__file__).resolve().parents[1]
PRODUCTION_CLI = ROOT / "target/release/oxyd-cli.exe"
CLI = ROOT / "target/update-test/release/oxyd-cli.exe"
SIGNER = ROOT / "target/release/oxyd-update-sign.exe"


def run(command: list[str], *, env: dict | None = None) -> subprocess.CompletedProcess:
    return subprocess.run(
        [str(part) for part in command],
        cwd=ROOT,
        env=env,
        text=True,
        encoding="utf-8",
        errors="replace",
        capture_output=True,
        timeout=60,
    )


def main() -> None:
    assert PRODUCTION_CLI.is_file(), f"Produktions-CLI fehlt: {PRODUCTION_CLI}"
    assert SIGNER.is_file(), f"Signaturwerkzeug fehlt: {SIGNER}"
    built = run([
        "cargo",
        "build",
        "--release",
        "--locked",
        "-p",
        "oxyd-cli",
        "--features",
        "update-test",
        "--target-dir",
        ROOT / "target/update-test",
        "--bin",
        "oxyd-cli",
    ])
    assert built.returncode == 0, (built.stdout, built.stderr)
    assert CLI.is_file(), f"Update-Test-CLI fehlt: {CLI}"
    with tempfile.TemporaryDirectory(prefix="oxyd-update-") as temporary:
        work = Path(temporary)
        key = work / "test-signing.key"
        generated = run([SIGNER, "keygen", "--out", key])
        assert generated.returncode == 0, generated.stderr
        public_key = generated.stdout.strip()
        assert len(public_key) == 64
        derived = run([SIGNER, "pubkey", "--key", key])
        assert derived.returncode == 0, derived.stderr
        assert derived.stdout.strip() == public_key, "pubkey muss denselben Schlüssel ableiten"

        version = "0.3.0-beta.2"
        setup_dir = work / "domi7602/oxyd/releases/download" / f"v{version}"
        setup_dir.mkdir(parents=True)
        setup = setup_dir / f"oxyd_{version}_win64_setup.exe"
        setup.write_bytes(SIGNER.read_bytes())
        with ThreadingHTTPServer(("127.0.0.1", 0), partial(SimpleHTTPRequestHandler, directory=work)) as server:
            port = server.server_address[1]
            url = (
                f"http://127.0.0.1:{port}/domi7602/oxyd/releases/download/v{version}/"
                f"oxyd_{version}_win64_setup.exe"
            )
            manifest = work / "update.json"
            signed = run([
                SIGNER,
                "manifest",
                "--key",
                key,
                "--setup",
                setup,
                "--version",
                version,
                "--url",
                url,
                "--notes",
                "Offline-Test",
                "--out",
                manifest,
            ])
            assert signed.returncode == 0, signed.stderr
            assert (work / "update.json.sig").is_file()
            attack = run([
                SIGNER,
                "manifest",
                "--key",
                key,
                "--setup",
                setup,
                "--version",
                version,
                "--url",
                f"http://127.0.0.1:{port}@evil.example/domi7602/oxyd/releases/download/v{version}/oxyd_{version}_win64_setup.exe",
                "--out",
                work / "attack.json",
            ])
            assert attack.returncode != 0, (attack.stdout, attack.stderr)

            serving = threading.Thread(target=server.serve_forever, daemon=True)
            serving.start()
            try:
                env = dict(os.environ)
                env["LOCALAPPDATA"] = str(work / "local")
                env["OXYD_UPDATE_MANIFEST_URL"] = f"http://127.0.0.1:{port}/update.json"
                env["OXYD_UPDATE_PUBLIC_KEY"] = public_key
                checked = run([CLI, "update", "check"], env=env)
                assert checked.returncode == 0, (checked.stdout, checked.stderr)
                result = json.loads(checked.stdout)
                assert result["status"] == "available", result
                assert result["version"] == version, result
                downloaded = Path(result["package"])
                assert downloaded.is_file()
                assert downloaded.read_bytes() == setup.read_bytes()

                downloaded.write_bytes(b"corrupt signed update fixture")
                rechecked = run([CLI, "update", "check"], env=env)
                assert rechecked.returncode == 0, (rechecked.stdout, rechecked.stderr)
                assert downloaded.read_bytes() == setup.read_bytes()

                original = setup.read_bytes()
                downloaded.unlink()
                setup.write_bytes(b"X" * len(original))
                rejected = run([CLI, "update", "check"], env=env)
                assert rejected.returncode != 0, (rejected.stdout, rejected.stderr)
                assert "SHA-256" in rejected.stderr, rejected.stderr
                assert not list(downloaded.parent.glob(".oxyd-update-*.part"))
                setup.write_bytes(original)
                restored = run([CLI, "update", "check"], env=env)
                assert restored.returncode == 0, (restored.stdout, restored.stderr)

                corrupt = bytearray(setup.read_bytes())
                corrupt[0] ^= 1
                downloaded.write_bytes(corrupt)
                installed = run([CLI, "update", "install", "--version", version], env=env)
                assert installed.returncode != 0, (installed.stdout, installed.stderr)
                assert "SHA-256" in installed.stderr, installed.stderr

                recovered = run([CLI, "update", "check"], env=env)
                assert recovered.returncode == 0, (recovered.stdout, recovered.stderr)
                uninstall_marker = CLI.parent / "unins000.exe"
                uninstall_marker.write_bytes(b"offline update install fixture")
                try:
                    installed = run([CLI, "update", "install", "--version", version], env=env)
                    assert installed.returncode == 0, (installed.stdout, installed.stderr)
                    assert json.loads(installed.stdout)["status"] == "installing"
                finally:
                    uninstall_marker.unlink(missing_ok=True)
            finally:
                server.shutdown()
                serving.join(timeout=5)
    html = (ROOT / "oxyd/resources/library.html").read_text(encoding="utf-8")
    for control in ("update-check", "update-install", "update-status", "update-error"):
        assert f'id="{control}"' in html, f"Update-Control fehlt: {control}"
    assert (ROOT / "oxyd/src/shared/chrome/update_dialog.rs").is_file()
    print("OK: signiertes Update-Manifest, Download und Paketprüfung offline")


if __name__ == "__main__":
    main()
