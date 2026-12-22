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

Einfacher Release-Build ohne Bundle:

```powershell
cargo build --release -p oxyd
cargo build --release -p oxyd-cli
```

Komplett (CEF, Release-Build, Bundle nach `target\bundle\`, SHA-256-Prüfung der
drei EXE-Dateien und optionaler Headless-Smoke-Test auf freiem CDP-Port):

```powershell
.\scripts\build-win.ps1 -SmokeTest
```

Nach dem Bauen oder Kopieren nach `target\bundle\` sicherstellen, dass
`oxyd.exe`, `oxyd_helper.exe` und `oxyd-cli.exe` in `target\release\` und
`target\bundle\` per `Get-FileHash -Algorithm SHA256` übereinstimmen (das macht
`build-win.ps1` selbst).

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

cargo test -p oxyd --bin oxyd
cargo test -p oxyd --test engine
cargo test -p oxyd-cli
cargo clippy -p oxyd --all-targets -- -D warnings
cargo clippy -p oxyd-cli --all-targets -- -D warnings
```

Offline-End-to-End-Tests (nach `.\scripts\build-win.ps1`, nur lokale
HTTP-Server, keine externen Netzwerkzugriffe):

```powershell
$env:PYTHONIOENCODING = "utf-8"
python tests/research.py --runs 5
python tests/extract.py
python tests/security.py
python tests/sessions.py
```

## Sicherheit und Laufzeit beachten

- Die CEF-Renderer-Sandbox ist unter Windows derzeit **deaktiviert**
  (`no_sandbox = 1`), siehe `SECURITY.md`. Das nicht in Tests oder Doku als
  aktive Sandbox behaupten.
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
