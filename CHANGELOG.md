# Changelog

## Unveröffentlicht

### Browser und Oberfläche

- Tab-Animationen und Ladeanzeige: Neue Tabs gleiten kurz ein und
  geschlossene kollapieren weich (aus bei „Bewegung reduzieren“); jeder
  ladende Tab zeigt seinen Lade-Fortschritt als dünnen Akzentbalken, auch
  im Hintergrund; der aktive Tab trägt eine abgeblendete Akzentlinie mit
  Glow und Flossenkanten. Tab-Zeilen bleiben zwischen Aktualisierungen
  bestehen, damit Animationen und Tastaturfokus Titellwechsel überleben.
- Tab-Umschalter mit Favicons, Host-/URL-Vorschau, Zustands-Badges, Suche,
  Tastatursteuerung und Aktionen für neue, duplizierte, stummgeschaltete,
  pausierte und wieder geöffnete Tabs.
- Chrome-artige Tab-Leiste mit Overflow-Pfeilen, Tabs-Menü
  (`tabs-menu.html`) und persistentem Host-Zoom.
- Integrierter Editor für lokale Markdown- und Textdateien mit Vorschau,
  Speichern unter, Änderungsschutz, atomarem Speichern, Konflikterkennung und
  zuverlässiger Übertragung großer Inhalte.
- Startseite mit Tageszeit-Panorama: Morgengrauen, Tag, Abendrot und Nacht
  wechseln nach Uhrzeit, mit wandernder Sonne, Sternen und stärkerer Glut am
  Abend; feste Szene oder Automatik unter Einstellungen.
- Suchmaschine für Startseite und Adressleiste wählbar: DuckDuckGo, Google,
  Brave Search, Startpage, Bing, Ecosia, Qwant, Yandex und Mojeek. Bestehende
  Profile mit der alten Google-Option werden automatisch migriert.
- Mod-Loader kompatibel mit Opera-GX-`manifest.json`-Paketen (Theme,
  Wallpaper, Seiten-CSS sowie einfarbige und Farbverlauf-Hintergründe).
- Lesezeichenordner überarbeitet und Video-Kontextmenü mit Loop-Option.

### Sicherheit

- `SECURITY.md` beschreibt Bedrohungsmodell, Vertrauensgrenzen und bekannte
  Einschränkungen (u. a. Agent-Port, Tor-Fingerprinting, Update-Vertrauen).
- Zustandsdateien werden größenbegrenzt gelesen; übergroße oder kaputte
  Dateien führen zu sicheren Standardwerten bzw. Fehlermeldungen statt zu
  unbegrenztem Speicherverbrauch.
- CEF-Callbacks und UI-Pfade behandeln fehlende Fenster, Tabs und Browser ohne
  `unwrap`/`expect`-Panics; vergiftete Mutexe werden toleriert.
- Tor-Integrationstests prüfen zusätzlich `TZ=UTC` im gesamten CEF-Prozessbaum,
  `host-resolver-rules` und `--disable-quic` im Netzwerkdienst, fehlendes
  `--no-sandbox` sowie WebSocket-Traffic über den SOCKS-Proxy.
- CI prüft `cargo clippy --all-targets -D warnings` auch für das `oxyd`-Crate
  und führt einen eigenen `cargo audit`-Job aus; Updater und CI erzwingen
  HTTPS auch für Redirects (`--proto-redir =https`).
- Browser-Zustand wird zentral atomar mit Modus 0600 geschrieben
  (`create_new`-Temp-Datei, `fsync`, `rename`); Symlinks am Zielpfad werden
  ersetzt statt befolgt.
- Mod-Wallpaper dürfen den Mod-Ordner nicht über Symlinks verlassen;
  Mod-Ordner müssen echte Verzeichnisse sein.
- Neuer Integrationstest `tests/security.sh` prüft in der CI die Isolation des
  CDP-Endpunkts gegen Webinhalt, gesperrte `oxyd-ui:`-Navigation, private
  Zustandsdateien und die Sandbox-Flags der CEF-Kinder.
- Auf Unix ersetzt ein privater `0600`-Unix-Socket den bisherigen
  Loopback-CDP-Port. CEF startet ohne Remote-Debugging-TCP-Switch; der
  HTTP-/WebSocket-Endpunkt nutzt die in-process DevTools-API. Native
  `--remote-debugging-port`-/`--remote-debugging-pipe`-Switches werden entfernt.
- CDP-Agent-Port `0` wird abgelehnt.

### Windows (Beta)

- `oxyd-cli` läuft unter Windows ohne X11-Display: Headless-Steuerung über
  Loopback-IPC mit Portdatei, CDP über `127.0.0.1:<port>`, Prozess-Zuordnung
  über `GetProcessTimes` und Cache-/Daemon-Pfade unter `%LOCALAPPDATA%\Oxyd`.
- Dateipfade mit Laufwerksbuchstaben (`C:\…`) werden auf der Kommandozeile
  nicht mehr als URL-Schema missverstanden.
- Dialoge ohne `zenity` (PowerShell-basiert), Systemthema über die
  Windows-Registry und `tor.exe`/`snowflake-client.exe` ohne
  `LD_LIBRARY_PATH`; `curl.exe` und `tor.exe` starten ohne Konsolenfenster.
- Download-Sperre des Werbeblockers nutzt plattformübergreifend `file.lock()`.
- `oxyd-cli up` erzeugt den Browser unter Windows mit expliziter
  `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` (nur STDIO-Handles). Zuvor erbte
  `oxyd.exe` PowerShell-Pipes und hielt sie bis zum Browser-Ende offen,
  wodurch `oxyd-cli up` in PowerShell-Pipelines schien zu hängen.
- Icon-Ressourcen werden per `winres` eingebettet (Multi-Size-Icons,
  explizites Linken von `resource.lib` für die `oxyd`-Binary).
- Build-Skript `scripts/build-win.ps1` (CEF-Download, Release-Build ohne
  Linux-Default-Features, Bundle, SHA-256-Prüfung und `-SmokeTest`).
- Offline-Test `tests/research.py` läuft jetzt auch unter Windows; ein eigener
  Windows-Job in der Push-CI prüft Build, Unit-Tests, Clippy und Recherche.

### Stabilität

- Verlauf, Downloads und die übrigen eingebauten Manager stürzen unter CEF 158
  nicht mehr ab (libcef-Null-Deref in Chromiums Actor-UI); die ungenutzte
  `GlicActorUi` ist dafür deaktiviert.
- Kindprozesse (Filter-Download, Dialoge, Tor, externe Öffner) erben keine
  Browser-Deskriptoren mehr; nach einem Browser-Crash bleibt der CDP-Port frei.
  `oxyd-cli` erreicht den DevTools-Server zusätzlich über `[::1]`, falls IPv4
  belegt ist. Desktop- und Editor-Tests legen Platzhalter für alle Filterlisten
  an und laden nichts aus dem Netz.

### Werkzeuge und Tests

- Separater Editor-Integrationstest für Startargumente, Markdown/Text,
  2-MiB-Inhalte, Lade-Fehlern, Dateikonflikte, Reload/History und das Bestätigen
  ungespeicherter Änderungen.
- Race-Condition in zwei Adblock-Unit-Tests behoben, die sich gegenseitig
  die globale Ausnahmeliste geleert haben.
- CI gibt unprivilegierte User-Namespaces unter Ubuntu 24.04 per `sysctl`
  frei, damit CEF mit aktiviertem `sandbox`-Feature die User-NS-Sandbox
  statt der nicht-dumpable SUID-Sandbox nutzt.
- `tungstenite` und `sha1` sind in `oxyd` nur noch Unix-Abhängigkeiten (nur
  der Unix-CDP-Socket nutzt sie).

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
