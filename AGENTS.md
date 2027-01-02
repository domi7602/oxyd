# Projektanweisungen (Windows x64)

Oxyd ist **Windows-only** (Windows x64, Rust + CEF 158). Auf Windows werden
keine Linux-/Unix-Befehle oder -Tools (`bash`, `sh`, `sudo`, `install`, `cmp`,
`sha256sum`, `LD_LIBRARY_PATH`, WSL, `--ozone-platform=x11`) ausgeführt.
Shell ist **PowerShell 7 (`pwsh`)**.

## Bauen

Voraussetzungen: Rust (MSVC-Toolchain), Visual Studio Build Tools mit MSVC,
CMake und Ninja. `scripts\build-win.ps1` findet CMake/Ninja über `vswhere` und
lädt CEF (exakte Version aus `oxyd/Cargo.toml`, SHA-1- und Größenprüfung gegen
den Spotify-Buildindex) nach `.cef\`, falls noch nicht vorhanden.

Einfacher Release-Build ohne Bundle (baut `oxyd.dll` und `oxyd-cli.exe`):

```powershell
cargo build --release -p oxyd
cargo build --release -p oxyd-cli
```

Wichtig: Im Bundle ist `oxyd.exe` **CEFs `bootstrap.exe`** (aus `.cef` kopiert),
und unser Rust-Clientcode steckt in **`oxyd.dll`** (`[lib]` mit `cdylib`). Es gibt
kein `src/main.rs` und kein `oxyd_helper.exe` mehr.

Komplett (CEF, Release-Build, Bundle nach `target\bundle\`, SHA-256-Prüfung von
`oxyd.exe`, `oxyd.dll` und `oxyd-cli.exe` und optionaler Headless-Smoke-Test auf
freiem CDP-Port):

```powershell
.\scripts\build-win.ps1 -SmokeTest
```

Nach dem Bauen oder Kopieren nach `target\bundle\` prüfen (`build-win.ps1`
macht das per SHA-256 selbst):
- `oxyd.dll` in `target\release` == `target\bundle\oxyd.dll`
- `oxyd-cli.exe` in `target\release` == `target\bundle\oxyd-cli.exe`
- `.cef\...\bootstrap.exe` == `target\bundle\oxyd.exe`

## Tests und Clippy unter Windows

Für `cargo test` und `cargo clippy` (Debug-Build) muss `CEF_PATH` gesetzt sein
und `libcef.dll` sowie CMake/Ninja im `PATH` liegen. Außerdem
`CARGO_INCREMENTAL=0` setzen (vermeidet sporadische `rustc`-Abstürze im
inkrementellen Dep-Graph unter Windows):

```powershell
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
$env:Path = "$vsPath\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin;$vsPath\Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja;$env:Path"
$env:CEF_PATH = "$PWD\.cef"
$cefDll = Get-ChildItem $env:CEF_PATH -Recurse -Filter libcef.dll | Select-Object -First 1
$env:Path = "$($cefDll.DirectoryName);$PWD\target\debug;$env:Path"
$env:CARGO_INCREMENTAL = "0"
$env:RUST_MIN_STACK = "33554432"

cargo test -p oxyd --lib
cargo test -p oxyd --test engine
cargo test -p oxyd-cli
cargo clippy -p oxyd --all-targets -- -D warnings
cargo clippy -p oxyd-cli --all-targets -- -D warnings
```

Offline-End-to-End- und Vertragstests (nach `.\scripts\build-win.ps1`, nur lokale
HTTP-Server bzw. Temp-Fixtures, keine externen Netzwerkzugriffe):

```powershell
$env:PYTHONIOENCODING = "utf-8"
python tests/cef_version.py
python tests/release_assets.py
python tests/research.py --runs 5
python tests/extract.py
python tests/security.py
python tests/sessions.py
python tests/import.py
python tests/update.py
python tests/tor_offline.py
python tests/desktop.py
python tests/relaunch.py
python tests/dialogs.py
python tests/layout.py
```

`tests/cef_version.py` und `tests/release_assets.py` laufen ebenfalls in
`ci.yml` (zusammen mit den zehn Browser-/Update-Suiten von `research.py` bis
`dialogs.py` = zwölf CI-Python-Tests). `tests/import.py` prüft den Cookie-Import
per CDP (Persistenz über Sitzungen, laufende Sitzung, Profilwechsel-Schutz)
und den Brave-Import (Lesezeichen-Ordner, Verlaufsfilter, Dedup, dry-run)
offline mit lokalem HTTP-Server und Brave-Fixture-Profil. `tests/update.py`
erzeugt und signiert ein Update-Fixture mit separatem Ed25519-Testschlüssel und
prüft Download, Paket-Hash und Manipulationsschutz komplett über Loopback.
Dafür baut der Test getrennt `target/update-test/release/oxyd-cli.exe` mit
`--features update-test`; normale Builds ignorieren die beiden Test-Overrides
`OXYD_UPDATE_MANIFEST_URL` und `OXYD_UPDATE_PUBLIC_KEY` vollständig.
`tests/layout.py`
prüft 100/125/150-%-Skalierung, Größenwechsel und Fokus im sichtbaren
Testfenster **ohne** `SendInput` (nur `SetWindowPos` und Browser-lokales CDP)
und ist aktuell nicht in `ci.yml` eingebunden.

Live-Test für den Tor-Modus (**Opt-in, mit externem Tor-/Internet-Zugriff, NICHT
Teil der Offline-Suite**):

```powershell
$env:PYTHONIOENCODING = "utf-8"
python tests/tor_live.py                                            # Standard direct (2 Phasen)
python tests/tor_live.py --transport obfs4,snowflake,meek,webtunnel  # Brueckenmodi live
```

Bei `--tor` lädt `tor::ensure_runtime` fehlendes `tor.exe` automatisch als
SHA-256-geprüftes offizielles Tor Expert Bundle in den Runtime-Ordner
(`OXYD_TOR_RUNTIME` bzw. `%LOCALAPPDATA%\Oxyd\runtime`) nach – offline Tests
sollen `--tor` nicht ohne gesetztes `OXYD_TOR_NO_DOWNLOAD=1` starten.
`tests/tor_offline.py` setzt deshalb die lokale Rust-Fixture-Binary
`oxyd-tor-fixture` (gebaut via `cargo build --release -p oxyd-cli`, liegt in
`target\release`, wird nicht ins Bundle kopiert) als `tor.exe` in eine isolierte
`OXYD_TOR_RUNTIME` und testet SOCKS5-/Proxy-DNS/Loopback-Schutz und Fail-closed
komplett ohne externes Netz. Der
Supervisor (`supervise()` -> `start_tor`) läuft im übergeordneten Prozess und
belegt nach dem Tod von `tor.exe` den alten SOCKS-Port selbst bis zum Sitzungsende
(`hold_guard_until_stopped`, gestoppt über das Flag in `Session::drop` –
Port-Rebinding-Schutz). Dieses Feld und sein `Drop`-Verhalten nicht entfernen.

`tests/desktop.py` startet das echte sichtbare Desktopfenster (nicht headless)
und sendet Win32-`SendInput`-Tastatureingaben (`Strg+L/T/Tab/W/D`, `Strg+Shift+T`).
Der Test prüft vor jedem `SendInput`-Batch das Vordergrundfenster (fail-closed),
aber Prüfung und `SendInput` sind unter Win32 nicht atomar: Deshalb auf lokalen
Arbeitsrechnern **niemals parallel an Maus/Tastatur arbeiten**, sondern den Test
in Ruhe durchlaufen lassen. Er schließt seine Prozesse auch im Fehlerfall
herunter, prüft auf Restprozesse und gibt bei Fehlschlagen die Browser-Logs aus.
Interne UI-Overlays werden über direkte CDP-WebSockets geprüft (`oxyd-cli --page`
blendet Overlays bewusst aus).

`tests/dialogs.py` öffnet ebenfalls ein echtes sichtbares Fenster (plus später
eine Headless-Sitzung) und prüft native Win32-Dialoge, Berechtigungen, Downloads,
PDF-Export (`Strg+P` per fail-closed `SendInput` und `window.print()`-Shim) und
`beforeunload` komplett offline. Es isoliert `USERPROFILE` in ein Temp-Verzeichnis
(Downloads und PDFs landen nicht im echten Benutzerprofil), löst keine echten
Druckaufträge aus (nur PDF) und klickt im Kamera-Test immer auf „Nein“.
Niemals parallel zu `tests/desktop.py` oder eigener Maus-/Tastaturarbeit laufen
lassen.

## Sicherheit und Laufzeit beachten

- Die CEF-Renderer-Sandbox ist unter Windows **aktiv**: `bootstrap.exe` (als
  `oxyd.exe`) erzeugt `sandbox_info` und ruft `RunWinMain` in `oxyd.dll` auf;
  `shared::run_main` reicht `sandbox_info` an `execute_process` und `initialize`
  weiter und setzt `no_sandbox` nur dann auf `1`, wenn `sandbox_info` null ist.
  - `CefExecuteProcess` muss VOR `as_cmd_line()` laufen (sonst Crash in
    `command_line_create`), aber NACH `load_cef()`/`api_hash` (sonst
    `CefApp_... invalid version -1`).
  - `browser_subprocess_path` niemals setzen (auf Windows mit Sandbox unzulässig).
  - `tests/security.py` erzwingt auf Windows, dass kein Prozess `--no-sandbox`
    hat und Renderer auf Integritätsstufe Untrusted/Low laufen.
  - CEFs `bootstrap.exe` setzt vor `RunWinMain` das Arbeitsverzeichnis auf den
    Programmordner. Deshalb löst `positional_url` lokale Dateien nur mit
    absolutem Pfad auf (kein Auflösen relativer Pfade im Bundle-Verzeichnis).
- CDP läuft unter Windows auf Loopback-TCP `127.0.0.1:<port>` und nur, wenn ein
  Agent-Port gesetzt ist. `oxyd-cli up` startet immer headless (OSR) auf einem
  eigenen `--port` (Default 9222); CLI-Daemon-Daten liegen unter
  `%LOCALAPPDATA%\Oxyd\cache` (bzw. `…\instances\<port>`).
- `oxyd-cli` startet den Browser per `CreateProcessW` mit
  `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` (nur STDIO-Handles). Das nicht entfernen,
  sonst erbt der Browser PowerShell-Pipes und CLI-Aufrufe in Pipelines hängen.

## Git und Dateien

- Keine `git commit`/`git push`-Aktionen ohne ausdrücklichen Wunsch von Dominik.
- Python-Dateien explizit mit `encoding="utf-8"` lesen/schreiben; Python-Tests
  nutzen UTF-8 beim Lesen der CLI-Ausgabe.
- Bestehende Zeilenenden und Projektstruktur beibehalten.
