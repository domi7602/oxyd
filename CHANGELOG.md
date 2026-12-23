# Changelog

## Unveröffentlicht

### Browser und Tor

- **Neue Tor-Transportmodi `webtunnel` und `conjure`, eigene Bridges per
  `OXYD_TOR_BRIDGES`:** `resolve_transport` liest `ClientTransportPlugin`/`exec`
  (Binary und Argumente wie `-registerURL`) jetzt generisch aus
  `pluggableTransports` in `pt_config.json` und unterstützt neben `direct`,
  `snowflake`, `obfs4` und `meek`/`meek_lite` auch `webtunnel` und `conjure`.
  Mit **`OXYD_TOR_BRIDGES`** lassen sich eigene Bridge-Zeilen übergeben
  (getrennt durch `\n` oder `;`, mit oder ohne `Bridge `); jede Zeile wird auf
  den passenden Bridge-Typ, ein `Adresse:Port`-Ziel und das Fehlen von
  Steuerzeichen geprüft und kanonisch normalisiert (Schutz gegen
  `torrc`-Injection; unpassende Zeilen brechen den Start sofort mit klarem Grund
  ab, auch im Snowflake-Fallback). Zusammen mit `OXYD_TOR_TRANSPORT=direct` oder
  leerem `OXYD_TOR_TRANSPORT` wird `OXYD_TOR_BRIDGES` mit Fehler abgelehnt, damit
  Oxyd nicht unbemerkt ohne Bridge direkt ins Netz geht. Ohne `OXYD_TOR_BRIDGES` nutzt `webtunnel` offizielle
  BridgeDB-Default-Bridges aus Tor Projects `/moat/circumvention/defaults` und
  `conjure` die offizielle Referenz-Bridge aus `client/torrc`. Die frühere
  Sperre gegen Leerzeichen in PT-Binärpfaden entfällt: `exec`-Pfade werden wie
  im Bundle ungequotet mit `/` geschrieben (Tor auf Windows löst ungequotete
  `exec`-Pfade mit Leerzeichen korrekt auf, gequotete dagegen nicht – live
  verifiziert). **Live unter Windows 11 geprüft:** `webtunnel` bootstrapped
  durch Oxyd in ~8–12 s auf 100 %, meldet `IsTor: true`, lädt Tor Project und
  DuckDuckGo `.onion` mit HTTP 200 und beendet `lyrebird.exe` ohne Waisen; auch
  `OXYD_TOR_BRIDGES` und die Regressionen `obfs4`/`snowflake`/`meek` liefen grün
  durch. Für `conjure` startet und verbindet Oxyd `conjure-client.exe`
  nachweislich bis `Connected to a relay` und beendet es bei `down` ohne
  Waisen; ein Bootstrap 100 % wurde noch nicht beobachtet, weil die externe
  Conjure-Station im Test durchgehend `station is under high load` meldete.
- **Tor-Modus unter Windows live getestet und Laufzeit-Bezug ergänzt:** Fehlt
  `tor.exe` im Runtime-Ordner (`OXYD_TOR_RUNTIME` bzw. `%LOCALAPPDATA%\Oxyd\runtime`)
  oder im `PATH`, lädt Oxyd beim Tor-Start automatisch das offizielle Tor Expert
  Bundle **16.0.4** (`dist.torproject.org`) mit fest gepinntem SHA-256-Hash
  (gegen die GPG-signierte Hashliste von Tor Project verifiziert), entpackt es
  über Staging ohne bestehende Nutzerordner zu löschen und startet `tor.exe`
  ohne Konsolenfenster. Abschaltbar per `OXYD_TOR_NO_DOWNLOAD=1`. Pfade in der
  `torrc` (`ControlPortWriteToFile`, `CookieAuthFile`) werden gequotet und mit
  `/` geschrieben, damit Backslash-Escapes und Leerzeichen keine Probleme machen.
- **Schutz gegen SOCKS-Port-Rebinding nach Tod von `tor.exe`:** Der neue
  Port-Rebinding-Live-Test zeigte, dass CEFs Abbruch-Callbacks Navigationen zwar
  sofort mit `net::ERR_ABORTED` stoppen, Chromiums Network-Service beim Start
  einer Anfrage aber trotzdem noch parallel einige SOCKS-Sockets zum Proxy-Port
  öffnet. Nach Ende von `tor.exe` belegt deshalb der Supervisor-Prozess den
  alten SOCKS-Port selbst und hält ihn bis zum Sitzungsende (`Session::drop`)
  blockiert: Kein fremder lokaler Prozess kann den Port übernehmen, eingehende
  Restsockets werden sofort geschlossen, und beim Beenden wird der Port wieder
  sauber freigegeben.
- `oxyd-cli up --tor` bricht nicht mehr nach starr 20 s ab, wenn Oxyd vor dem
  Browserstart noch die Tor-Laufzeit herunterlädt: Der Download schreibt alle
  3 s den geladenen MB-Fortschritt in `tor-status`; solange sich der Status
  bewegt (ab 20 s mit 120-s-Ruhegrenze, Obergrenze 15 Minuten), wartet die CLI
  weiter und gibt im Fehlerfall den Tor-Status mit aus. Ebenso schreibt
  `start_tor` Fehlerursachen nach Beenden des Reader-Threads in die
  Statusdatei, und der GUI-Startfehlerdialog zeigt den konkreten Grund statt nur
  „Tor-Installation prüfen“. Die Dateiweise Installation der Tor-Laufzeit in
  bereits vorhandene Ordner schreibt pro Datei atomar (Temp-Datei + Rename,
  `tor.exe` zuletzt) und lässt parallele Erststarts nicht halb kopierte
  Binaries lesen.
- **Live-Beweis auf Windows 11 (`tests/tor_live.py`, Opt-in mit externem Netz,
  zweiphasig):** Phase 1: `tor.exe` 0.4.9.18 bootstrapped bis 100 %, `tor info`
  und `tor newnym` über Loopback-TCP mit Cookie-Auth, `check.torproject.org/api/ip`
  mit `IsTor: true`, `.onion`-Seiten mit HTTP 200 und echtes Beenden aller
  laufenden Sitzungs-`tor.exe`-Prozesse durch `down`. Phase 2 (frische Sitzung auf
  vorhandener Runtime): nach hartem Kill von `tor.exe` schlägt Fremd-Binden des
  alten SOCKS-Ports durchgehend fehl und `goto` wird sofort mit
  `net::ERR_ABORTED` aus Oxyds Sperre abgelehnt; nach `down` ist auch der
  Guard-Port wieder frei.
- **Brückenmodi `obfs4`, `snowflake` und `meek` (`meek_lite`) live auf Windows 11
  getestet:** Neuer Aufrufmodus `python tests/tor_live.py --transport
  obfs4,snowflake,meek` prüft je Modus echte Verbindung über die Bundle-eigene
  `lyrebird.exe` mit Bridges aus `pt_config.json` (Bootstrap 100 %, `transport`-
  Datei und Status-Prefix, `tor info`, `IsTor: true`, `.onion` mit HTTP 200) und
  stellt sicher, dass nach `down` weder `tor.exe` noch `lyrebird.exe` der Runtime
  verwaist zurückbleibt. Im Testlauf auf Windows 11 grün für alle drei Modi
  (`obfs4` ~16 s, `snowflake` ~24 s, `meek` ~65 s Bootstrap; `.onion`-HTTP-200).

### Tests

- **Neu: `tests/tor_offline.py` mit lokalem SOCKS5-/Control-Fixture (offline,
  lokal unter Windows 11 grün und in `ci.yml` aufgenommen):** Die neue Rust-Test-Binary `oxyd-tor-fixture` (`oxyd-cli`,
  nicht im Release-Bundle enthalten) wird im Test als `tor.exe` in einer
  isolierten `OXYD_TOR_RUNTIME` mit `OXYD_TOR_NO_DOWNLOAD=1` gestartet. Sie
  implementiert SOCKS5 (`CONNECT`) und Tor Control mit Cookie-Auth und
  beantwortet HTTP selbst statt ausgehende Verbindungen aufzubauen. Der Test
  prüft ohne externes Netz SOCKS5-/Proxy-DNS-Erzwingung (`ATYP=DOMAINNAME` für
  `.onion` und `.invalid`, HTTPS auf Port 443), Loopback-Bypass-Schutz
  (`<-loopback>` gegen einen lokalen Köder-Server), keinen Direkt-Fallback bei
  Proxy-Fehlern (`ERR_SOCKS_CONNECTION_FAILED`), WebRTC ohne `srflx`, Cookie-Auth
  und `tor info`/`tor newnym` sowie Fail-closed nach hartem Kill der
  Fixture-`tor.exe` (`status.closed`, Port-Rebinding-Guard, `net::ERR_ABORTED`
  für HTTP/HTTPS, blockierte `fetch`/`WebSocket`-Aufrufe und Freigabe des
  Guard-Ports nach `down`).
- **Neu: `tests/desktop.py` für die native Windows-Fenster-UI** (offline, nur
  Python-Stdlib, läuft lokal und in der Windows-CI): Öffnet das echte sichtbare
  Desktopfenster mit isoliertem Profil und sendet Win32-`SendInput`-Tasten
  (`Strg+L/T/Tab/W/D`, `Strg+Shift+T`), inklusive Adressnavigation und Verlauf,
  Tab-Wechsel der sichtbaren Tabs, Lesezeichen-Datei und Stern-Zustand, Eingabe
  ohne Pause direkt nach Strg+L (10-ms-`SelectAllAddress`-Schutz) sowie
  Absturz-Sitzungswiederherstellung nach
  hartem Kill und Löschung des Journals beim sauberen Beenden. Interne UI-Overlays
  werden per direktem CDP-WebSocket geprüft (ohne Fremdpakete). Damit ist die
  zuvor entfallene Desktop-UI-Abdeckung auf Windows wieder automatisiert.

### Plattform

- **Oxyd ist jetzt Windows-only (Windows x64).** Linux- und macOS-Code
  (`linux.rs`, `mac/`, `simple_handler/linux.rs`, GTK/gsettings-Theme-Erkennung,
  `zenity`-Dialoge, `xdg-open`), der private Unix-Socket-CDP-Server samt
  `sha1`/`tungstenite`/`base64`-Crate-Abhängigkeiten, die Cargo-Features
  `sandbox`/`linux-x11`, Linux-Build-Skripte, APT/systemd-Updater, `.deb`-
  Paketierung und die Linux-Jobs in CI und Release sind entfernt.
- Historische Linux-Releases bleiben unter `v0.1.0` und `v0.2.0` erhalten.

### Browser und Oberfläche

- Tab-Animationen und Ladeanzeige (Akzentbalken im Tab), aufgewerteter
  Tab-Umschalter, Chrome-artige Tab-Leiste mit Overflow-Pfeilen, Tabs-Menü
  (`tabs-menu.html`) und persistentem Host-Zoom.
- Integrierter Editor für lokale Markdown- und Textdateien mit Vorschau,
  atomarem Speichern (`MoveFileExW`) und Konflikterkennung.
- Startseite mit Tageszeit-Panorama; wählbare Suchmaschine (DuckDuckGo, Google,
  Brave, Startpage, Bing, Ecosia, Qwant, Yandex, Mojeek) inkl. Untermenü.
- Mod-Loader (Opera-GX-`manifest.json` und BetterDiscord-Theme-Import);
  Lesezeichenordner überarbeitet, Video-Kontextmenü mit Loop-Option.

### Sicherheit

- **CEF-Renderer-Sandbox unter Windows aktiviert:** Nach CEF M138+ läuft
  `bootstrap.exe` als `oxyd.exe` (Sandbox-Broker) und lädt die neue Client-
  Bibliothek `oxyd.dll` (`cdylib`) mit `RunWinMain` (5-Parameter-Signatur von
  CEF 158). Browser und alle Kindprozesse starten über `oxyd.exe` (kein
  `browser_subprocess_path`); `sandbox_info` geht an `CefExecuteProcess` und
  `CefInitialize`, `no_sandbox` ist `0` (Fallback `1` nur bei null-Zeiger).
  Das eigenständige `oxyd.exe`-Bin und `oxyd_helper.exe` sind durch dieses Modell
  entfallen (Unit-Tests laufen über `cargo test -p oxyd --lib`).
- `tests/security.py` erzwingt jetzt zusätzlich Sandbox-Integrität am laufenden
  System: kein Prozess mit `--no-sandbox`, alle Renderer mit Token-Integrität
  `Untrusted` (`S-1-16-0`) oder `Low` (`S-1-16-4096`) (geprüft am Prozessbaum der
  jeweiligen Testinstanz).
- **Hinweis zu relativen Dateipfaden beim Direktaufruf:** CEFs `bootstrap.exe`
  wechselt vor `RunWinMain` das Arbeitsverzeichnis auf den Programmordner.
  `positional_url` löst lokale Dateipfade deshalb nur noch als absolute Pfade
  auf, damit keine gleichnamigen Dateien aus dem Programmordner geöffnet werden.
  (`oxyd.exe` im Bundle trägt außerdem CEFs Bootstrap-Icon und
  Versionsbeschreibung, da die EXE bytegleich `bootstrap.exe` ist; das
  Laufzeit-Fenster-Icon kommt weiterhin aus Oxyd.)
- `SECURITY.md` auf Windows und auf die aktive Sandbox aktualisiert.
- CDP läuft unter Windows ausschließlich bei explizitem Agent-Port auf
  Loopback-TCP `127.0.0.1:<port>`; Port `0` (auch `"00"`) wird abgelehnt.
- Interne `oxyd-ui:`-Aktionen bleiben durch zufälligen Prozess-Token, Geste,
  Hauptframe und Absender-URL geschützt; Atomar-Schreiben (`create_new`,
  `fsync`, `rename`) ersetzt Symlinks am Ziel statt ihnen zu folgen.

### Windows-Build und `oxyd-cli`

- `oxyd-cli` nutzt durchgehend Loopback-TCP für CDP und den lokalen
  Steuerkanal (`control.sock` als TCP-Portdatei); Unix-Socket- und
  Xvfb/`--display`/`setsid`-Code entfernt. Hilfetext und Daemon-Pfade auf
  Windows (`%LOCALAPPDATA%\Oxyd\cache`) ausgerichtet.
- `oxyd-cli up` erzeugt den Browser mit expliziter
  `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` (nur STDIO). Zuvor erbte `oxyd.exe`
  PowerShell-Pipes und hielt sie bis zum Browser-Ende offen, wodurch gepipte
  `oxyd-cli up`-Aufrufe hingen.
- Dateipfade mit Laufwerksbuchstaben (`C:\…`) werden nicht mehr als
  URL-Schema fehlinterpretiert. Externe Helfer (`curl.exe`, `tor.exe`,
  PowerShell, `reg.exe`) laufen ohne Konsolenfenster.
- `tor info` und `tor newnym` nutzen jetzt direkt den Loopback-TCP-Client des
  Tor-Control-Protokolls mit Cookie-Auth (statt der früheren Unix-Socket-Bridge).
- `scripts/build-win.ps1` (CEF-Download mit SHA-1- und Größenprüfung und exakt
  gepinnter Version, Release-Build von `oxyd.dll` und `oxyd-cli.exe`, Bundle mit
  `oxyd.exe` = CEFs `bootstrap.exe`, `oxyd.dll` und `oxyd-cli.exe`, SHA-256-
  Prüfung und `-SmokeTest` auf einem freien CDP-Port). `bootstrapc.exe` wird
  nicht ins Bundle kopiert, ein separates `oxyd_helper.exe` entfällt.

### Stabilität und Tests

- Verlauf, Downloads und Manager stürzen unter CEF 158 nicht mehr ab
  (`GlicActorUi` deaktiviert). Kindprozesse übernehmen keine fremden
  Verbindungs-Handles.
- Race-Condition in zwei Adblock-Unit-Tests behoben, die sich gegenseitig
  die globale Ausnahmeliste geleert haben. Adblock-`file.lock()`-,
  Mod-Symlink- und atomare Schreibtests laufen jetzt nativ auf Windows.
- CI läuft nur noch auf `windows-latest` (inkl. `cargo audit` auf Windows) und
  prüft Unit-/Engine-Tests, Clippy und die Offline-Python-Tests:
  - `tests/research.py` (20 Durchläufe lokal unter Windows grün getestet,
    5 in der CI) und `tests/extract.py` sind auf Windows portiert (UTF-8).
  - Neu: `tests/security.py` prüft CDP-Zugriffsschutz gegen Webinhalte,
    CSRF-Tab-Schutz, `oxyd-ui:`-Sperre, Windows-Sandbox-Integrität und den
    Werbeblocker gegen ein Server-Log.
  - `tests/sessions.py` für Windows neu aufgesetzt: Profil-/Temporär-/Privat-
    Trennung, `.onion`-Sperre außerhalb Tor und PID-Recycling-Schutz.
  - Entfernt: die Linux-only Bash-Tests (`desktop.sh`, `editor.sh`, `adblock.sh`,
    `security.sh`) sowie nicht mehr passende Linux-Fixtures. Die Fenster-
    Tastenkürzel und Sitzungswiederherstellung deckt seitdem `tests/desktop.py`
    nativ auf Windows ab (siehe Roadmap).
- Release-Workflow baut eigenständig Windows-Installer und Portable-ZIP
  ohne `needs: deb` und legt das GitHub-Release selbst an; `SHA256SUMS`
  für die Windows-Artefakte. CEF-Download exakt gepinnt und per SHA-1/Größe
  aus dem offiziellen Buildindex geprüft.
- Vorbereitete Windows-Basis aus der Phase vor der Umstellung: Registry-Theme,
  PowerShell-Dialoge, Loopback-IPC, Multi-Size-Icons und
  Prozess-Startzeiten per `GetProcessTimes`.

## 0.2.0 – 2026-12-20

### Browser und Oberfläche

- Tab-Leiste mit Favicons, Lade- und Pausensymbolen, Mittelklick und
  Umsortieren per Maus oder Tastatur.
- Shield mit Blockierungen je Seite, häufigsten blockierten Hosts,
  Sitzungssumme und umschaltbarer Seiten-Ausnahme.
- Startseite mit Schnellzugriffen und zuletzt geschlossenen Tabs.
- Eigene Einstellungsseite unter `oxyd://settings`.
- Arbeitsbereiche unter `oxyd://workspaces` speichern Reihenfolge und
  Tab-Auswahl und öffnen sie in einem neuen Fenster.
- Rechercheseite unter `oxyd://research` sammelt markierte Textstellen und
  exportiert sie als Markdown.

### Stabilität

- Die Omnibox wechselt zu vorhandenen Tabs, statt sie erneut zu laden.
- Sitzungswiederherstellung ist nach Abstürzen direkt über einen Hinweis
  unter der Lesezeichenleiste erreichbar.
- Schnelle Eingaben nach `Strg+L` verlieren den ersten Buchstaben nicht mehr.
- Tab-Wechsel stoßen das Layout des aktiven BrowserViews erneut an.
- Native Wayland-Tests bestätigen Tab-Klick, Tab-Verschieben und das
  Kontextmenü zum Speichern von Quellen.
- Die Abschnittszuordnung von Belegen über Absatz- und Zeilenumbrüche bleibt
  auch bei wiederholten Überschriftentexten im Fließtext korrekt.

### Werkzeuge und Tests

- Desktop und CLI verwenden dieselbe Belegextraktion und SHA-256-Berechnung.
- Interne Browser-Views werden nicht mehr als Benutzer-Tabs ausgegeben.
- Desktop-Integrationstest um Tab-Reihenfolge, Omnibox, Arbeitsbereiche,
  Einstellungen, Recherche, private Isolation und schnelle Adresseingabe
  erweitert.
- Paketversion und Release-Vorbereitung auf 0.2.0 angehoben.
