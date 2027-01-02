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

Unter [Releases](https://github.com/domi7602/oxyd/releases) steht mit
[`v0.3.0-beta.1`](https://github.com/domi7602/oxyd/releases/tag/v0.3.0-beta.1)
die aktuelle Windows-only-Beta zum Download bereit (daneben liegt im Archiv
weiterhin `0.2.0`). Die Beta enthält ausschließlich Windows-Pakete,
`SHA256SUMS` und weiterhin unsignierte Binaries mit SmartScreen-Hinweis:

- **`oxyd_<version>_win64_setup.exe`** – Installer für den aktuellen Benutzer
  (ohne Admin-Rechte), legt auf Wunsch eine Desktop-Verknüpfung und einen
  Deinstallations-Eintrag an.
- **`oxyd_<version>_win64_portable.zip`** – einfach entpacken und `oxyd.exe`
  starten.

**Prüfsumme prüfen (`SHA256SUMS`):** Die heruntergeladene Datei im selben
Ordner wie `SHA256SUMS` in PowerShell vergleichen:

```powershell
$file = 'oxyd_<version>_win64_setup.exe' # z. B. oxyd_0.3.0-beta.1_win64_setup.exe oder ..._win64_portable.zip
$expected = ((Get-Content .\SHA256SUMS | Where-Object { $_ -match ('\s+' + [regex]::Escape($file) + '$') } | Select-Object -First 1) -split '\s+')[0]
$actual = (Get-FileHash -LiteralPath ".\$file" -Algorithm SHA256).Hash.ToLower()
if (-not $expected -or $actual -cne $expected.ToLower()) { throw "SHA-256 stimmt nicht: $actual" }
"OK: $file ($actual)"
```

**Installationsort:** `%LOCALAPPDATA%\Programs\Oxyd` – ohne Administratorrechte.

**Update:** Installierte Versionen können unter **Einstellungen → Updates** manuell
nach Updates suchen. Oxyd lädt ein Ed25519-signiertes Manifest und den Installer,
prüft Version, Paket-URL, Größe und SHA-256 und startet die Installation erst
nach Bestätigung. Der Installer verwendet dieselbe Anwendungs-ID, übernimmt den
bisherigen Installationsordner und entfernt veraltete Programmdateien. Auch eine
alte 0.2.0-Installation ohne Deinstallationseintrag wird an diesem Ort aktualisiert.
Profildaten unter `%APPDATA%\Oxyd` und `%LOCALAPPDATA%\Oxyd` bleiben bei Update
und Deinstallation erhalten. Die Deinstallation entfernt nur die Programmdateien.
Portable Builds werden nicht in diesen Installationspfad umgeleitet und werden
weiterhin manuell durch Entpacken des neueren ZIP aktualisiert.

Verknüpfungen und Deinstallationseintrag verwenden die externe `oxyd.ico` aus
dem Bundle. Das vermeidet die Explorer-Abstürze, die beim Laden des Icons aus
eingebetteten EXE-Ressourcen auftreten konnten.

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
CMake und Ninja über `vswhere` und vergleicht `cef` und `cef-dll-sys` in
`Cargo.lock` mit der Vorgabe in `oxyd/Cargo.toml`. Bei leerem Cache lädt
`cef-dll-sys` das Minimalarchiv vom Spotify-CDN (Prüfung der Download-Größe);
die SHA-1- und Größenprüfung gegen `index.json` führt `scripts/build-win.ps1`
aus.
Das Skript prüft die Produktversion von `libcef.dll` im versionierten Cache
`.cef\<Version>\cef_windows_x86_64` und im Bundle `target\bundle\`.
`-SkipBuild` und `-SkipCefDownload` setzen den passenden Cache voraus.
Es gleicht außerdem die
SHA-256-Hashes der gebauten und gebündelten Dateien (`oxyd.exe`, `oxyd.dll`,
`oxyd-cli.exe`, `oxyd.ico` und `LICENSE`) ab:

```powershell
.\scripts\build-win.ps1 -SmokeTest
```

`-SmokeTest` öffnet `about:blank` mit einem eigenen Profil, Cache und
Temp-Verzeichnis und räumt diese beim Beenden wieder auf. Nur für diesen Test
ist der Werbeblocker deaktiviert, damit er keine Filterlisten herunterlädt.
`tests/security.py` prüft den Werbeblocker separat. Der Build selbst kann
weiterhin CEF und Cargo-Abhängigkeiten herunterladen.

Danach startet `.\target\bundle\oxyd.exe` die eigene Oberfläche (mit Sandbox).
Im Bundle liegt `oxyd.exe` als bytegleiche Kopie von CEFs `bootstrap.exe`,
`oxyd.dll` enthält den Oxyd-Code (`RunWinMain`), dazu kommen `oxyd-cli.exe`,
`oxyd.ico` und `LICENSE`.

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
$env:Path = "$PWD\target\bundle;$PWD\target\debug;$env:Path"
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
python tests/cef_version.py          # CEF-Version, Pending-Sperre und SHA-1-Prüfung in build-win.ps1
python tests/release_assets.py       # Installer-/Release-Verträge (Icon, AppId, Altdateien, Stage)
python tests/research.py --runs 5    # komplette Recherche inkl. Belegen (evidence/results)
python tests/extract.py              # extract --json, Viewport, Screenshots, Tab-Auswahl
python tests/security.py             # Windows-Sandbox-Integrität, CDP-/CSRF-/oxyd-ui-Schutz und Werbeblocker
python tests/sessions.py             # Profiltrennung, Temporär/Privat, .onion-Sperre, PID-Schutz
python tests/import.py               # Cookie-Import per CDP und Brave-Import (Lesezeichen/Verlauf, dry-run)
python tests/update.py               # signiertes Update-Manifest, Download und Manipulationsschutz offline
python tests/tor_offline.py          # Tor-SOCKS5/DNS/Loopback/Fail-closed über lokales Fixture (kein Netz)
python tests/desktop.py              # echtes Fenster: Tastenkürzel, Lesezeichen, Sitzungswiederherstellung
python tests/relaunch.py             # zweiter Start aktiviert die laufende Instanz statt Chromium zu öffnen
python tests/dialogs.py              # echtes Fenster + Headless: alert/confirm/prompt, Berechtigungen, Downloads, PDF, beforeunload
python tests/layout.py               # lokal (nicht in CI), ohne SendInput: 100/125/150 %-Skalierung, Größenwechsel, Fokus
```

`tests/desktop.py` und der Fenster-Teil von `tests/dialogs.py` öffnen ein
**sichtbares Desktopfenster** und senden echte Tastatureingaben (`SendInput`).
Lokal während der Läufe nicht an Maus oder Tastatur fassen. Beide laufen komplett
offline gegen `127.0.0.1`; `tests/dialogs.py` isoliert zusätzlich `USERPROFILE`,
sodass Downloads und PDF-Dateien garantiert im Temp-Ordner landen (kein echter
Druckauftrag, Kamera-Anfragen werden im Test immer blockiert). `tests/layout.py`
nutzt kein `SendInput` (nur `SetWindowPos` und Browser-lokales CDP).

Die Push-CI auf GitHub Actions läuft ebenfalls auf `windows-latest` und führt
Build, Bundle, Installer-Test, Unit-/Engine-Tests, Clippy sowie die zwölf
CI-Python-Tests (`cef_version.py`, `release_assets.py` und die zehn
Browser-/Update-Integrationstests von `research.py` bis `dialogs.py`) aus.

### Update-Signatur einrichten (Maintainer)

Für den produktiven Update-Kanal wird einmalig ein Ed25519-Schlüsselpaar benötigt.
Das Werkzeug wird nicht ins Browser-Bundle kopiert:

```powershell
cargo build --release -p oxyd-cli --bin oxyd-update-sign
$privateKey = "$env:USERPROFILE\.config\oxyd-update-signing.key"
.\target\release\oxyd-update-sign.exe keygen --out $privateKey
```

Die Ausgabe ist ausschließlich der **öffentliche** Schlüssel und gehört in
`DEFAULT_PUBLIC_KEY` in `oxyd-cli/src/update.rs`. Den privaten Schlüssel nicht
ausgeben oder committen, sondern offline sichern und ohne Terminalausgabe als
GitHub-Secret hinterlegen:

```powershell
Get-Content -LiteralPath $privateKey -Raw | gh secret set OXYD_UPDATE_SIGNING_KEY --repo domi7602/oxyd
```

Der Release-Workflow bricht ab, wenn das Secret fehlt, `DEFAULT_PUBLIC_KEY` noch
der Platzhalter ist oder der aus dem Secret abgeleitete Schlüssel nicht zum
eingebetteten Schlüssel passt. Er signiert `update.json`, veröffentlicht die
Detached-Signatur `update.json.sig` und zieht nur den separaten `updates`-Release
vor; versionierte Release-Assets bleiben unverändert. Ein Verlust des privaten
Schlüssels erfordert einen manuell veröffentlichten Schlüsselwechsel mit neuem
öffentlichem Schlüssel im Client.

### Optionaler Desktop-Benchmark (nicht Teil der CI)

Nach dem Bundle-Build mit Python und `psutil`: `python tests/performance.py`.
Mit `--json messung.json` landen die Daten zusätzlich in einer neuen Datei.
Das sichtbare Fenster während des Tests in Ruhe lassen (kein `SendInput`).
Der Test nutzt ein frisches Profil, Platzhalterfilter und statische Loopback-Seiten
mit je 100 Artikeln. Komponentenupdates und Hintergrundnetzwerk werden per
Chromium-Startoptionen eingeschränkt. Das ist kein Test realer Websites.

Startzeit: ab Prozessaufruf inklusive CDP-Abfrage, bis das Fenster sichtbar und die geladene Startseite per CDP abfragbar
ist. Danach 1/10/25/50 Tabs, zurück auf einen und 30 Sekunden Leerlauf.
Je Stufe 2 Sekunden Beruhigungszeit, dann 5 Sekunden Messung (Leerlauf: 30).
CPU über den Prozessbaum, 100 % = ein logischer Kern; bei wechselnden Prozessen
bis zu zwei Wiederholungen. Kurzlebige Prozesse zwischen den beiden Stichproben
können fehlen. Währenddessen keine zweite Instanz aus demselben Bundle starten,
da die Abschlussprüfung auch diese melden würde. Private Bytes in MiB sind zugesicherter Speicher,
nicht der physisch belegte RAM. Für Vergleiche mehrfach unter gleichen Bedingungen
messen, insbesondere mit gleicher Fenstergröße und Sichtbarkeit.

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
| Als PDF speichern (nach Downloads) | Strg+P (oder `window.print()` der Seite) |
| Neue Tab | Strg+T |
| Tab wechseln (vor / zurück) | Strg+Tab / Strg+Umschalt+Tab oder Mausrad über der Tab-Leiste |
| Tab schließen / Adressleiste fokussieren | Strg+W / Strg+L |
| Lesezeichen umschalten | Strg+D |
| Vorschläge schließen / Adresse zurücksetzen und Fokus auf die Seite | Esc |

Die vollständige Übersicht aller Tastenkürzel und Mausgesten steht im Browser
unter **… → Tastenkürzel** bzw. `oxyd://shortcuts` (auch im privaten und
Tor-Fenster). In der Adressleiste schließt **Esc** zuerst die Vorschläge; ohne
offene Vorschläge setzt es den Text auf die aktuelle Seite zurück und gibt den
Fokus an den Seiteninhalt zurück.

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
Tor-Sitzungen werden nicht gespeichert.

**Dialoge, Berechtigungen, Downloads, Drucken und Medien/DRM (Alltagsverhalten
unter Windows 11):**

- **Moderne Dialoge, Bubbles und Dateidialoge:** Oxyd verwendet eigene, zum
  Hell-/Dunkelmodus und aktiven Mods passende **Chrome-ähnliche Bubbles und
  Tab-Modals** (abgerundete, rahmenlose Fenster ohne Fokus- oder Thread-Blockade)
  für Lesezeichen-Editor, Arbeitsbereiche, HTTP-Anmeldung, Editor-Rückfragen,
  Fehlerhinweise, Berechtigungen und Webseiten-Dialoge sowie **native
  Windows-Dateidialoge** direkt im Browserprozess (Editor „Speichern unter“,
  Lesezeichen-Import/-Export, Theme-Import). Die früheren Win32-`MessageBox`- und
  PowerShell-/WinForms-Dialoge sind vollständig abgelöst.
- **JavaScript-Dialoge (`alert`, `confirm`, `prompt`, `beforeunload`):** Oxyds
  Inhalts-Tabs laufen mit CEF `RuntimeStyle::ALLOY` und bringen keine
  Chrome-Dialogfenster mit – ohne eigenen Handler blieb `alert()` dauerhaft
  hängen. Oxyd zeigt dafür eigene, gethemte Tab-Modals mit Ortsangabe der
  aufrufenden Seite. Gegen Alert-Spam-Schleifen werden maximal 5 sichtbare
  `alert`/`confirm`/`prompt`-Dialoge pro 10 Sekunden und Browser gezeigt
  (weitere werden unterdrückt); `beforeunload` wird zusätzlich von Chromium
  geregelt. Modale Tab-Dialoge werden nie übereinandergestapelt: Weitere
  Tab-Modals desselben Fensters (z. B. eine HTTP-Anmeldung parallel zu einem
  Editor-Dialog) warten in einer FIFO-Warteschlange (`beforeunload` bevorzugt)
  und werden erst nach Beantwortung des sichtbaren Modals geöffnet. Tab-Modals
  (außer `beforeunload`) gehören zu ihrem Tab und werden beim Tab-Wechsel tablokal
  aus- und beim Zurückwechseln wieder eingeblendet (auch aus einem Hintergrund-Tab
  kommende Modals erscheinen nicht über dem falschen Tab; versucht man das Fenster
  trotz eines im Hintergrund verborgenen Modals zu schließen, wird der blockierende
  Dialog wieder sichtbar gemacht). Bei CEFs
  `on_reset_dialog_state` (das nach **jedem** normal geschlossenen Dialog sowie
  bei echten Abbrüchen kommt) werden veraltete Dialoge explizit mit sicherem
  Standardwert beendet und veraltete offene JS-Dialoge gezielt geschlossen
  (HTTP-Anmeldung und Berechtigungen bleiben davon ausgenommen). Das Schließen ist
  an die Browser-ID des Dialogs gebunden: Ein Reset in Tab B schließt **nicht**
  den `beforeunload`- oder Berechtigungsdialog von Tab A. Das Fenster-Schließen
  mit offenem modalem Dialog bleibt wie unter Windows üblich verzögert: Sobald
  der Nutzer den Dialog beantwortet, setzt CEF das Schließen von selbst fort.
- **Berechtigungen (Benachrichtigungen, Kamera, Mikrofon, Standort, Zwischenablage):**
  Fragt die Seite über eine verankerte, Chrome-ähnliche **Berechtigungs-Bubble**
  unter der Adressleiste (`Zulassen` / `Blockieren` / `×`), wobei Ablehnen im
  Zweifel die sichere Vorgabe ist. **Zulassen** wird als `ACCEPT`,
  **Blockieren** als dauerhaftes `DENY` gespeichert; **× / Esc** ist nur
  `DISMISS` und ein Reset durch CEF `IGNORE` — ohne Nutzerentscheidung wird
  also nichts im Profil festgeschrieben. Beim Tab-Wechsel wird die Bubble
  tab-bezogen aus- und wieder eingeblendet. Berechtigungs-Prompts werden pro
  Browser-ID und Prompt-ID dedupliziert (Prompt-IDs sind nur innerhalb eines
  Tabs eindeutig; fremde Tabs oder parallele Medienanfragen bleiben unberührt). Kamera-/Mikrofon-Zugriff
  (`getUserMedia`) wird im Tor-Modus grundsätzlich abgelehnt. Hängenbleiben von
  `Notification.requestPermission()` gehört damit der Vergangenheit an; beim
  **Standort** kann CEF/Chromium unter Windows zusätzlich auf den
  Windows-Standortdienst warten (Geräteabhängigkeit von CEF-Alloy).
- **Headless-Modus (`oxyd-cli up`):** Beantwortet `alert`/`beforeunload` sofort
  mit „fortsetzen“, `confirm`/`prompt` mit `false`/`null` und Berechtigungen mit
  Ablehnung – ein Browser-Agent bleibt also nie an einem Dialogfenster hängen.
  `window.print()` wird ebenfalls ohne Hängen verworfen, schreibt aber im
  Headless bewusst keine PDF-Datei.
- **Downloads:** Dateien landen ohne „Speichern unter“-Zwang direkt in
  `%USERPROFILE%\Downloads` (bzw. `Downloads` des Profils), mit Schutz gegen
  Pfad-Manipulation (`..\`) und Windows-Gerätenamen (`CON`, `LPT1`, …) sowie
  Kollisionszählern `(1)`, `(2)` … statt Überschreiben. Fortschritt und fertige
  Downloads zeigt weiterhin die Download-Anzeige (**Strg+J**).
- **Drucken:** CEFs `PrintHandler` ist in CEF für Linux vorgesehen und greift unter
  Windows-Alloy nicht; natives Drucken erzeugte dort nur ein leeres Dialogfenster
  (oder fror die Seite ein). Oxyd speichert deshalb **Strg+P** (Menü/Tastenkürzel,
  max. 1× pro 2 s) als PDF nach `%USERPROFILE%\Downloads` und meldet den Pfad in
  einer nicht-blockierenden Toast-Bubble (mit **„Ordner öffnen“**).
  **Webseiten-`window.print()`** wird synchron in `on_context_created`
  **vor dem ersten Seitenskript in jedem Hauptframe/iframe** durch einen Shim
  ersetzt (nicht überschreibbar; Token und `Image`-Konstruktor bleiben in der
  Closure). Diese Aufrufe schreiben **stille PDFs ohne Popup**
  (Dateiname vom Host, z. B. `beispiel.de.pdf`, max. 1× pro 15 s), damit eine
  Webseite damit keinen Dialog-Spam erzeugen kann. Beide Wege laufen über ein
  lokales `oxyd-print:`-Pseudo-Protokoll mit zufälligem Sitzungs-Token, das nur
  lokal abgefangen und **nie** ins Netz/DNS/Tor geschickt wird (Drosselung sogar
  schon auf dem IO-Thread vor dem UI-Task). **Direktes Ausdrucken auf einem Drucker
  über Oxyd gibt es damit aktuell nicht** – die gespeicherte PDF lässt sich mit
  einem PDF-Betrachter ausdrucken.
- **DRM / Widevine und Codecs (ehrliche CEF-Grenze):** CEF lädt das
  **Widevine CDM** in normalen Profilen automatisch nach; damit funktionieren
  DRM-Streams mit offenen Codecs (**VP9/AV1 + Opus**) ohne VMP. Kommerzielle,
  **VMP-geschützte H.264/AAC-Streamingdienste** (**Netflix, Disney+, Prime
  Video, Spotify Web**) werden auf den Standard-Spotify-CEF-Builds jedoch
  **nicht unterstützt**: Diese Builds enthalten aus Patentgründen kein
  `proprietary_codecs` (kein H.264/AAC), und zusätzlich verlangen die Anbieter
  unter Windows signierte **Widevine-VMP-Dateien**, für die eine
  Unternehmenslizenz bei Google erforderlich ist. Für DRM-gesperrte Seiten
  bietet das **…**-Menü die Aktion **„Im Standardbrowser öffnen“** (nur für
  `http://`/`https://`-Adressen).
- **Passwortmanager und Autofill (ehrliche CEF-Grenze):** Passwortmanager und
  Autofill sind in CEF **Chrome-Runtime**-Funktionen. Oxyds Menüpunkte öffnen die
  Manager-Seiten (`chrome://password-manager`, …) in separaten
  Chrome-Runtime-Fenstern, aber **aus Oxyds Alloy-Webseiten speichert CEF keine
  Passwörter automatisch** (`Login Data` bleibt leer). Wer Passwörter im Browser
  speichern will, braucht daher aktuell einen externen Passwortmanager.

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
Tab-Leiste mit Favicons/Ladebalken/Mittelklick/Umsortieren/Mausrad-Tabwechsel, Tab-Umschalter,
Schloss-Symbol, Werbeblocker-Shield und Lesezeichenleiste mit Kontextmenü und
verschachtelten Ordner-Pfaden (Ordner wie „Arbeit/Projekte“ gruppieren in der Leiste
nach der obersten Ebene, das Ordnermenü zeigt Unterordner als Untermenüs sowie
„Alle in Tabs öffnen“, „Umbenennen…“ und „Aufheben“; der HTML-Import aus Chrome
behält die Verschachtelung, der Export schreibt sie verschachtelt). Beim Schweben
über einem Link zeigt eine Statusblase unten links das Link-Ziel. Neue Tabs zeigen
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

Die Adressleisten-Vorschläge zeigen Favicons bzw. Kategorie-Icons (Uhr für
Verlauf, Stern für Lesezeichen, Tabs, Lupe für Suche, Globus für Adressen) und
bevorzugen direkte Treffer (exakte URL, URL-Anfang, Titelanfang, Teilstring in
URL oder Titel). Reicht das nicht, findet Fuzzy-Matching Tipp-Abkürzungen wie
`yt` für `youtube.com` oder `gh` für `github.com`; Fuzzy-Treffer stehen immer
hinter direkten Treffern. Bei gleicher Trefferqualität entscheidet die Frecency
aus Häufigkeit und Aktualität: Jeder Verlaufseintrag zählt `visits` und
`last_visit`, wobei ein Seitenaufruf nur einmal zählt (mehrere Adress-/Titel-
ereignisse innerhalb von 30 Sekunden sind derselbe Besuch) und spätere
Titeländerungen nur den Titel aktualisieren. Ältere Verlaufsdateien ohne
`visits` bleiben gültig und zählen als ein Besuch.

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
