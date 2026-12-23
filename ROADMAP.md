# Oxyd – Roadmap (Windows x64)

Ziel: Oxyd ist ein eigener, schlanker **Windows-Browser** (Rust, CEF, Chromium 158)
mit eingebautem Werbeblocker, Editor, Recherche-Belegen und einer starken
headless Steuerung (`oxyd-cli`) für Agenten.

**Stand Dezember 2026:** Oxyd wurde von der ursprünglichen Linux-Version auf
**Windows-only** umgestellt. Linux/macOS-Code, Unix-CDP-Socket, `.deb`-Pakete,
systemd-/APT-Updater und die Linux-CI sind entfernt. Die Browser-Funktionen
stehen weitgehend; die nächsten Meilensteine machen Windows alltagstauglich und
sicherer.

## 1 · Browser-Grundlagen und Agentensteuerung

**Status: umgesetzt und automatisiert getestet.**

- Eigene Views-Oberfläche mit Tab-Leiste, Tab-Umschalter, Lesezeichenleiste,
  Omnibox mit Vorschlägen, Sitzungswiederherstellung und Arbeitsbereichen.
- Integrierter Editor für `.md`/`.txt` mit Vorschau, atomarem Speichern und
  Konfliktschutz; Recherche-Seite `oxyd://research` und CLI `evidence`/`results`.
- Eingebauter Werbeblocker (`adblock-rust`) im Browserprozess mit Shield und
  Seiten-Ausnahmen; aktiv in normalen und privaten Sitzungen.
- Headless CLI (`oxyd-cli`) über Loopback-CDP `127.0.0.1:<port>` mit Rollen-/
  Namens-Snapshot, `fill`/`click`/`wait`, `extract`, `evidence`, Sitzungs- und
  PID-Identitätsschutz und expliziter Handle-Liste beim Prozessstart (keine
  PowerShell-Pipe-Hänger mehr).

**Abnahme (automatisiert auf `windows-latest` in der CI):**
`tests/research.py`, `tests/extract.py`, `tests/security.py` und
`tests/sessions.py` laufen offline auf lokalen HTTP-Servern. Unit-Tests
(`--lib`, `--test engine`, `oxyd-cli`) und Clippy mit `-D warnings` sind grün.

## 2 · Sicherheitsniveau für den Alltag

**Status: Sandbox aktiv und getestet; Code-Signing und Updates noch offen.**

- Umgesetzt:
  - **CEF-Renderer-Sandbox unter Windows aktiv:** Nach CEFs Bootstrap-Modell
    (M138+) ist `oxyd.exe` CEFs `bootstrap.exe` und lädt `oxyd.dll` mit exportiertem
    `RunWinMain` (5-Parameter-Signatur inkl. `version_info`). Browser und alle
    Kindprozesse laufen über dasselbe `oxyd.exe` (kein `browser_subprocess_path`),
    `sandbox_info` wird an `CefExecuteProcess` und `CefInitialize` übergeben,
    `no_sandbox` ist `0`. Kein Prozess trägt mehr `--no-sandbox`; Renderer laufen
    auf Integritätsstufe Untrusted (`S-1-16-0`) oder Low (`S-1-16-4096`).
  - Loopback-CDP ist default-aus und schützt nachweislich gegen WebSocket-/
    CORS-/CSRF-Zugriffe aus Webinhalten; `oxyd-ui:`-Aktionen sind durch Token,
    Geste und Absender-URL gesperrt; Zustandsdateien werden atomar geschrieben.
- **Offen:**
  1. **Code-Signing für Windows-Builds** (Signatur-Zertifikat; danach müssen
     `oxyd.exe` und `oxyd.dll` mit demselben Zertifikat signiert sein, weil CEFs
     Bootstrap sonst die Prüfung verweigert) und `SHA256SUMS`-Verifikation in der
     README dokumentieren.
  2. Automatische Windows-Updates (bzw. klarer Installer-Upgrade-Pfad).

**Abnahme:** Erfüllt – `tests/security.py` prüft in CI und lokal `--no-sandbox`-
Freiheit und die Token-Integrität (`Untrusted`/`Low`) aller Renderer-Prozesse;
alle vier Python-Suiten und der Desktop-Fensterstart laufen mit Sandbox.

## 3 · Windows-Desktop-Alltag und UI

**Status: lokal auf Windows 11 angelaufen, CI-UI-Abdeckung offen.**

- Umgesetzt: PowerShell/`System.Windows.Forms`-Dialoge statt `zenity`, Systemthema
  über die Windows-Registry (`AppsUseLightTheme`), Explorer-Integration für
  Downloads/Ordner, Windows-Pfade (`%APPDATA%`, `%LOCALAPPDATA%`), Laufwerks-
  pfad-Argumente und `scripts\build-win.ps1` inkl. `vswhere`-CMake-Erkennung.
- Offen:
  - Automatisierte UI-Abdeckung auf Windows (Fenster-Tastenkürzel Strg+T/W/L/Tab,
    Lesezeichen per Strg+D, Sitzungswiederherstellung im Fenster) – aktuell
    werden diese Wege lokal manuell oder nur auf früheren Linux-Bash-Tests
    geprüft. Ziel: kleiner Windows-UI-Automation-Test oder headless-fähige
    Editor-/Dialogprüfung.
  - Echte Alltags-Erprobung auf Windows 11 über mehrere Tage (Fokus, Multi-
    Monitor/DPI, Drucken, Passwort-/Autofill-Verhalten von CEF).

## 4 · Tor-Modus unter Windows

**Status: Code vorbereitet (Beta), Live-Test ausstehend.**

- `tor.exe` aus `%LOCALAPPDATA%\Oxyd\runtime` bzw. `OXYD_TOR_RUNTIME` oder
  `PATH`, ohne Konsolenfenster; SOCKS5-Erzwingung und Fingerprint-Einschränkungen
  wie bisher. `tor info`/`tor newnym` laufen inzwischen direkt über Tor Control
  (Loopback-TCP mit Cookie-Auth) statt über einen Unix-Socket.
- Offen:
  - `tor.exe` für Windows beziehen (offizielles Tor Expert Bundle mit SHA-256-
    Prüfung im Installer oder dokumentierte manuelle Platzierung; oder On-demand-
    Download analog zum früheren Linux-Pfad mit gepinntem Hash) und einen
    **echten Live-Test** unter Windows durchführen (`check.torproject.org/api/ip`
    mit `IsTor: true` und eine `.onion`-Seite).
  - Optional lokales SOCKS5-Test-Fixture als Rust-Binary für Proxy-/Fail-closed-
    Tests ohne externen Tor-Zugang (portabel aus dem früheren `sessions.py`).

## 5 · Release und Qualität

**Status: Windows-CI aktiv, Release-Workflow Windows-only.**

- `.github/workflows/ci.yml` baut unter `windows-latest` Release und Bundle,
  führt Unit-/Engine-Tests, Clippy und alle vier Offline-Python-Tests aus und
  prüft `cargo audit` auf Windows.
- `.github/workflows/release.yml` baut ohne Linux-Vorjob Installer
  (`win64_setup.exe`), Portable (`win64_portable.zip`) und `SHA256SUMS` und legt
  das GitHub-Release direkt selbst an (oder aktualisiert es).
- Nächster Schritt: nach lokalen Prüfungen und grüner CI eine Windows-Beta-Version
  (z. B. `0.3.0-beta.1` oder `0.3.0`) taggen und über den Release-Workflow
  ausliefern; `README.md`-Release-Verweis und `CHANGELOG.md` dann final datieren.
