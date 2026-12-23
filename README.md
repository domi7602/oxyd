# Oxyd

[![CI](https://github.com/domi7602/oxyd/actions/workflows/ci.yml/badge.svg)](https://github.com/domi7602/oxyd/actions/workflows/ci.yml)

Ein eigener Browser für **Windows x64**: Rust, CEF und Chromium 158.

- **Tab-Leiste und Tab-Umschalter** mit Favicons, Ladebalken, Zuständen, Suche und Tastatursteuerung
- **Suchmaschine wählbar:** DuckDuckGo, Google, Brave Search, Startpage, Bing, Ecosia, Qwant, Yandex und Mojeek
- **Integrierter Editor** für lokale Markdown- und Textdateien mit Vorschau und atomarem Speichern
- **Werbeblocker eingebaut** – Brave's `adblock-rust` im Browserprozess, keine Erweiterung, plus Shield mit Seiten-Ausnahme
- **Arbeitsbereiche und Recherche** – Tab-Gruppen speichern und markierte Zitate mit Quellenangabe als Markdown exportieren
- **Mods** – Opera-GX-kompatible Mod-Pakete und importierte BetterDiscord-Themes (CSS, Wallpaper, Farben)
- **Private Fenster** mit eigenem Prozess und temporärem Profil
- **Tor-Modus** (Beta unter Windows) mit separatem `tor.exe` und SOCKS5-Erzwingung
- **Agenten-Steuerung** über `oxyd-cli` per CDP, headless (windowless OSR) per Default
- Keine Telemetrie, keine Cloud, auf Wunsch eine leere Startseite

Status: Windows x64 Beta. Oxyd ist **Windows-only**; frühere Linux-Versionen
stehen im Archiv der Tags bis einschließlich `v0.2.0` (siehe `CHANGELOG.md`).

---

## Installieren (Windows x64)

Unter [Releases](https://github.com/domi7602/oxyd/releases) stehen zwei Varianten
(aktuell noch Versionen bis `0.2.0` im Release-Archiv; die nächste Version wird
nur noch Windows-Pakete enthalten):

- **`oxyd_<version>_win64_setup.exe`** – Installer für den aktuellen Benutzer
  (ohne Admin-Rechte), legt auf Wunsch eine Desktop-Verknüpfung und einen
  Deinstallations-Eintrag an.
- **`oxyd_<version>_win64_portable.zip`** – einfach entpacken und `oxyd.exe`
  starten.

> **Hinweis (Beta & SmartScreen):** Die Windows-Pakete sind noch nicht
> code-signiert; beim ersten Start kann **Windows SmartScreen** erscheinen
> (*„Weitere Informationen“* → *„Trotzdem ausführen“*). Die **CEF-Renderer-Sandbox
> ist unter Windows aktiv**: `oxyd.exe` ist CEFs `bootstrap.exe` (Sandbox-Broker),
> unser Rust-Code liegt in `oxyd.dll`; Renderer laufen mit Untrusted- oder
> Low-Integrität und ohne `--no-sandbox` (Details in [`SECURITY.md`](SECURITY.md)). Lokal auf
> einem Windows-11-PC geprüft sind Release-Build, Unit-Tests, `oxyd-cli`-Smoke-Test,
> Offline-Integrationstests inkl. Sandbox- und Fenster-UI-Prüfung sowie
> Desktop-Fensterstart. Der **Tor-Modus** wurde auf Windows 11 live mit echtem
> `tor.exe` getestet (siehe unten; weiterhin als Beta ohne Tor-Browser-Fingerprints).

Die Konfigurations- und Zustandsdateien liegen unter `%APPDATA%\Oxyd`
(Verlauf, Lesezeichen, Einstellungen, Bibliothek), CEF-Profile, Filter und Mods
unter `%LOCALAPPDATA%\Oxyd`. Die Deinstallation lässt Profildaten erhalten.

## Selbst bauen (PowerShell)

Voraussetzungen: **Windows 10/11 x64**, Rust (`rustup`, MSVC-Toolchain) und
**Visual Studio Build Tools** mit MSVC, CMake und Ninja. Das Skript findet
CMake und Ninja über `vswhere`, lädt CEF exakt in der gepinnten Version vom
Spotify-CDN (SHA-1- und Größenprüfung gegen den offiziellen Buildindex) nach
`.cef\`, baut, legt das Bundle in `target\bundle\` ab und gleicht die
SHA-256-Hashes der gebauten und gebündelten Dateien (`oxyd.exe`, `oxyd.dll`, `oxyd-cli.exe`) ab:

```powershell
.\scripts\build-win.ps1 -SmokeTest
```

Danach startet `.\target\bundle\oxyd.exe` die eigene Oberfläche (mit Sandbox).
Im Bundle liegt `oxyd.exe` als bytegleiche Kopie von CEFs `bootstrap.exe`,
`oxyd.dll` enthält den Oxyd-Code (`RunWinMain`), dazu kommt `oxyd-cli.exe`.

`oxyd https://example.com` bzw. `oxyd.exe C:\Pfad\notiz.md` öffnet Adressen in
Tabs oder lokale `.md`-, `.markdown`- und `.txt`-Dateien direkt im Editor.
Mehrere Adressen werden als Tabs geöffnet. Lokale Dateien bitte mit **absolutem
Pfad** übergeben: CEFs `bootstrap.exe` wechselt das Arbeitsverzeichnis vor dem
Start in den Programmordner, weshalb relative Dateipfade nicht aufgelöst werden.

### Tests und Clippy unter Windows

Für Debug-Tests und Clippy muss `libcef.dll` (und CMake/Ninja) im `PATH` liegen;
`CARGO_INCREMENTAL=0` vermeidet sporadische `rustc`-Abbrüche unter Windows:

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

Die Offline-Integrationstests benötigen kein Internet und keine Linux-Tools –
sie starten lokale HTTP-Server und fahren die Browser sauber wieder herunter:

```powershell
$env:PYTHONIOENCODING = "utf-8"
python tests/research.py --runs 5   # komplette Recherche inkl. Belegen (evidence/results)
python tests/extract.py             # extract --json, Viewport, Screenshots, Tab-Auswahl
python tests/security.py            # Windows-Sandbox-Integrität, CDP-/CSRF-/oxyd-ui-Schutz und Werbeblocker
python tests/sessions.py            # Profiltrennung, Temporär/Privat, .onion-Sperre, PID-Schutz
python tests/tor_offline.py         # Tor-SOCKS5/DNS/Loopback/Fail-closed über lokales Fixture (kein Netz)
python tests/desktop.py             # echtes Fenster: Tastenkürzel, Lesezeichen, Sitzungswiederherstellung
```

`tests/desktop.py` öffnet dafür ein **sichtbares Desktopfenster** und sendet
echte Tastatureingaben (`SendInput`). Lokal während des Laufs (~1 Minute) nicht
an Maus oder Tastatur fassen.

Die Push-CI auf GitHub Actions läuft ebenfalls auf `windows-latest` und führt
Build, Bundle, Unit-/Engine-Tests, Clippy und diese sechs Python-Tests aus.

## Profile und Sitzungen

Profile speichern Local Storage, Cookies und CEF-Daten unter
`%LOCALAPPDATA%\Oxyd\profiles\<name>`; benannte Desktop-Profile speichern
zusätzlich Sitzungs- und Bibliotheksdateien unter `%APPDATA%\Oxyd`. Agentenstarts
per `oxyd-cli up` ohne `--profile` verwenden ein temporäres Profil, das beim
`down` gelöscht wird. Profilnamen: 1–64 ASCII-Buchstaben, Ziffern, `-` oder `_`.

**… → Sitzungscookies behalten (ab nächstem Start)** ist standardmäßig aus.
Aktivieren, Oxyd vollständig schließen und erst danach anmelden; die Option
gilt für alle Websites im Profil. Dauerhafte Cookies bleiben erhalten. Abgelaufene
oder serverseitig widerrufene Logins kann Oxyd nicht erneuern. Für eine manuelle
Anmeldung mit einem benannten Profil im Desktop-Fenster:

```powershell
.\target\bundle\oxyd.exe
# Profil danach im Fenster oder per oxyd-cli up --profile <name> nutzen:
.\target\bundle\oxyd-cli.exe up --profile privat --url https://example.com
.\target\bundle\oxyd-cli.exe status
.\target\bundle\oxyd-cli.exe snapshot
.\target\bundle\oxyd-cli.exe extract --max-chars 4000
.\target\bundle\oxyd-cli.exe down
```

Ein Profil gewährt dem Agenten Zugriff auf alle darin angemeldeten Konten. Oxyd
erzwingt keinen Nur-Lese-Modus.

### Navigation für Agenten ohne Koordinaten

`snapshot` gibt Rollen und zugängliche Namen als JSON aus. `wait`, `click` und
`fill` erwarten ein eindeutiges Ziel per CSS oder Rolle mit optionalem Namen:

```powershell
oxyd-cli snapshot --role textbox
oxyd-cli fill --role textbox --name Suche "Rust Browser" --enter
oxyd-cli wait --selector 'main a' --timeout-ms 10000
oxyd-cli click --role button --name "Mehr anzeigen"
oxyd-cli extract --json
```

Bei mehreren Treffern oder fehlendem Ziel schlägt der Aufruf fehl statt blind zu
klicken. `--json-errors` liefert stabile Fehlercodes (`not_found`, `ambiguous`,
`timeout` usw.) als JSON auf stderr.

### Suchtreffer und Belege

`results` liest die geöffnete Suchseite und liefert JSON im Schema
`oxyd.results.v1` (Rang, Titel, URL, Snippet, Suchanfrage, Suchmaschine):

```powershell
oxyd-cli results --max-results 20
oxyd-cli evidence --text "Ubuntu 22.04 und 24.04" --json
oxyd-cli evidence --text "Ubuntu 22.04 und 24.04" --selector 'main' --json
```

Das Zitat muss eindeutig im sichtbaren Hauptinhalt vorkommen. `--json` liefert
`oxyd.evidence.v2` mit finaler URL (nach Redirects), Titel, Abrufzeit, Sprache,
DOM-Abschnitt, Originalzitat, Kontext, optionalem Selektor und SHA-256 des
sichtbaren Hauptinhalts. Fehlende, mehrdeutige oder versteckte Treffer erzeugen
keinen Beleg. Der vollständige Offline-Ablauf ist in `tests/research.py`
automatisiert und läuft auch in der Windows-CI (5 Durchläufe; lokal auch mehr).

## Fenster, private Sitzungen und Tor

| Modus | Desktop | Headless-Beispiel (CLI) |
| --- | --- | --- |
| Standard | Strg+N | `oxyd-cli up --port 9222` |
| Privat | Strg+Umschalt+N | `oxyd-cli up --private --port 9223` |
| Privat mit Tor (Beta) | Alt+Umschalt+N | `oxyd-cli up --tor --port 9224` |

Normale Fenster teilen sich das Profil. Jede private Sitzung erhält einen
eigenen Prozess, temporäre Einstellungen, Lesezeichen und Webspeicher.
Erweiterungen sind dort deaktiviert; der Werbeblocker arbeitet auch dort, im
Tor-Modus nicht. `--profile` lässt sich nicht mit `--private` oder `--tor`
kombinieren. Die CLI verwaltet pro CDP-Port einen eigenen Daemon:

```powershell
oxyd-cli tor status --port 9224
oxyd-cli tor info --port 9224
oxyd-cli tor newnym --port 9224
oxyd-cli list --port 9223
oxyd-cli down --port 9224
oxyd-cli down --port 9223
```

**Tor unter Windows (Beta, live auf Windows 11 getestet):** Oxyd sucht `tor.exe`
zuerst im Runtime-Ordner (`%LOCALAPPDATA%\Oxyd\runtime` oder `OXYD_TOR_RUNTIME`)
und dann im `PATH`. Ist dort keines vorhanden, lädt Oxyd beim ersten Tor-Start
automatisch das offizielle **Tor Expert Bundle 16.0.4** von `dist.torproject.org`
und prüft vor dem Entpacken den fest eingebauten **SHA-256-Hash**
(`OXYD_TOR_NO_DOWNLOAD=1` verbietet den automatischen Download und verlangt eine
manuelle Platzierung im Runtime-Ordner oder im `PATH`). `tor.exe` startet ohne Konsolenfenster, mit eigenem
Sitzungs-Datenverzeichnis und dynamischem Loopback-SOCKS5-Port.

Standardmäßig verbindet sich Oxyd ohne Brücke direkt zum Tor-Netz
(`OXYD_TOR_TRANSPORT=direct`). `OXYD_TOR_TRANSPORT` akzeptiert **`snowflake`**,
**`obfs4`**, **`meek`** (bzw. `meek_lite`), **`webtunnel`** und **`conjure`**:
Oxyd liest die passende `ClientTransportPlugin … exec …`-Definition samt Binary
und Argumenten (z. B. `-registerURL …` für `conjure-client.exe`) aus
`pluggable_transports/pt_config.json` des Bundles (`lyrebird.exe` bzw.
`conjure-client.exe`). Tor-Status, Bootstrap-Prozent und Logdatei liegen im
Sitzungsordner. `tor info` und `tor newnym` sprechen direkt über Tor Control
(Loopback-TCP mit Cookie-Auth).

**Eigene Bridges per `OXYD_TOR_BRIDGES`:** Über diese Variable kannst du eigene
Bridge-Zeilen setzen (getrennt durch Zeilenumbruch oder `;`, mit oder ohne
`Bridge `-Präfix, z. B. aus `bridges.torproject.org`). Sie haben Vorrang vor den
Bridges aus `pt_config.json` bzw. den eingebauten Default-Bridges. Oxyd prüft
jede Zeile strikt: Der Bridge-Typ muss zum gewählten `OXYD_TOR_TRANSPORT` passen
und das Ziel die Form `Adresse:Port` haben, Steuerzeichen sind verboten (Schutz
gegen `torrc`-Injection); Oxyd schreibt den Transportnamen und die Leerzeichen
kanonisiert (Tor matcht case-sensitiv). Unpassende Zeilen führen sofort zum
Startfehler mit klarer Meldung statt still ignoriert zu werden. Zusätzlich ist
`OXYD_TOR_BRIDGES` zusammen mit `OXYD_TOR_TRANSPORT=direct` (oder leer) verboten
– Oxyd verbindet sich niemals still direkt ohne Bridge, wenn Bridges gesetzt
wurden. Ohne `OXYD_TOR_BRIDGES` nutzt `webtunnel`
zwei offizielle BridgeDB-Default-Bridges (aus Tor Projects
`/moat/circumvention/defaults`), und `conjure` die offizielle Referenz-Bridge aus
dem Conjure-Client (`client/torrc`).

**Live geprüft unter Windows 11** (Opt-in-Test `python tests/tor_live.py` nach
`scripts\build-win.ps1`; nutzt echtes Internet/Tor und ist deshalb **nicht** Teil
der Offline-CI. Für Brückenmodi zusätzlich
`python tests/tor_live.py --transport obfs4,snowflake,meek,webtunnel`, für eine
eigene Brücke `--transport webtunnel --bridges "<Bridge-Zeile>"`): On-Demand-Download mit SHA-256-Prüfung, Bootstrap bis 100 %,
`tor info` und `tor newnym` per Cookie-Auth, `check.torproject.org/api/ip` mit
`IsTor: true`, `.onion`-Seiten mit HTTP 200 (Tor Project und DuckDuckGo; einzelne
`.onion`-Dienste können zeitweise ausfallen oder langsam antworten) sowie echtes
Beenden aller laufenden `tor.exe`-Prozesse durch `down` (Phase 1). **Phase 2**
killt `tor.exe` hart und prüft, dass Oxyd Navigationen selbst sofort mit
`net::ERR_ABORTED` abbricht **und der alte SOCKS-Port durch den Supervisor so
lange belegt bleibt (soweit frei bzw. sobald frei geworden), bis `down` ihn
wieder freigibt – ein fremder Prozess kann den Port dann nicht übernehmen
(Schutz gegen SOCKS-Port-Rebinding)**. Beim ersten
Start ohne vorhandenes `tor.exe` dauert der Laufzeit-Download je nach Leitung
einige Sekunden, bevor das Fenster erscheint (`oxyd-cli up --tor` wartet auf den
Tor-Laufzeitaufbau und gibt im Fehlerfall den Tor-Status aus).

**Brückenmodi ebenfalls live geprüft** (`obfs4`, `snowflake`, `meek` und neu
**`webtunnel`** über die Bundle-eigene `lyrebird.exe`): Alle vier erreichten
Bootstrap **100 %** mit `IsTor: true`, luden `.onion`-Seiten mit HTTP 200, starteten
nachweislich die eigene `lyrebird.exe` aus der Runtime und beendeten nach `down`
sowohl `tor.exe` als auch `lyrebird.exe` ohne Waisenprozesse. Bei `webtunnel`
luden Tor Project und DuckDuckGo `.onion` mit HTTP 200; gemessene Bootstrap-Dauern
in den Läufen: `webtunnel` ~8–12 s, `obfs4` ~12 s, `snowflake` ~20 s, `meek` ~54 s
(einzelne Brücken können langsamer antworten oder durch Proben durchrotieren).
`OXYD_TOR_BRIDGES` mit eigenen Bridge-Zeilen wurde ebenfalls live durch Oxyd
geprüft. Getestet aus einem unzensierten Netz – der Einsatz unter aktiver
Netzsperre/DPI wurde nicht simuliert.

**`conjure` ist verdrahtet, aber die externe Station derzeit überlastet:**
`OXYD_TOR_TRANSPORT=conjure` nutzt die `conjure-client.exe` des Bundles mit den
`-registerURL`-Argumenten aus `pt_config.json`, startet die Binary nachweislich
als eigenen Prozess, zeigt `Tor · Conjure ·` im Status und erreicht im Live-Test
**`Connected to a relay`** (Verbindung über den Pluggable Transport zur Bridge).
Danach meldet die Conjure-Station jedoch durchgehend
`retrying conjure registration, station is under high load` – ein bereits in
der Bundle-eigenen `README.CONJURE.md` beschriebenes Kapazitätsproblem der
Station, kein Konfigurationsfehler. Ein Bootstrap 100 % wurde deshalb für
`conjure` noch nicht beobachtet; `down` beendet `tor.exe` und
`conjure-client.exe` sauber ohne Waisenprozesse. Wer eine eigene funktionierende
Conjure-Bridge hat, kann sie per `OXYD_TOR_BRIDGES` setzen und prüfen
(`python tests/tor_live.py --transport conjure --bridges "..."`).

**Tor-Netzverhalten auch komplett offline in der CI getestet** (`python
tests/tor_offline.py`, benötigt kein Internet und kein echtes `tor.exe`): Die
kleine Test-Binary `oxyd-tor-fixture` (gebaut durch `cargo build --release -p
oxyd-cli`, nicht Teil des Release-Bundles) liegt im Test als `tor.exe` in einer
isolierten `OXYD_TOR_RUNTIME` (mit `OXYD_TOR_NO_DOWNLOAD=1`) und spricht echtes
SOCKS5 und Tor-Control-Protokoll auf Loopback, beantwortet HTTP aber selbst
(statt ausgehende Verbindungen zu öffnen). Damit prüft der Test über Oxyds
normalen Produktivpfad: SOCKS5-Erzwingung für `.onion` und nicht auflösbare
Domains (`ATYP=DOMAINNAME`/Proxy-DNS), HTTPS auf Port 443, Loopback-Bypass-Schutz
(`<-loopback>` gegen einen lokalen Köder-HTTP-Server, der nie direkt kontaktiert
werden darf), `ERR_SOCKS_CONNECTION_FAILED` ohne Direkt-Fallback, WebRTC ohne
`srflx`-Leaks, Cookie-Auth sowie Fail-closed nach hartem Kill (`status.closed`,
`net::ERR_ABORTED` für HTTP/HTTPS, blockierte `fetch`/WebSockets, belegter
Guard-Port bis `down`).

CEF nutzt im Tor-Modus SOCKS5 ohne direkten Fallback, Proxy-DNS und keine QUIC,
und schränkt WebRTC ein. Bei beendetem Tor-Prozess ist die Sitzung gesperrt.
Das ist kein Tor-Browser-Fingerprintschutz. Außerhalb des Tor-Modus werden
`.onion`-Navigationen blockiert.

## Alltag, Editor und Recherche

| Aktion | Tastenkürzel |
| --- | --- |
| Aktiven Tab nach links / rechts verschieben | Strg+Umschalt+BildAuf / BildAb |
| Tab wieder öffnen / nach Absturz Sitzung wiederherstellen | Strg+Umschalt+T |
| Inaktive Tabs pausieren | Strg+Umschalt+Y |
| Verlauf durchsuchen | Strg+H |
| Downloads | Strg+J |
| Drucken | Strg+P |
| Neue Tab | Strg+T |
| Tab wechseln / schließen / Adressleiste fokussieren | Strg+Tab / Strg+W / Strg+L |
| Lesezeichen umschalten | Strg+D |

Lokale `.md`-, `.markdown`- und `.txt`-Dateien öffnen sich im integrierten Editor
(UTF-8, bis 16 MiB, CRLF bleiben erhalten; ungültige Kodierungen werden nicht
überschrieben): **Strg+S** speichern, **Strg+Umschalt+S** Speichern unter
(Windows-Dateidialog), **Strg+E** Vorschau umschalten, **Escape** Vorschau schließen.
Vor dem Schließen oder Navigieren fragt Oxyd bei ungespeicherten Änderungen nach;
extern veränderte Dateien werden nicht blind überschrieben. Speichern erfolgt
atomar über eine Temp-Datei und `MoveFileExW`.

Normale benannte Desktop-Profile speichern offene HTTP(S)-URLs in
`%APPDATA%\Oxyd\<profil>.session.json` und entfernen die Datei beim regulären
Beenden. Nach einem Absturz erscheint ein Hinweis zur Sitzungswiederherstellung
(auch im **…**-Menü). URLs können Suchparameter enthalten; private und
Tor-Sitzungen werden nicht gespeichert. Passwortmanager, Autofill und
Leistungsfunktionen kommen von CEF/Chromium; ihre Speicherung hängt von CEFs
Windows-Unterstützung ab.

### Arbeitsbereiche und Recherche

- **`oxyd://workspaces`**: Speichert Web-Tabs und Reihenfolge des aktuellen
  Fensters lokal und öffnet sie in einem neuen Fenster. Interne Seiten, lokale
  Dateien, `.onion` und URLs mit Zugangsdaten sind ausgeschlossen.
- **`oxyd://research`**: Text auf einer Webseite markieren und per Rechtsklick
  **Als Quelle speichern**. Oxyd erfasst URL, Titel, Abschnitt, Abrufzeit,
  Kontext und SHA-256 des sichtbaren Hauptinhalts wie `oxyd-cli evidence`.
  **Als Markdown exportieren** schreibt die Sammlung in eine Datei.

Beide Sammlungen liegen lokal unter `%APPDATA%\Oxyd\<profil>.library.json` und
stehen normalen Desktop-Profilen zur Verfügung (nicht privat/Tor).

## Werbung und Tracker (eingebaut)

Oxyd filtert im Browserprozess mit Brave's **adblock-rust** (MPL-2.0), ohne
Erweiterung. Geladen werden EasyList, EasyPrivacy, uBlock-Listen und die
Peter-Lowe-Liste aus `%LOCALAPPDATA%\Oxyd\filters\`. Jede weitere `.txt`-Datei
dort wird als zusätzliche Filterliste gelesen (eigene Regeln hineinschreiben).
Die Grundliste `oxyd/resources/bootstrap-filters.txt` greift sofort; der Browser
lädt fehlende Filterlisten und ältere Listen selbst im Hintergrund per HTTPS
nach (sichtbare Änderungen greifen nach Neustart bzw. Neuladen der Regeln).

Das **Shield** rechts neben der Adresse zeigt Zähler, Top-10-Hosts und
Sitzungssumme. **Werbeblocker auf dieser Seite** schaltet die Ausnahme um und
lädt neu (in `filters/allow.txt`). Komplett abschalten: Umgebungsvariable
`OXYD_NO_ADBLOCK=1` setzen. Der Offline-Test `python tests/security.py` belegt
unter Windows, dass eine Werbeanfrage den lokalen Server nie erreicht, das
Kontrollbild aber lädt und `.ad-slot` per CSS ausgeblendet wird.

## Eigene Oberfläche und Einstellungen

Ein normaler Start von `oxyd.exe` öffnet die eigene Views-Oberfläche mit
Adressleiste (Verlauf, Lesezeichen, offene Tabs und „Zum Tab wechseln“),
Tab-Leiste mit Favicons/Ladebalken/Mittelklick/Umsortieren, Tab-Umschalter,
Schloss-Symbol, Werbeblocker-Shield und Lesezeichenleiste. Neue Tabs zeigen
`oxyd://home` mit Tageszeit-Panorama, Schnellzugriffen und zuletzt geschlossenen
Tabs; `oxyd://settings` bündelt Suchmaschine, Akzent, Tageszeit-Szene,
Cookie-Optionen und leere Startseite.

Mods liegen lokal unter `%LOCALAPPDATA%\Oxyd\mods`; der Mod-Manager importiert
auch BetterDiscord-`.theme.css`-Dateien ohne externe `@import`-URLs. Der
Theme-Modus folgt unter Windows der Registry-Einstellung
`AppsUseLightTheme` (`HKCU\...\Themes\Personalize`); `OXYD_THEME=light` oder
`OXYD_THEME=dark` erzwingt einen Modus. Der Omnibox-Verlauf liegt pro Profil in
`%APPDATA%\Oxyd\<profil>.history.json` und wird in privaten/Tor-Sitzungen nicht
gespeichert.

## Agenten-Steuerung (`oxyd-cli`)

`oxyd-cli` steuert einen headless laufenden Oxyd über CDP auf Loopback
`127.0.0.1:<port>` (Standard: aus, nur aktiv wenn gestartet). Im Agent-Modus
öffnet die CLI bewusst keine Desktop-Fenster: Der Browser läuft im windowless
OSR-Modus mit eigenem Prozess. Ohne `--profile` nutzt die Instanz ein flüchtiges
temporäres Profil ohne Namen, das beim `down` gelöscht wird; mit `--profile`
oder `--private` gelten die oben beschriebenen Profilregeln.

```powershell
.\target\bundle\oxyd-cli.exe up --url https://example.com
.\target\bundle\oxyd-cli.exe status
.\target\bundle\oxyd-cli.exe list
.\target\bundle\oxyd-cli.exe new https://de.wikipedia.org
.\target\bundle\oxyd-cli.exe read --selector "main"
.\target\bundle\oxyd-cli.exe shot seite.png
.\target\bundle\oxyd-cli.exe eval "document.title"
.\target\bundle\oxyd-cli.exe goto https://example.org
.\target\bundle\oxyd-cli.exe close
.\target\bundle\oxyd-cli.exe down
```

Wichtige Regeln:

- `--port <port>` (Default `9222` oder `OXYD_AGENT_PORT`) wählt die CDP-Instanz;
  `oxyd-cli up` gibt die Instanz auf `--port` an, Folgekommandos brauchen
  denselben `--port`.
- `--page <id|titel>` adressiert einen bestimmten Tab (eindeutiges ID-Präfix oder
  eindeutiger Titelteilstring); ohne `--page` wird der zuletzt gewählte Tab
  verwendet (`--json-errors` für maschinenlesbare Fehler).
- `--size 1280x800` setzt den OSR-Viewport (1–8192 Pixel je Seite, höchstens
  16.777.216 Pixel insgesamt; Standard `1280x800`).
- Logs, PIDs und CLI-Status liegen unter `%LOCALAPPDATA%\Oxyd\cache\daemon\`
  (bei eigenem `--port` unter `…\cache\instances\<port>\daemon\`). `down` prüft
  die gespeicherte Prozess-Startzeit, bevor es einen Prozess beendet, und killt
  keine fremden Prozesse mit wiederverwendeter PID.
- Da CDP ohne Schutz auf Loopback-TCP lauscht, haben lokale Prozesse desselben
  Benutzers Vollzugriff, solange der Agent-Daemon läuft. Nach der Arbeit immer
  `oxyd-cli down` aufrufen. Browser-Seitig schützt Oxyd nur den
  `OXYD_AGENT_PORT`/`--agent-port`-Schalter: Wer native Switches wie
  `--remote-debugging-port` direkt an `oxyd.exe` übergibt, aktiviert CDP auch
  direkt (Details in `SECURITY.md`).

Manueller Headless-Start ohne CLI:

```powershell
$env:OXYD_HEADLESS = "1"
$env:OXYD_AGENT_PORT = "9222"
$env:OXYD_VIEWPORT = "1280x800"
.\target\bundle\oxyd.exe --url=about:blank
```

## Lizenz

MIT – siehe [LICENSE](LICENSE).
