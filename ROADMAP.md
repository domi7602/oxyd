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

- Eigene Views-Oberfläche mit Tab-Leiste (Favicons, Ladebalken, Umsortieren,
  Mausrad-Tabwechsel, Rechtsklick-Kontextmenü), Tab-Umschalter, Lesezeichenleiste
  mit Kontextmenü und verschachtelten Ordner-Pfaden (Untermenüs, „Alle in Tabs
  öffnen“, Aufheben; Import/Export erhalten die Verschachtelung), Omnibox mit
  Vorschlägen (Favicons/Kategorie-Icons, Frecency-Ranking, Fuzzy-Matching,
  Verlaufseinträge direkt entfernbar), Hover-URL-Statusblase,
  Sitzungswiederherstellung und Arbeitsbereichen.
- Integrierter Editor für `.md`/`.txt` mit Vorschau, atomarem Speichern und
  Konfliktschutz; Recherche-Seite `oxyd://research` und CLI `evidence`/`results`.
- Eingebauter Werbeblocker (`adblock-rust`) im Browserprozess mit Shield und
  Seiten-Ausnahmen; aktiv in normalen und privaten Sitzungen.
- Headless CLI (`oxyd-cli`) über Loopback-CDP `127.0.0.1:<port>` mit Rollen-/
  Namens-Snapshot, `fill`/`click`/`wait`, `extract`, `evidence`, Sitzungs- und
  PID-Identitätsschutz und expliziter Handle-Liste beim Prozessstart (keine
  PowerShell-Pipe-Hänger mehr).

**Abnahme (automatisiert auf `windows-latest` in der CI):**
`tests/research.py`, `tests/extract.py`, `tests/security.py`,
`tests/sessions.py`, `tests/import.py`, `tests/update.py`,
`tests/tor_offline.py`, `tests/desktop.py`, `tests/relaunch.py` und `tests/dialogs.py` laufen offline
(lokale HTTP-Server bzw. lokales Tor-Fixture, keine externen
Netzwerkzugriffe). Unit-Tests
(`--lib`, `--test engine`, `oxyd-cli`) und Clippy mit `-D warnings` sind grün.

## 2 · Sicherheitsniveau für den Alltag

**Status: Sandbox und signierter Update-Pfad umgesetzt; Authenticode-Signatur noch offen.**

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
  - **Signierte manuelle Auto-Updates:** `oxyd-cli update check` prüft ein
    Ed25519-signiertes Manifest und das Installationspaket, `update install`
    wiederholt die Prüfung unmittelbar vor dem Start. Die Einstellungen bieten
    Suche und bestätigte Installation; `tests/update.py` deckt den Pfad offline ab.
- **Offen:**
  1. **Authenticode-Signing für Windows-Builds** (Signatur-Zertifikat; danach müssen
     `oxyd.exe` und `oxyd.dll` mit demselben Zertifikat signiert sein, weil CEFs
     Bootstrap sonst die Prüfung verweigert) und `SHA256SUMS`-Verifikation in der
     README dokumentieren.

**Abnahme:** Erfüllt – `tests/security.py` prüft in CI und lokal `--no-sandbox`-
Freiheit und die Token-Integrität (`Untrusted`/`Low`) aller Renderer-Prozesse;
die Offline-Python-Tests inkl. `tests/desktop.py` laufen mit Sandbox.

## 3 · Windows-Desktop-Alltag und UI

**Status: Fenster-UI, moderne Dialoge/Bubbles, Berechtigungen und Drucken automatisiert abgedeckt; Multi-Tage-Alltagsnutzung und Multi-Monitor/DPI offen.**

- Umgesetzt: Themed Chrome-ähnliche Bubbles und Tab-Modals (`chrome/dialogs.rs`
  + `dialog.html`, folgen Hell-/Dunkelmodus und Mods) sowie native
  Windows-Dateidialoge direkt im Prozess (`BrowserHost::run_file_dialog`) statt
  bisheriger PowerShell-/WinForms- und Win32-`MessageBox`-Dialoge, Systemthema
  über die Windows-Registry (`AppsUseLightTheme`),
  Explorer-Integration für Downloads/Ordner, Windows-Pfade (`%APPDATA%`,
  `%LOCALAPPDATA%`), Laufwerks-pfad-Argumente und `scripts\build-win.ps1` inkl.
  `vswhere`-CMake-Erkennung.
- **Moderne Dialoge, Berechtigungen, Downloads und PDF-Druck (`chrome/dialogs.rs`
  & `win_dialogs.rs`):**
  CEF-Alloy bringt unter Windows keine eigenen Chrome-Dialoge mit (ohne eigenen
  Handler fror `alert()` dauerhaft ein und `Notification.requestPermission()`
  blieb unbeantwortet). Oxyd ersetzt alle früheren Win32- und
  PowerShell-/WinForms-Abfragen durch eigene, gethemte Chrome-ähnliche
  Tab-Modals und verankerte Bubbles sowie native Windows-Dateidialoge:
  - `alert`/`confirm`/`prompt`/`beforeunload` sowie HTTP-Anmeldung,
    Editor-Speicherrückfragen und Fehlerhinweise laufen als nicht-blockierende
    Tab-Modals (Spam-Bremse 5 sichtbare / 10 s, kein Stapeln modaler Dialoge:
    FIFO-Warteschlange pro Fenster für weitere Tab-Modals mit `beforeunload`-
    Priorität, tablokale Sichtbarkeit beim Tabwechsel, Generationsverwurf mit
    explizitem `cont()` nach `on_reset_dialog_state`; CEF ruft diesen Hook nach
    jedem Dialog-Close, deshalb bleibt die Spam-Historie aktiv).
  - Berechtigungen (Benachrichtigungen, Kamera/Mikrofon, Standort,
    Zwischenablage) erscheinen als verankerte Chrome-ähnliche Bubble
    (`Zulassen`/`Blockieren`/`×`, pro Tab mit Sichtbarkeitswechsel und
    Browser-/Prompt-ID-Dedup) und
    antworten im Headless grundsätzlich nicht-blockierend. Lesezeichen-Editor
    und Arbeitsbereich-Speichern nutzen ebenfalls verankerte Bubbles.
  - Datei-Öffnen/-Speichern (Editor, Lesezeichen-Import/-Export, Theme-Import)
    nutzt in-process native Windows-Dateidialoge (`BrowserHost::run_file_dialog`)
    ohne externes `powershell.exe`.
  - Downloads landen ohne Dialog direkt in `%USERPROFILE%\Downloads`
    (Pfad-/Gerätenamen-Schutz, Kollisionszähler).
  - Drucken (`Strg+P` und per Shim auch `window.print()`) exportiert als PDF nach
    `%USERPROFILE%\Downloads` statt das in Alloy unter Windows leere bzw.
    einfrierende CEF-Druckfenster aufzurufen. Der `window.print()`-Shim wird in
    `on_context_created` synchron vor Seitenskripten in jedem Frame installiert,
    ist nicht überschreibbar und nutzt ein per Kommandozeilen-Switch übergebenes
    128-Bit-Token. `Strg+P` meldet den PDF-Pfad in einer nicht-blockierenden
    Toast-Bubble mit **„Ordner öffnen“** (max. 1× / 2 s); Webseiten-Aufrufe
    schreiben **still** (kein Popup-Spam, max. 1× / 15 s inkl.
    IO-Atomardrosselung vor `post_task`), im Headless ohne Dateischreiben.
    `oxyd-print:` wird immer lokal abgelehnt, nie Netzwerk/DNS/Tor.
  - **Bewusste Grenzen von CEF-Alloy und Standard-Spotify-CEF-Builds:**
    - **DRM / Widevine & Codecs:** CEF lädt das Widevine CDM automatisch nach,
      sodass offene Codecs (**VP9/AV1 + Opus**) ohne VMP laufen. Kommerzielle,
      VMP-geschützte H.264/AAC-Streamingdienste (**Netflix, Disney+, Prime
      Video, Spotify Web**) sind auf Standard-Spotify-CEF-Builds nicht
      unterstützt (erfordert `proprietary_codecs` + eine Unternehmens-Widevine-
      VMP-Lizenz für signierte Host-`.sig`-Dateien). Für DRM-gesperrte Seiten
      steht im **…**-Menü die Aktion **„Im Standardbrowser öffnen“** zur
      Verfügung.
    - Kein direkter Druckerauswahldialog (PDF stattdessen mit Betrachter drucken);
      Passwortmanager/Autofill-Speicherung aus Webseiten heraus ist CEF-Chrome-
      Runtime-only; Geolocation kann zusätzlich vom Windows-Standortdienst abhängen.
- **Automatisierte UI-Abdeckung auf Windows umgesetzt (`tests/desktop.py` und
  `tests/dialogs.py`):**
  Beide öffnen das echte sichtbare Desktopfenster (nicht headless) mit isoliertem
  Profil und lokalen HTTP-Fixtures; `tests/desktop.py` sendet Win32-`SendInput`-
  Tasten und prüft per direkten CDP-WebSockets (auch interne Overlays) sowie an
  Dateien:
  - **Strg+L** fokussiert die Adressleiste; getippter URL + Enter navigiert und
    schreibt den Verlauf; Eingabe ohne Pause direkt nach Strg+L (ein gemeinsamer
    Input-Batch für Hotkey, URL und Enter) verliert kein erstes Zeichen
    (`SelectAllAddress`-10-ms-Schutz).
  - **Strg+T** öffnet einen neuen Tab (interne Overlays zählen nicht als Tabs),
    **Strg+Tab** wechselt den sichtbaren Tab im Fenster hin und zurück.
  - **Strg+D** setzt und entfernt Lesezeichen (Datei und `saved`-Zustand des
    Stern-Buttons); **Strg+W** schließt den Tab, **Strg+Shift+T** öffnet ihn wieder.
  - **Sitzungswiederherstellung im Fenster:** harter Kill hält das Sitzungsjournal
    fest (ohne Kindprozess-Reste), Strg+Shift+T nach Neustart stellt Tabs und den
    vorher aktiven Tab wieder her, sauberes Schließen löscht das Journal und
    hinterlässt keine Restprozesse.
  - **`tests/dialogs.py`** prüft im sichtbaren Fenster (isoliertes `USERPROFILE`,
    offline): `alert` (kein Einfrieren), `confirm` OK/Abbrechen, `prompt` Eingabe
    und Abbrechen, Notification-Berechtigung Zulassen/Blockieren auf zwei Origins,
    Kamera-Anfrage mit Blockieren (`NotAllowedError`, kein Stream; ohne Webcam
    sofortiger Gerätefehler statt Hängen), Download direkt im Downloads-Ordner,
    **Strg+P** per `SendInput` -> PDF + Toast-Bubble, **`window.print()`** ->
    stille PDF ohne Einfrieren/Popup (aktiv schon vor Inline-Skript, auch im
    iframe, nicht überschreibbar, `Image`-Override abgefangen; gefälschte
    `oxyd-print:`-URLs ohne Token und eine Schleife weiterer Aufrufe werden durch
    Token/15-s-Bremse abgewehrt), **Alert-Spam** (7 Alerts: sichtbare Dialoge
    werden gezählt, max. 5, Rest ohne weiteres Klicken) und **beforeunload** nach
    CDP-Mausklick-Aktivierung (Abbrechen bleibt, OK navigiert). Eine eigene
    Browser-Session prüft externe Navigation bei offenem Alert und
    Fenster-WM_CLOSE mit offenem Modal (verzögertes, danach selbst fortgesetztes
    Schließen ohne Taskkill/Reste). Die **Browser-ID-Bindung** des aktiven
    Dialogs wird per Unit-Test geprüft: Ein Reset für Browser B darf Browser As
    Modal nicht schließen (kein Cross-Tab-Auto-Leave und keine fremde
    Permission-Persistenz). Zusätzlich prüft der Headless-Teil nicht-blockierende
    Antworten für `alert`/`confirm`, `beforeunload` und Berechtigungen sowie
    `window.print()` als No-op ohne PDF-Schreiben.
  - Beide Suiten laufen in der Windows-CI (offline).
- `python tests/layout.py` prüft im sichtbaren Testfenster die Verwaltungsnavigation
  bei 100/125/150 % erzwungener CEF-Skalierung, Größenwechsel und Fokus nach
  Enter per CDP (ohne globale Eingaben). Kein Ersatz für echte Monitorwechsel.
- Offen:
  - Echte Alltags-Erprobung auf Windows 11 über mehrere Tage (Fokus,
    Multi-Monitor/DPI-Verhalten).
  - Passwortmanager/Autofill aus Webseiten wäre nur über einen Wechsel bzw. eine
    Integration der CEF-Chrome-Runtime denkbar – aktuell ehrlich dokumentiert.
  - Kommerzielles Streaming-DRM (Netflix, Disney+, Prime Video, Spotify Web)
    wäre nur über eigene `proprietary_codecs`-CEF-Builds, Code-Signing und eine
    Unternehmens-Widevine-VMP-Lizenz möglich – aktuell ehrlich dokumentiert
    (Workaround im Menü: **„Im Standardbrowser öffnen“**).

## 4 · Tor-Modus unter Windows

**Status: live auf Windows 11 mit echtem `tor.exe` verifiziert (Beta).**

- Umgesetzt:
  - `tor.exe` aus `%LOCALAPPDATA%\Oxyd\runtime` bzw. `OXYD_TOR_RUNTIME` oder
    `PATH`, ohne Konsolenfenster; SOCKS5-Erzwingung und Fingerprint-Einschränkungen.
    Fehlt `tor.exe`, lädt Oxyd beim Tor-Start automatisch das offizielle Tor
    Expert Bundle **16.0.4** von `dist.torproject.org` mit fest gepinntem
    **SHA-256-Hash** (abgeschaltet via `OXYD_TOR_NO_DOWNLOAD=1`) und entpackt
    `tor.exe`, `data/` und `pluggable_transports/` in die Runtime.
  - `tor info`/`tor newnym` laufen direkt über Tor Control (Loopback-TCP mit
    Cookie-Auth); `torrc`-Pfade werden unter Windows gequotet und mit `/` notiert.
  - **Live-Test `tests/tor_live.py`** (Opt-in, mit externem Netz, lokal unter
    Windows 11 grün): Phase 1 mit frischem On-Demand-Download in leerem
    Runtime-Verzeichnis, Bootstrap 100 % (`tor.exe` 0.4.9.18), `tor info` und
    `tor newnym` per Cookie-Auth, `check.torproject.org/api/ip` mit
    `IsTor: true`, `.onion`-HTTP-200 (Tor Project und DuckDuckGo) und echtem
    Beenden aller laufenden `tor.exe` durch `down`. Phase 2 killt `tor.exe` hart
    und prüft Fail-closed über `status.closed` (`net::ERR_ABORTED` aus Oxyds
    Sperre) sowie Schutz gegen SOCKS-Port-Rebinding (Supervisor hält den alten
    Port exklusiv bis zum Sitzungsende, Fremd-Bind schlägt fehl; danach Port
    wieder frei).
  - `oxyd-cli up --tor` wartet auf den laufzeitabhängigen Download im Supervisor
    (`tor-status` mit MB-Fortschritt alle 3 s, Ruhegrenze 120 s, Obergrenze
    15 Minuten) statt nach 20 s abzubrechen,
    und meldet im Fehlerfall den Tor-Status bzw. konkreten Startfehler (auch im
    GUI-Dialog beim Fensterstart).
- **Brückenmodi live auf Windows 11 getestet** (`tests/tor_live.py --transport
  obfs4,snowflake,meek`): `obfs4`, `snowflake` und `meek` (`meek_lite`) laufen
  über die Bundle-eigene `lyrebird.exe` mit den Bridges aus `pt_config.json`.
  Alle drei erreichten im Testlauf Bootstrap 100 % (`obfs4` ~16 s, `snowflake`
  ~24 s, `meek` ~65 s), meldeten `IsTor: true`, luden `.onion`-Seiten mit HTTP
  200, hatten die richtige `transport`-Konfiguration und Status-Prefixes und
  hinterließen nach `down` weder `tor.exe`- noch `lyrebird.exe`-Waisenprozesse.
- **Lokales SOCKS5-/Control-Test-Fixture für Offline- und CI-Tests umgesetzt**
  (`oxyd-tor-fixture` in `oxyd-cli/src/bin/tor_fixture.rs` und
  `tests/tor_offline.py`): Die Fixture-Binary liegt im Test als `tor.exe` in
  einer isolierten `OXYD_TOR_RUNTIME` (mit `OXYD_TOR_NO_DOWNLOAD=1`), spricht
  SOCKS5 (`CONNECT`) und Tor Control mit Cookie-Auth und beantwortet HTTP selbst,
  ohne ausgehende Verbindungen zu öffnen. Lokal unter Windows 11 offline grün
  durchgelaufen (im CI-Workflow `ci.yml` aufgenommen):
  SOCKS5-Erzwingung für `.onion`, `.invalid`-Domain (Proxy-DNS via
  `ATYP=DOMAINNAME`), HTTPS auf 443 und Loopback (`<-loopback>`, Köder-Server
  sieht 0 direkte Verbindungen), `ERR_SOCKS_CONNECTION_FAILED` ohne Fallback,
  WebRTC ohne `srflx`, `tor info`/`tor newnym` und Fail-closed nach Kill
  (`status.closed`, `net::ERR_ABORTED` für HTTP/HTTPS, gesperrte `fetch`/WebSockets,
  Guard-Port bis `down` und danach wieder frei).
- **Zusätzliche Bundle-Transporte und eigene Bridges:**
  - `resolve_transport` (`tor.rs`) liest `ClientTransportPlugin` und `exec`
    (inkl. Binary und Argumenten wie `-registerURL` für `conjure-client.exe`)
    jetzt generisch aus `pluggableTransports` in `pt_config.json`. Neben
    `direct`, `snowflake`, `obfs4` und `meek`/`meek_lite` sind damit auch
    **`webtunnel`** und **`conjure`** über `OXYD_TOR_TRANSPORT` wählbar.
    Pfade mit Leerzeichen funktionieren jetzt ebenfalls (die `exec`-Pfadangabe
    wird wie im Bundle ungequotet mit `/` geschrieben; Tor auf Windows schneidet
    gequotete `exec`-Pfade am Leerzeichen ab, ungequotet startet Windows die
    richtige Binary – live mit `lyrebird.exe` und `conjure-client.exe` geprüft).
  - Neue Variable **`OXYD_TOR_BRIDGES`** übergibt eigene Bridge-Zeilen (durch
    `\n` oder `;` getrennt, mit oder ohne `Bridge `-Präfix), mit strenger
    Prüfung auf passenden Bridge-Typ, Zielangabe und keine Steuerzeichen.
  - **`webtunnel` live auf Windows 11 durch Oxyd grün getestet**
    (`python tests/tor_live.py --transport webtunnel`): Nutzt die offiziellen
    BridgeDB-Default-Bridges aus Tor Projects `/moat/circumvention/defaults`,
    erreicht Bootstrap 100 % in ~8–12 s, `IsTor: true`, Tor Project und
    DuckDuckGo `.onion` mit HTTP 200 und beendet `lyrebird.exe`/`tor.exe` ohne
    Waisen. `OXYD_TOR_BRIDGES` wurde live ebenfalls durch Oxyd bestätigt.
  - **`conjure` verdrahtet, Live-Bootstrap derzeit an Stationsüberlastung:**
    Oxyd startet `conjure-client.exe` korrekt (Status-Prefix `Tor · Conjure ·`,
    eigenes Binary aus der Runtime aktiv) und Tor erreicht `Connected to a
    relay`. Die Conjure-Station antwortet jedoch im Testzeitraum durchgehend
    mit `station is under high load` (in `README.CONJURE.md` bekanntes
    Kapazitätsproblem), sodass kein Bootstrap 100 % erreicht wurde. Nach
    `down` bleiben weder `tor.exe` noch `conjure-client.exe` als Waisen zurück.
- Offen:
  - Prüfung der Brückenmodi unter simulierter/echter DPI-Zensur (getestet wurde
    aus einem unzensierten Netz, Brücken-Adressen waren dort direkt erreichbar).
  - Erneuter Live-Volltest von `conjure` (Bootstrap 100 % + `IsTor` + `.onion`),
    sobald die Conjure-Station nicht mehr mit `high load` antwortet, bzw. mit
    eigener funktionierender Conjure-Bridge per `OXYD_TOR_BRIDGES`.

## 5 · Release und Qualität

**Status: Windows-CI aktiv, Release-Workflow Windows-only.**

- `.github/workflows/ci.yml` baut unter `windows-latest` Release und Bundle,
  führt Unit-/Engine-Tests, Clippy und alle zwölf CI-Python-Tests aus (darunter
  zehn Offline-Browser-/Update-Integrationstests inkl. `tests/import.py`,
  `tests/update.py`, `tests/tor_offline.py` sowie `tests/desktop.py`,
  `tests/relaunch.py` und `tests/dialogs.py` mit sichtbarem Fenster) und prüft
  `cargo audit` auf Windows.
- `.github/workflows/release.yml` ruft für den Release-Commit dieselbe CI auf.
  Erst nach erfolgreichem Windows-Testlauf und `cargo audit` wird das geprüfte
  Bundle ohne Neubau als Installer, Portable ZIP und `SHA256SUMS` verpackt.
  Das Update-Manifest wird mit `OXYD_UPDATE_SIGNING_KEY` per Ed25519 signiert;
  der separate `updates`-Release wird vorgezogen, versionierte Assets bleiben
  unverändert.
  Nur der Veröffentlichungsjob hat Schreibrechte. Ein vorhandener Tag muss
  auf den geprüften Commit zeigen. Nur beim manuellen Start darf ein fehlender
  Tag für diesen Commit angelegt werden. Versionierte Releases werden nicht
  überschrieben; nur der separate `updates`-Kanal wird auf das neue signierte
  Manifest vorgezogen.
- Stand: `0.3.0-beta.1` ist als Pre-Release auf GitHub veröffentlicht
  (Tag `v0.3.0-beta.1` auf `6708331`). Der CI- und Release-Workflow (inkl.
  `cargo audit`, isoliertem Installer-Test und allen Offline-Suiten) ist
  vollständig grün durchgelaufen und hat `oxyd_0.3.0-beta.1_win64_setup.exe`,
  `oxyd_0.3.0-beta.1_win64_portable.zip` und `SHA256SUMS` veröffentlicht; der
  `README.md`-Hinweis zeigt auf das Release. Als Nächstes folgen die offenen
  Sicherheits- und Alltagspunkte aus §2–§4 (Authenticode-Signing,
  mehrtägige Win-11-Erprobung, Tor unter Zensur/Conjure-Wiederholung).
