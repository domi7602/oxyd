# Oxyd

[![CI](https://github.com/domi7602/oxyd/actions/workflows/ci.yml/badge.svg)](https://github.com/domi7602/oxyd/actions/workflows/ci.yml)

Ein eigener Browser für Linux (und Windows x64 Beta): Rust, CEF und Chromium 158.

- **Tab-Leiste und Tab-Umschalter** mit Favicons, Zuständen, Suche und Tastatursteuerung
- **Suchmaschine wählbar:** DuckDuckGo, Google, Brave Search, Startpage, Bing, Ecosia, Qwant, Yandex und Mojeek
- **Integrierter Editor** für lokale Markdown- und Textdateien mit Vorschau
- **Werbeblocker eingebaut** – Brave's `adblock-rust` im Browserprozess, keine Erweiterung
- **Arbeitsbereiche und Recherche** – Tab-Gruppen lokal speichern und Zitate mit Quellenangabe als Markdown exportieren
- **Private Fenster** mit eigenem Prozess und temporärem Profil
- **Tor-Modus** ohne Systemdienst, inklusive Snowflake-Brücke
- **Agenten-Steuerung** über das DevTools-Protokoll, headless per Default
- Keine Telemetrie, keine Cloud, auf Wunsch eine leere Startseite

Status: Alltagstauglich auf Ubuntu/GNOME (Wayland und X11), aber jung.

---

## Installieren (Ubuntu amd64)

Fertige Pakete liegen unter [Releases](https://github.com/domi7602/oxyd/releases);
die Änderungen stehen im [Changelog](CHANGELOG.md):

```sh
sudo apt install ./oxyd_<version>_amd64.deb
oxyd
```

`oxyd https://example.com` öffnet eine Adresse direkt. Mehrere positionale
HTTP(S)-URIs werden als Tabs geöffnet; Dateipfade und `file://`-Adressen
funktionieren ebenfalls. Das gilt auch für Links aus dem Desktop. Lokale
`.md`-, `.markdown`- und `.txt`-Dateien werden im integrierten Editor geöffnet.

Das Paket installiert nach `/usr/lib/oxyd`, setzt das setuid-Bit für den
Sandbox-Helfer und legt einen Menüeintrag an. Deinstallieren mit
`sudo apt remove oxyd`; das Profil unter `~/.local/share/oxyd` bleibt erhalten.
Der Tor-Modus sucht `tor` im PATH oder unter `~/.local/share/oxyd/runtime`
(`Recommends: tor`).

## Installieren (Windows x64, Beta)

Unter [Releases](https://github.com/domi7602/oxyd/releases) stehen zwei
Windows-Varianten bereit:

- **`oxyd_<version>_win64_setup.exe`** – Installer für den aktuellen Benutzer
  (ohne Admin-Rechte), legt auf Wunsch eine Desktop-Verknüpfung und einen
  Deinstallations-Eintrag an.
- **`oxyd_<version>_win64_portable.zip`** – einfach entpacken und `oxyd.exe`
  starten.

> **Hinweis (Beta & SmartScreen):** Die Windows-Builds sind nicht code-signiert.
> Beim ersten Start kann deshalb eine **Windows SmartScreen**-Warnung erscheinen
> (*„Weitere Informationen“* → *„Trotzdem ausführen“*). Lokal auf einem
> Windows-11-PC geprüft sind Build, Unit-Tests, der integrierte Smoke-Test
> (`oxyd-cli` headless über Loopback-CDP) und Start sowie sauberes Beenden des
> Desktop-Fensters. Dialoge laufen über PowerShell, das Systemthema über die
> Registry. Der Tor-Modus mit `tor.exe` ist unter Windows noch nicht live
> getestet und bleibt Beta.

Die Profildaten liegen unter `%APPDATA%\Oxyd` bzw. `%LOCALAPPDATA%\Oxyd`.

### Selbst bauen (Windows PowerShell)

Voraussetzung: Visual Studio Build Tools mit MSVC, CMake und Ninja sowie
Rust (MSVC-Toolchain). Das Skript sucht CMake/Ninja über `vswhere`, lädt
CEF bei Bedarf vom Spotify-CDN nach `.cef\`, baut ohne Linux-Features,
prüft die SHA-256-Hashes im Bundle und kann einen Headless-Smoke-Test
mit `oxyd-cli` ausführen:

```powershell
.\scripts\build-win.ps1 -SmokeTest
# Fertiges Bundle liegt danach in target\bundle\ (oxyd.exe, oxyd_helper.exe, oxyd-cli.exe)
```

Unit-Tests und Clippy unter Windows ohne die Linux-Default-Features:

```powershell
cargo test -p oxyd --no-default-features --bin oxyd
cargo test -p oxyd-cli
cargo clippy -p oxyd --no-default-features --all-targets -- -D warnings
cargo clippy -p oxyd-cli --all-targets -- -D warnings
```

Falls CMake/Ninja nicht schon im `PATH` liegen, hilft vorher das
`build-win.ps1` (es erweitert den `PATH` im eigenen Prozess) oder das
manuelle Aufnehmen der CMake-/Ninja-Ordner aus den VS Build Tools.

## Setup (Linux)
# CEF-Binaries (einmalig, ~250 MB): im cef-rs-Klon
cargo run -p export-cef-dir -- --force ~/.local/share/cef

# Ab hier immer:
export CEF_PATH="$HOME/.local/share/cef"
export LD_LIBRARY_PATH="$LD_LIBRARY_PATH:$CEF_PATH"
export PATH="$HOME/.cargo/bin:$PATH"

# Bauen + bündeln
cargo run --bin bundle-cef-app -- oxyd -o target/bundle --release
./target/bundle/oxyd.exe
```

## Profile und Headless-Webanwendungen

Desktop-Symbol, `oxyd` und `./target/bundle/oxyd.exe` verwenden dasselbe
Profil `default`. Benannte Profile speichern Local Storage und dauerhafte
Cookies unter `~/.local/share/oxyd/profiles/<name>`. Beim Schließen des letzten
Fensters wartet Oxyd auf das Schreiben des Cookie-Speichers.

**… → Sitzungscookies behalten (ab nächstem Start)** ist standardmäßig aus.
Zum Aktivieren die Option einschalten, Oxyd vollständig schließen und erst
nach dem Neustart anmelden. Die Option gilt für alle Websites im Profil.
Beim Abschalten entfernt Oxyd beim normalen Beenden die Sitzungscookies.
Dauerhafte Cookies bleiben bis zur Löschung oder ihrem Ablauf erhalten.
Abgelaufene oder serverseitig widerrufene Logins kann Oxyd nicht erneuern.

Agentenstarts (CLI, Headless oder Agent-Socket) ohne explizites Profil
verwenden einen eigenen temporären Webspeicher. Pro CLI-Daemon ist ein Profil
aktiv; zum Wechsel erst `down`.
Profilnamen: 1–64 ASCII-Buchstaben, Ziffern, Bindestrich oder Unterstrich.

Für eine manuelle Anmeldung das Bundle im Desktop-Terminal starten:

```sh
OXYD_PROFILE=privat ./target/bundle/oxyd.exe --url=https://mail.google.com/
```

Fenster nach der Anmeldung vollständig schließen, dann im Projektordner:

```sh
export PATH="$PWD/target/release:$PATH"
oxyd-cli up --profile privat --url https://mail.google.com/
oxyd-cli status
oxyd-cli snapshot
oxyd-cli extract --max-chars 4000
oxyd-cli down
```

Den lokalen Neustarttest startet `python3 tests/login.py` mit Xvfb und
xdotool. `OXYD_BUNDLE` wählt das Test-Bundle, optional
`OXYD_PREVIOUS_BUNDLE` die Vorgängerversion für den ersten Login.

Ob der Anbieter die Anmeldung akzeptiert und beibehält, entscheidet der
Dienst. Ein Profil gewährt dem Agenten Zugriff auf alle darin angemeldeten
Konten. Es erzwingt keinen Nur-Lese-Modus.

### Navigation ohne Koordinaten

`snapshot` gibt Rollen und zugängliche Namen als JSON aus. Beispiele für
eine Suchseite (Rolle und exakten Namen aus dem Snapshot übernehmen):

```sh
oxyd-cli snapshot --role textbox
oxyd-cli fill --role textbox --name Suche "Rust Browser" --enter
oxyd-cli wait --selector 'main a' --timeout-ms 10000
oxyd-cli click --role button --name "Mehr anzeigen"
oxyd-cli extract
```

`wait`, `click` und `fill` erwarten einen eindeutigen Treffer per CSS oder
Rolle mit optionalem Namen. Standardwartezeit 5 Sekunden. Bei mehreren
Treffern den Selektor eingrenzen. `extract` liefert URL, Titel, bis zu
20.000 Zeichen Text und bis zu 100 HTTP(S)-Links aus dem ersten Hauptbereich
oder Artikel, ersatzweise aus dem Seitenkörper. Mit `--json` gibt `extract`
ein versioniertes Schema (`oxyd.extract.v1`) aus: zusätzlich `retrieved_at`,
`lang`, die Überschriftenliste (`headings`) und Quellenmetadaten (`meta`) mit
Canonical-URL, Beschreibung, Open-Graph-Angaben und Veröffentlichungsdatum.

### Suchtreffer strukturiert lesen

`results` liest die aktuell geöffnete Suchseite und liefert JSON mit Rang,
Titel, URL, Snippet, Suchanfrage und erkannter Suchmaschine:

```sh
oxyd-cli results --max-results 20
```

Das Schema `oxyd.results.v1` ist auch für lokale oder unbekannte
Suchmaschinen nutzbar. Die Treffer bleiben nach Dokumentreihenfolge sortiert;
doppelte URLs werden nur einmal ausgegeben.

### Belegstellen erfassen

`evidence` macht aus einer geöffneten Quelle eine überprüfbare Belegstelle:

```sh
oxyd-cli evidence --text "Ubuntu 22.04 und 24.04" --json
oxyd-cli evidence --text "Ubuntu 22.04 und 24.04" --selector 'main' --json
```

Das Zitat muss eindeutig im sichtbaren Hauptinhalt vorkommen; Whitespace wird
beim Vergleich normalisiert, ausgegeben wird das Originalzitat der Seite.
`--json` liefert das Schema `oxyd.evidence.v2` mit finaler URL, Seitentitel,
Abrufzeit, Sprache, DOM-basiertem Abschnitt, Originalzitat, Kontext, optionalem
Selektor und SHA-256 des sichtbaren Quelltexts. Ohne `--json` steht das Zitat
auf stdout; Quellenmetadaten und Hash gehen auf stderr.

Fehlende Treffer (`not_found`), mehrdeutige Zitate (`ambiguous`), fehlende
Selektoren (`selector_not_found`) und unsichtbare Inhalte (`no_content`)
erzeugen keinen Beleg. Mit der globalen Option `--json-errors` werden Fehler
als JSON mit stabiler `code` und `message` auf stderr ausgegeben:

```sh
oxyd-cli evidence --text "kein Treffer" --json-errors
```

Suchvorschauen allein sind keine Belegquelle: Erst die ursprüngliche Seite
öffnen, dann `evidence` ausführen.

Der deterministische Offline-Test `python3 tests/research.py --runs 20`
(unter Windows PowerShell: `python tests/research.py --runs 5` – benötigt
ein vorheriges `.\scripts\build-win.ps1`) prüft den vollständigen Ablauf:
lokale Suche mit veraltetem Snippet, strukturierte Trefferliste, Öffnen und
Lesen der Originalquelle, Redirect, verzögerten Inhalt sowie fehlende,
mehrdeutige und versteckte Belege. Die Push-CI lässt ihn unter Linux mit
20 und unter Windows mit 5 Durchläufen laufen.

## Fenster und private Sitzungen (Linux)

| Modus | Desktop | Headless-Beispiel |
| --- | --- | --- |
| Standard | Strg+N | `oxyd-cli up --port 9222` |
| Privat | Strg+Umschalt+N | `oxyd-cli up --private --port 9223` |
| Privat mit Tor (experimentell) | Alt+Umschalt+N | `oxyd-cli up --tor --port 9224` |

Die Fenster lassen sich auch über **…** öffnen. Normale Fenster teilen sich
das Profil. Jede private Sitzung erhält einen eigenen Prozess, temporäre
Einstellungen, Lesezeichen und Webspeicher. Erweiterungen sind dort deaktiviert;
der eingebaute Werbeblocker arbeitet auch dort, im Tor-Modus nicht.
`--profile` lässt sich nicht mit `--private` oder `--tor` kombinieren.
Die Sitzungsdaten werden beim Schließen und bei einem Absturz des Browserkindes
gelöscht. Das gilt nicht für explizit gespeicherte Dateien oder bei gewaltsamem
Abbruch des überwachenden Prozesses. Die CLI verwaltet pro Port einen Daemon;
bei Folgekommandos denselben Port angeben:

```sh
oxyd-cli tor status --port 9224
oxyd-cli list --port 9223
oxyd-cli down --port 9224
oxyd-cli down --port 9223
```

**Tor:** Oxyd startet pro Sitzung einen Tor-Client mit eigenem Datenverzeichnis
und dynamischem Loopback-SOCKS5-Port. Es sucht `tor` zuerst in
`~/.local/share/oxyd/runtime` (alternativ `OXYD_TOR_RUNTIME`), dann im PATH.
Liegt dort auch `snowflake-client`, verwendet Tor die Snowflake-Brücke aus
`oxyd/resources/snowflake.conf`. Die Statusanzeige nennt dann Snowflake. Der
separate Brückenprozess nutzt WebRTC für die Verbindung zum Tor-Netz. Die
WebRTC-Sperre für Webseiten bleibt aktiv. Für einen Test ohne Brücke:
`OXYD_TOR_TRANSPORT=direct oxyd-cli up --tor` (weiterhin über Tor).
Der lokale Build verwendet Tor 0.4.9.11, Snowflake 2.10.1 und libevent aus Ubuntu-Paketen,
die der lokale Updater aktualisiert. Der Desktopdialog
für `.onion` benötigt `zenity`. Außerhalb des Tor-Modus werden Onion-Navigationen
blockiert. Die Eingabe in der Adressleiste bietet ein privates Tor-Fenster an.

Die Prozentanzeige stammt vom Tor-Bootstrap. 100 % bedeutet abgeschlossenen
Aufbau, keine fortlaufende Verbindungsprüfung. Bei beendetem Tor-Prozess ist
die Sitzung gesperrt; für einen neuen Versuch das Tor-Fenster neu öffnen.
Ein Browserstart allein bestätigt keinen Tor-Zugang. Live-Prüfung nach dem Aufbau:

```sh
oxyd-cli goto https://check.torproject.org/api/ip --port 9224
oxyd-cli eval 'JSON.parse(document.body.innerText).IsTor' --port 9224
```

Für einen separaten Live-Test: `python3 tests/tor_live.py`. Der Test startet
eine temporäre Tor-Sitzung, wartet bis zu fünf Minuten auf den Verbindungsaufbau
und prüft `IsTor` beim Tor Project. Nur bei positivem Ergebnis ruft er die
Onion-Seiten des Tor Projects und der New York Times auf. Er meldet für jede
Seite den Zielhost, den HTTP-Status und die Textlänge. Die Erreichbarkeit
einzelner Onion-Dienste kann unabhängig von Oxyd schwanken.

CEF verwendet einen festen SOCKS5-Proxy ohne direkten Fallback, schränkt
Namensauflösung und WebRTC ein und deaktiviert QUIC. Das sind Einstellungen
des Browsers, keine systemweite Firewall und kein vollständiger Tor-Browser-
Fingerprintschutz. Der lokale Test `python3 tests/sessions.py` benötigt Bundle
und Release-CLI. Er prüft mit einem lokalen SOCKS-Testserver unter anderem
Hostnamen, Loopback, UDP/STUN und Proxy-Ausfall, nicht das öffentliche Tor-Netz.

## Alltag und Wiederherstellung

| Aktion | Tastenkürzel |
| --- | --- |
| Aktiven Tab nach links / rechts verschieben | Strg+Umschalt+BildAuf / BildAb |
| Tab wieder öffnen / nach Absturz Sitzung wiederherstellen | Strg+Umschalt+T |
| Inaktive Tabs pausieren | Strg+Umschalt+Y |
| Verlauf durchsuchen | Strg+H |
| Downloads | Strg+J |
| Drucken | Strg+P |

### Markdown und Text bearbeiten

Lokale `.md`-, `.markdown`- und `.txt`-Dateien öffnen sich im integrierten
Editor, egal ob als Startargument, über die Adressleiste oder aus dem
Dateimanager. Der Inhalt wird als UTF-8 gelesen und geschrieben; Dateien bis
16 MiB werden unterstützt. Ungültige Kodierungen und größere Dateien zeigt Oxyd
mit einer Fehlermeldung an, ohne sie zu überschreiben. CRLF-Zeilenumbrüche
bleiben beim Speichern erhalten.

| Aktion | Tastenkürzel |
| --- | --- |
| Speichern | Strg+S |
| Speichern unter | Strg+Umschalt+S |
| Markdown-/Textvorschau umschalten | Strg+E |
| Vorschau schließen | Escape |

„Speichern unter“ öffnet den systemeigenen Dateidialog (unter Linux Zenity).
Vor dem Schließen eines Tabs oder einer Navigation fragt Oxyd nach, wenn der
Editor ungespeicherte Änderungen enthält. Der Speicherkanal überträgt den
vollständigen Inhalt über CEF und ist nicht durch URL-Längen begrenzt.
Speichern erfolgt atomar; wurde die Datei außerhalb von Oxyd verändert, bricht
Oxyd ab und weist auf Neuladen oder „Speichern unter“ hin.

Das Tab-Menü enthält die Pausenfunktion. Beim Wechsel in einen pausierten Tab
setzt Chromium die Seite fort, ohne sie neu zu laden. Das stoppt Seitentimer,
garantiert aber keine Speicherfreigabe. Die letzten 25 geschlossenen URLs
bleiben pro Fenster im Arbeitsspeicher. Normale, benannte Desktop-Profile
speichern offene HTTP(S)-URLs mit Fensterzuordnung und Tab-Auswahl in
`~/.config/oxyd/<profil>.session.json` (0600). Beim normalen Beenden wird
die Datei entfernt. Nach einem Absturz erscheint unter der Lesezeichenleiste
ein Hinweis mit „Sitzung wiederherstellen“ und „Verwerfen“; die Wiederherstellung
steht zusätzlich im **…**-Menü bereit. Die URLs können Suchparameter enthalten. Formulare, Datei-URLs, private
Fenster und Tor-Sitzungen werden nicht in die Sitzungsdatei übernommen.

**…** öffnet Chromiums Passwortmanager, Autofill und Leistungseinstellungen im
normalen Profil. Für benannte Linux-Desktop-Profile fordert Oxyd GNOME Libsecret
an. Die Verfügbarkeit des Schlüsselbunds und die Unterstützung von Formularen
hängen von Chromium/CEF und der Desktop-Sitzung ab. Der Desktop fragt nach dem
Speicherort von Downloads. Im Menü erscheint beim Öffnen der aktuelle Fortschritt.
PDFs werden im Browser geöffnet, Strg+P ruft den Druckdialog auf.

Im Tor-Modus setzt Oxyd die Prozesszeitzone auf UTC und schränkt WebGL und
das Auslesen von Canvas ein. Das kann einzelne Webseiten beeinträchtigen.
**Neue Tor-Identität** öffnet einen getrennten Tor-Prozess mit leerem Profil;
das bisherige Fenster bleibt geöffnet. Eine andere Exit-IP ist nicht garantiert.
**Tor-Verbindung prüfen** öffnet die offizielle Prüfseite im Tor-Fenster.

### Arbeitsbereiche und Recherche

Über die Startseite, das **…**-Menü oder die Adressleiste:

- **`oxyd://workspaces`**: Einen Namen eingeben und das aktuelle Fenster
  speichern. „In neuem Fenster öffnen“ stellt Reihenfolge und zuletzt ausgewählten
  Web-Tab wieder her. „Aktualisieren“ ersetzt den gespeicherten Stand durch die
  Tabs des aktuellen Fensters. Gespeichert werden HTTP(S)-Adressen einschließlich
  Suchparametern. Interne Seiten, lokale Dateien, `.onion`-Adressen und URLs
  mit Zugangsdaten sind ausgeschlossen.
- **`oxyd://research`**: Auf einer Webseite Text markieren und per Rechtsklick
  **Als Quelle speichern** wählen. Das Zitat muss im sichtbaren Hauptinhalt
  eindeutig sein. Oxyd erfasst URL, Titel, Abschnitt, Abrufzeit, Kontext und
  SHA-256 des sichtbaren Hauptinhalts wie `oxyd-cli evidence`. Der vollständige
  Seitentext wird dafür nicht gespeichert. **Als Markdown exportieren** schreibt
  die Sammlung in eine Datei deiner Wahl.

Beide Sammlungen liegen lokal in `~/.config/oxyd/<profil>.library.json`
(0600). Sie stehen in normalen Desktop-Profilen zur Verfügung. Private
Fenster und Tor-Sitzungen greifen darauf nicht zu. Die Recherche auf dem
Desktop benötigt keinen freigeschalteten Agent-Endpunkt.

## Lokale Laufzeit-Updates (Ubuntu amd64)

`python3 scripts/update.py` prüft verfügbare Versionen; `--apply` installiert
Updates im Benutzerkonto. Der systemd-Benutzertimer `oxyd-update.timer` ruft
diesen Befehl täglich auf. Status: `systemctl --user list-timers oxyd-update.timer`.
Protokoll: `journalctl --user -u oxyd-update.service`. Abschalten mit
`systemctl --user disable --now oxyd-update.timer`. Der Service verwendet den
lokalen Projektpfad; bei Umzug `WorkingDirectory` anpassen.

Tor, Snowflake und libevent kommen aus dem lokalen APT-Paketindex (SHA256).
CEF wird über HTTPS aus dem offiziellen Spotify-Buildindex geladen und mit
dessen Größen- und SHA1-Angabe verglichen. Nur stabile Patches derselben
Hauptversion werden automatisch aktiviert. Vor der Umschaltung laufen
`python3 tests/sessions.py` und `bash tests/desktop.sh` mit der neuen Laufzeit
(Xvfb, Openbox und xdotool erforderlich). Das bisherige Bundle und der
Sandbox-Helfer bleiben erhalten. Die Umschaltung per `target/bundle/cef-current`
gilt ab dem nächsten Start. Zum Zurücksetzen den Symlink entfernen. Ein neu
gebautes `oxyd.exe` verwendet bis zum nächsten erfolgreichen Update-Test
wieder das Basis-Bundle. Für neue Chromium-Hauptversionen ist ein passender
CEF/Rust-Build nötig.

## Werbung und Tracker (eingebaut)

Oxyd filtert Werbung und Tracker im Browserprozess, bevor eine Anfrage das
Netz erreicht. Die Engine ist **adblock-rust** von Brave (MPL-2.0), dieselbe
Bibliothek, die in Brave hinter den Shields läuft. Es ist keine Erweiterung:
kein Manifest, keine MV2-/MV3-Grenzen, kein zusätzlicher Prozess, kein Fork.

Geladen werden EasyList, EasyPrivacy, die uBlock-Badware-Liste und die
Peter-Lowe-Liste aus `~/.local/share/oxyd/filters/`. Jede weitere `.txt`-Datei
dort wird als zusätzliche Filterliste gelesen, eigene Regeln also einfach
hineinschreiben. Die mitgelieferte Grundliste (`oxyd/resources/bootstrap-filters.txt`)
greift sofort, auch bevor die vollen Listen einmal geladen wurden.

Die Zahl am **Shield** rechts neben der Adresse gilt für die aktuelle Seite
im aktiven Tab. Ein Klick zeigt die häufigsten blockierten Hosts (bis zu zehn)
und die Summe der blockierten Anfragen in dieser Sitzung. Die Statistik bleibt
im Arbeitsspeicher. **Werbeblocker auf dieser Seite** schaltet die Ausnahme
um und lädt die Seite neu. Normale Sitzungen speichern die Ausnahme in
`filters/allow.txt`.

Aktiv in normalen **und** privaten Fenstern. Im Tor-Modus bleibt der Blocker
aus: zusätzliche Filtermuster würden nur eine weitere Erkennungsfläche bieten.
Private Sitzungen lesen die Listen. Ihre Seiten-Ausnahmen gelten nur für die
jeweilige private Sitzung und werden nicht in `allow.txt` gespeichert.
Komplett abschalten: `OXYD_NO_ADBLOCK=1 oxyd.exe`.

Kosmetische Filter (leere Werbeplätze ausblenden) laufen über einen kurzen
DevTools-Austausch mit dem Renderer: Oxyd holt Klassen- und ID-Namen der Seite,
fragt die Engine und injiziert ein Stylesheet.

Grenzen gegenüber dem großen uBlock Origin: keine dynamische Filter-UI pro
Seite; Scriptlets, `$redirect`-Platzhalter, uAssets-Listen und die
Streaming-Filterung für YouTube-Antworten (`/watch`, `/playlist`,
`/youtubei/v1/*`) sind eingebaut.
Das sind Funktionen, die eine Erweiterung mit eigenem Prozess brauchen.
Netzwerk- und kosmetische Filter der Listen wirken vollständig. Aktualisierung
über `python3 scripts/update.py --apply` beziehungsweise den täglichen Timer;
ein laufender Browser behält seine geladenen Regeln bis zum Neustart.

Ein echtes Manifest-V2-uBlock-Origin lädt Chromium 158 nicht mehr – weder per
`--load-extension` noch über Feature-Flags. Brave kann das nur, weil Brave
einen eigenen Chromium-Fork pflegt und die Erweiterungen selbst hostet.

Tests: `bash tests/adblock.sh` startet einen lokalen Werbeserver und belegt,
dass die Werbeanfrage den Server nie erreicht, das Kontrollbild aber schon –
inklusive Seiten-Ausnahme. `cargo test -p oxyd --test engine` prüft die
ausgelieferten Listen gegen bekannte Tracker (ohne Netzzugriff).

## Eigene UI

Ein normaler Start (`./target/bundle/oxyd.exe`) öffnet das eigene Fenster:

- Zurück, Vorwärts, Neu laden, Adressleiste, Lesezeichen-Button und kompaktes Tab-Menü; Startseite im Menü.
- Brave-ähnliche Omnibox: Vorschläge aus Verlauf, Lesezeichen und offenen Tabs
  sowie direkte Suche/Adresse. Pfeiltasten wählen, Enter öffnet, Esc schließt.
  **Zum Tab wechseln** aktiviert den vorhandenen Tab, auch in anderen Fenstern.
- Tab-Leiste mit Favicons, Lade- und Pausensymbol, Schließen-Button und „+“.
  Ziehen sortiert Tabs um, Mittelklick schließt. Favicons werden für besuchte
  Seiten im Arbeitsspeicher zwischengespeichert. Die Lesezeichenleiste und die
  Startseite lösen dafür keine eigenen Website-Aufrufe aus.
- Tabs-Button öffnet einen Tab-Umschalter mit Favicons, Host-/URL-Vorschau,
  Zuständen, Suche, Tastatursteuerung und Tab-Aktionen.
- Schloss-Symbol vor der Adressleiste (grün für HTTPS, rot für HTTP) und ein
  dauerhaft sichtbares Werbeblocker-Shield mit Zähler in der Toolbar.
- Neu laden wird während des Ladens zum Stopp-Button.
- Strg+T öffnet einen Tab, Strg+Tab wechselt, Strg+W schließt und Strg+L fokussiert die Adresse.
- Die Lesezeichenleiste bleibt auch ohne Einträge sichtbar. Mit Strg+L die
  Adresse markieren und auf die Leiste ziehen, um ein Lesezeichen anzulegen.
  Ein Klick auf den Titel öffnet die Seite; Mittelklick öffnet einen neuen Tab.
  Das Lesezeichen-Icon ist ziehbar und kopiert dabei die URL. Rechtsklick
  bietet Öffnen, Umbenennen, URL bearbeiten, Kopieren und Löschen. Den Stern
  gedrückt halten und in die Lesezeichenleiste ziehen legt die aktuelle Seite
  als Lesezeichen ab; ein Klick auf den Stern oder Strg+D schaltet das
  Lesezeichen um. Leiste und Stern werden in allen offenen Fenstern desselben
  Profils aktualisiert.
- **`oxyd://home`** zeigt in normalen Desktop-Profilen bis zu sechs Schnellzugriffe
  aus Lesezeichen und Verlauf sowie bis zu fünf zuletzt geschlossene Web-Tabs
  des Fensters. Das × an einer Kachel blendet die Website für diese Sitzung aus.
  Die Berglandschaft folgt der Tageszeit (Morgengrauen, Tag, Abendrot, Nacht)
  mit wandernder Sonne, nachts Sternen und stärkerer Abendglut.
- **… → Einstellungen** (`oxyd://settings`) bietet Suchmaschine, Akzentfarbe,
  Tageszeit-Panorama (Automatik nach Uhrzeit oder feste Szene), leere Startseite,
  Ausblenden der Schnellzugriffe und geschlossenen Tabs sowie Sitzungscookies und
  Verlauf. Der Verlauf der Adressleiste lässt sich getrennt
  vom Chromium-Verlauf löschen.
- Links mit `target=_blank` und Webseiten-Pop-ups öffnen sich als Tabs mit Adressleiste.

Der Omnibox-Verlauf wird pro Profil in
`~/.config/oxyd/<profil>.history.json` gespeichert. Private und Tor-Sitzungen
speichern keinen Verlauf.

Die Oberfläche folgt dem Systemthema (Hell/Dunkel), erkannt über `gsettings`
bzw. die GTK-Konfiguration. Mit `OXYD_THEME=light` oder `OXYD_THEME=dark`
lässt es sich erzwingen. Die Fenster- und Toolbar-Icons erzeugt
`python3 scripts/make-icons.py` mit Pillow und `rsvg-convert`.

Die integrierten Verwaltungsseiten verwenden das Oxyd-Logo. Angaben zur
Browser-Engine und den Lizenzen stehen unter „Über Oxyd“. Der Web Store
verlinkt weiterhin auf den externen Chrome Web Store von Google.

Die CLI zeigt die UI auf Wunsch auf einem virtuellen Display:
`oxyd-cli up --xvfb` (dann z.B. per `ffmpeg -f x11grab` screenshotbar).
Auf dem echten Desktop öffnet die CLI bewusst nichts.

## Agenten-Steuerung (das Killer-Feature)

Der Browser hat eine eingebaute CDP-Steuerleitung. **Default: aus.**
Aktiviert wird sie über `OXYD_AGENT_PORT=<port>` oder `--agent-port=<port>`
(nur im Browser-Prozess, nicht in Renderern). Auf Unix wird daraus ein privater
Unix-Socket unter `$XDG_RUNTIME_DIR/oxyd/cdp-<port>.sock` (Modus `0600`);
CEF öffnet selbst keinen TCP-DevTools-Port. Ohne `XDG_RUNTIME_DIR` liegt der
Socket unter `$HOME/.cache/oxyd/`. Auf Windows gibt es keine Unix-Sockets:
Dort lauscht CDP auf Loopback-TCP `127.0.0.1:<port>` (nur Agent-Port gesetzt,
Default ist weiterhin aus). `--agent-port=0` wird abgelehnt.

**Headless ist der Default:** CEF läuft im windowless/OSR-Modus, komplett ohne
X-Server und ohne Fenster. Er kann nicht ins Panel docken und keinen Fokus
stehlen — auch nicht kurz. Screenshots kommen per CDP direkt aus dem Renderer.

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo build -p oxyd-cli --release

target/release/oxyd-cli up                       # headless, Startseite, Instanz 9222
target/release/oxyd-cli up --url https://example.com
target/release/oxyd-cli status
target/release/oxyd-cli new https://example.com
target/release/oxyd-cli read                     # innerText -> stdout
target/release/oxyd-cli read --selector '#mw-content-text'
target/release/oxyd-cli shot shots/page.png
target/release/oxyd-cli click --selector 'button'
target/release/oxyd-cli type 'hallo welt' --enter
target/release/oxyd-cli eval 'document.title'
target/release/oxyd-cli goto https://de.wikipedia.org
target/release/oxyd-cli close
target/release/oxyd-cli down
```

- `up` startet headless (OSR, kein X, kein Fenster). Das aktuelle
  Desktop-Display lehnt die CLI ab. Im Headless-Modus sind Erweiterungen
  deaktiviert, damit systemweite Desktop-Helfer ohne Wayland/X11 nicht starten
  und abstürzen.
- Fenster gibt es nur auf einem virtuellen Display: `up --xvfb` (Xvfb `:99`,
  unsichtbar). `--size 1280x800x24` setzt den Screen. Ohne Farbtiefe wird
  24 verwendet. Für Xvfb und Headless gelten 1–8192 Pixel pro Seite und
  höchstens 16.777.216 Pixel insgesamt. Ungültige `--size`-Werte lehnt die CLI
  ab; bei ungültigem `OXYD_VIEWPORT` nutzt der Browser 1280×800.
- Der aktuelle Tab wird in `~/.cache/oxyd/cli-state.json` gemerkt; mit
  `--page <id|titel>` wählt man gezielt einen anderen. ID-Präfix oder
  Titel-Teilstring müssen eindeutig sein; eine vollständige ID gewinnt immer.
- Logs + PIDs: `~/.cache/oxyd/daemon/` (Windows:
  `%LOCALAPPDATA%\Oxyd\cache\daemon\`, bei eigenem `--port` unter
  `…\cache\instances\<port>\daemon\`). Der CDP-Socket wird beim Start
  automatisch angelegt; `oxyd-cli status` zeigt den tatsächlichen Pfad.
  Unter Windows gibt es kein Xvfb/`--xvfb`; `up` startet dort headless.
- Externe CDP-Werkzeuge müssen auf Unix den Socket direkt verwenden, z. B.
  `curl --unix-socket "$XDG_RUNTIME_DIR/oxyd/cdp-9222.sock" http://oxyd/json/list`.
  Ein TCP-Endpunkt steht dort nicht zur Verfügung.

Manuell headless starten (ohne CLI):

```sh
cd target/bundle
env -u DISPLAY OXYD_HEADLESS=1 OXYD_AGENT_PORT=9222 OXYD_VIEWPORT=1280x800 \
  LD_LIBRARY_PATH="$PWD" ./oxyd.exe --url=about:blank
```

## Lizenz

MIT – siehe [LICENSE](LICENSE).
