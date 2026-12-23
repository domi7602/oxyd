# Changelog

## Unveröffentlicht

### Tests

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
