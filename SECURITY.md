# Sicherheit in Oxyd

Dieses Dokument beschreibt das Bedrohungsmodell, die Vertrauensgrenzen und die
Schutzmaßnahmen von Oxyd auf **Windows x64**.

## Unterstützte Version

Sicherheitsupdates betreffen den aktuellen Entwicklungsstand (`main`) und die
letzte veröffentlichte Windows-Version. Die CEF-/Chromium-Laufzeit wird über
neue Release-Pakete (Installer oder Portable-ZIP) aktualisiert.

## Bedrohungsmodell

Oxyd schützt **Webseiten davor, auf lokale Daten oder interne Funktionen
zuzugreifen**, und trennt normale, benannte, private und Tor-Sitzungen
voneinander. Es schützt **nicht** vor einem Angreifer, der bereits als derselbe
Windows-Benutzer auf dem Rechner Code ausführt.

| Bereich | Vertrauenswürdig? | Grenze |
|---|---|---|
| Webseiten (HTTP/HTTPS, Tabs, Pop-ups, iframes) | nein | Chromium-Sandbox (Untrusted/Low-Integrität für Renderer/GPU), Same-Origin-Policy, CEF-Netzwerkschicht, interner Navigationsfilter |
| Interne Seiten (`oxyd://…`, Tab-Leiste, Startseite, Editor) | ja | lokal eingebettete `data:`-Seiten, kein Remote-HTML, CSP `default-src 'none'`, Aktions-Token und Geste |
| Agent-Steuerung (`OXYD_AGENT_PORT`, `--agent-port`) | aus, explizit einzuschalten | Loopback-TCP `127.0.0.1:<port>`; volle Kontrolle für jeden lokalen Prozess |
| Lokaler Windows-Benutzeraccount / gleichberechtigte Prozesse | nein (außerhalb des Schutzziels) | gleiche Rechte und ACL-Rechte wie Oxyd selbst |
| Filterlisten und Mod-Inhalte | geparst, nicht als Browser-JS ausgeführt | Filterregeln werden nur ausgewertet; Mod-CSS wirkt auf passende Webseiten |

## Schutzmaßnahmen und bekannte Lücken

### Prozesse und Renderer-Sandbox

- **CEF-/Chromium-Sandbox ist auf Windows aktiv:** Oxyd nutzt seit CEF M138 das
  von CEF vorgegebene `bootstrap.exe`, das bytegleich als `oxyd.exe` im Bundle
  liegt. `bootstrap.exe` initialisiert die Sandbox-Broker-Dienste, lädt
  `oxyd.dll` und ruft deren Export `RunWinMain(hInstance, cmdLine, nCmdShow,
  sandbox_info, version_info)` auf – sowohl im Browserprozess als auch in jedem
  Kindprozess. Oxyd übergibt `sandbox_info` an `CefExecuteProcess` und
  `CefInitialize` und setzt `no_sandbox = 0` (`no_sandbox = 1` nur als Fallback,
  falls ein Drittanbieter-Host `sandbox_info = null` übergeben würde).
- **`browser_subprocess_path` ist nicht gesetzt:** Browser und alle
  Kindprozesse nutzen dasselbe `oxyd.exe`, wie CEFs Sandbox-Dokumentation für
  Windows vorschreibt. Es gibt keinen separaten unsandboxed Helper-Prozess mehr.
- **Nachweis in CI und lokal (`tests/security.py`):** Der Test prüft an der
  laufenden Instanz, dass kein `oxyd.exe`-Prozess `--no-sandbox` in seiner
  Kommandozeile trägt und dass alle Renderer-Prozesse eine Token-Integritäts-SID
  von `S-1-16-0` (Untrusted) oder `S-1-16-4096` (Low) besitzen (Browserprozess:
  Medium, GPU: Low, Netzwerk-Service: Medium bzw. Untrusted je nach Policy).
- **Grenzen dieses Schutzes:** Die Sandbox schützt vor Angriffen aus kompromittierten
  Renderer-Kindprozessen auf Betriebssystemressourcen. Der Browserprozess selbst
  (Broker, UI) läuft wie bei Chromium üblich mit Medium-Integrität. Die Dateien
  `oxyd.exe` und `oxyd.dll` sind **unsigniert**; CEFs Bootstrap akzeptiert
  beide unsigniert. Ein Angreifer mit Schreibrechten auf den Installationsordner
  gehört zum lokalen Same-User-Modell außerhalb des Schutzziels. Code-Signing
  (und dann zwingend gemeinsame Signatur von EXE und DLL, wie CEFs Bootstrap
  verlangt) ist für die Release-Härtung vorgesehen.
- Private Fenster und Tor-Sitzungen laufen in eigenen Prozessen mit eigenem
  temporären Profil und eigenem Sitzungsverzeichnis unter `%TEMP%`. Beim
  regulären Ende wird das Verzeichnis entfernt (mehrere Aufräumversuche).
  - *Grenze:* Wird der übergeordnete Supervisor-Prozess gewaltsam abgebrochen,
    kann das Browser-Kind unter Windows verwaist weiterlaufen; das
    temporäre Profil wird dann beim nächsten System-Neustart bzw. manuell
    aufgeräumt, nicht sofort.
- Externe Helfer (`curl.exe` für Filterlisten, `powershell.exe` für Dialoge,
  `reg.exe` für das Systemtheme, `tor.exe`) starten ohne Konsolenfenster
  (`CREATE_NO_WINDOW`). `oxyd-cli` startet den Browser mit expliziter
  Win32-Handle-Liste (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`): An den
  Browserprozess werden nur dessen STDIO-Handles vererbt, keine fremden
  Pipe- oder Listen-Handles.

### Agent-Steuerung und CDP

- Die Agent-Steuerung ist im normalen Desktop-Start **aus**. Sie wird über
  `OXYD_AGENT_PORT=<port>` oder `--agent-port=<port>` aktiviert; Port `0` wird
  abgelehnt. Wer direkt native CEF-Switches wie `--remote-debugging-port`
  an `oxyd.exe` übergibt, kann CDP ebenfalls aktivieren.
- CDP lauscht unter Windows auf Loopback-TCP `127.0.0.1:<port>` (CEFs eigener
  DevTools-Server). Es gibt keinen Unix-Socket und keine Socket-ACL: Jeder
  Prozess des lokalen Rechners, der den Port erreicht, hat Vollkontrolle über
  die offenen Tabs und Profile. Den Agent-Modus daher wie einen Debug-Zugang
  behandeln.
- **Schutz gegen Webinhalte (durch `tests/security.py` getestet):**
  - Webseiten können keine WebSocket-Verbindung zum CDP-Endpunkt aufbauen
    (CEFs DevTools-Server weist fremde `Origin`-Header ab).
  - `fetch` von einer Webseite auf `/json/version` wird durch CORS blockiert.
  - `GET` und `POST` auf `/json/new` werden mit HTTP 405 abgelehnt; `PUT`
    aus einer Webseite scheitert am CORS-Preflight (kein CSRF-Tab-Start).
  - Aus Webinhalten ausgelöste Navigationen zu `oxyd-ui:`-Aktions-URLs werden
    verworfen.

### Interne Seiten und Nachrichtenkanäle

- Interne Seiten werden lokal als eingebettete `data:`-URLs geladen. Die
  Content-Security-Policy verbietet externe Ressourcen
  (`default-src 'none'`) und schränkt Formulare sowie Basis-URLs ein.
- Interne Aktionen (`oxyd-ui:`) benötigen einen zufälligen pro Prozess
  erzeugten `ACTION_KEY`, eine echte Benutzer-Geste (`gesture != 0`), den
  Hauptframe und eine passende interne Absenderseite. Vor Ausführung auf dem
  UI-Thread prüft Oxyd Browser-ID und aktuelle URL erneut.
- Der Editor-Message-Router akzeptiert nur Anfragen aus dem Hauptframe einer
  Editor-URL mit passendem Dokument-Token.

### Webseiten-Dialoge, Berechtigungen und lokaler PDF-/Download-Pfad

- Webseiten-Dialoge (`alert`, `confirm`, `prompt`, `beforeunload`) laufen in-process
  über Win32 auf dem UI-Thread (`win_dialogs.rs`), ohne externe PowerShell-Prozesse.
  Gegen Alert-/Confirm-/Prompt-Spam werden höchstens 5 sichtbare JS-Dialoge pro
  10 Sekunden und Browser gezeigt und keine modalen Dialoge gestapelt
  (`beforeunload` regelt Chromium zusätzlich). Im
  Headless-Modus wird nicht blockiert (`alert`/`beforeunload` -> fortfahren,
  `confirm`/`prompt` -> ablehnen/leer, Berechtigungen -> `DENY`/`cancel`).
- Berechtigungen werden explizit abgefragt (`requesting_origin` im Dialogtext);
  `ACCEPT` (Ja) und `DENY` (echtes Nein) sind explizite Nutzerentscheidungen,
  `DISMISS` (Esc/Abbruch) und `IGNORE` (CEF-Reset) werden nicht als dauerhafte
  Entscheidung im Profil gespeichert. Ein Reset schliesst nur den Dialog des
  zugehoerigen Browsers (Browser-ID-Bindung, kein Cross-Tab-Auto-Leave).
  Kamera/Mikrofon/Bildschirm-Zugriff über `on_request_media_access_permission`
  wird im Tor-Modus und im Headless-Modus sofort abgebrochen (`cancel`).
- Downloads übernehmen vom Server nur den bereinigten reinen Dateinamen nach
  `%USERPROFILE%\Downloads` (kein Pfadanteil, keine DOS-Gerätenamen, keine
  Überschreibung vorhandener Dateien durch Kollisionszähler).
- `window.print()` wird auf Webseiten durch einen Shim ersetzt, der synchron in
  `RenderProcessHandler::on_context_created` in der Hauptwelt **jedes Frames**
  (auch iframes/`about:blank`) installiert wird – vor dem ersten Seitenskript.
  Er ist nicht überschreibbar (`writable:false`, `configurable:false`) und hält
  Token sowie den nativen `Image`-Konstruktor nur in der Closure (keine
  entsprechende Eigenschaft auf `window`). Das 128-Bit-Zufallstoken wird pro
  Browserprozess erzeugt und per `on_before_child_process_launch`-Switch an die
  Renderer weitergegeben. `oxyd-print:`-URLs werden grundsätzlich lokal mit
  `Reject` abgebrochen (kein Netz-, DNS- oder Proxy-/Tor-Zugriff); nur
  Nicht-Navigations-Subressourcen (`is_navigation == 0`) mit gültigem Token
  starten den PDF-Export. Die lockfreie 15-s-Drosselung greift bereits auf dem
  IO-Thread **vor** `post_task`, sodass auch eine Webseite mit bekanntem Token
  keine UI-Task-Flut erzeugen kann. Skript-Exporte sind **still** (kein modaler
  Dialog), im Headless wird ohne PDF-Schreiben verworfen. PDFs und Downloads
  schreibt der Browserprozess lokal (gleiche Windows-Benutzerrechte, kein
  Sandbox-Escape). Eine Webseite kann damit begrenzt PDF-Dateien im
  Downloads-Ordner auslösen (max. 1 / 15 s), aber keine Dialog- oder Popup-Sperre.

### Privatsphäre und Tor

- Private und Tor-Sitzungen verwenden getrennte Prozesse und Profile.
  Sitzungscookies werden nur gespeichert, wenn die Option ausdrücklich
  aktiviert ist; für private Sitzungen ist sie wirkungslos.
- Der Tor-Modus erzwingt einen SOCKS5-Proxy ohne direkten Fallback, löst DNS
  über den Proxy auf, unterbindet nicht-proxierte WebRTC-UDP-Pfade, deaktiviert
  QUIC, WebGL, Canvas-Auslesen, DNS-Prefetch und Komponenten-Updates und setzt
  die Zeitzone auf UTC. Schlägt die WebRTC-Einschränkung fehl, beendet Oxyd
  den Start. Bricht `tor.exe` ab, setzt der Supervisor `status.closed` (Oxyd
  verwirft dann HTTP(S)-/WS(S)-Zugriffe in `on_before_browse` und
  `resource_request_handler` mit Cancel) und hält den alten SOCKS-Port bis zum
  Sitzungsende selbst belegt (soweit frei bzw. sobald frei geworden), damit kein
  anderer lokaler Prozess ihn übernehmen kann (Schutz gegen SOCKS-Port-Rebinding).
- Der eingebaute Werbeblocker ist im Tor-Modus aus, um zusätzliche
  Erkennungsflächen zu vermeiden. Private Seiten-Ausnahmen werden nicht in
  `allow.txt` gespeichert.
- `.onion`-Adressen werden außerhalb des Tor-Modus blockiert (`tests/sessions.py`).
- **`tor.exe`-Bezug unter Windows:** Vorhandene `tor.exe` wird im Runtime-Ordner
  (`%LOCALAPPDATA%\Oxyd\runtime` bzw. `OXYD_TOR_RUNTIME`) oder im `PATH` gesucht;
  fehlt sie dort, lädt Oxyd beim Tor-Start automatisch das offizielle Tor Expert
  Bundle 16.0.4 von `dist.torproject.org` (HTTPS) und prüft es vor dem Entpacken
  gegen einen fest im Code gepinnten SHA-256-Hash (gegen die GPG-signierte
  Hashliste von Tor Project verifiziert; Signaturschlüssel-Fingerprint
  `EF6E286DDA85EA2A4BA7DE684E2C6E8793298290`). Der Hash-Schutz verhindert eine
  veränderte Tor-Binary selbst bei kompromittiertem Download-Server; wer keinen
  automatischen Download wünscht, setzt `OXYD_TOR_NO_DOWNLOAD=1` und legt
  `tor.exe` selbst in den Runtime-Ordner oder in den `PATH`. Die SHA-256-Prüfung erfolgt beim
  Download; eine erneute Authenticode-Prüfung bei jedem Start vorhandener
  Dateien führt Oxyd nicht durch (Schreibrechte auf den Runtime-Ordner liegen
  wie bei Oxyds eigenen Binaries im lokalen Same-User-Bedrohungsmodell).
- **Live auf Windows 11 verifiziert (`tests/tor_live.py`, zweiphasig):** Echtes
  `tor.exe` (`0.4.9.18`) verband sich mit dem Tor-Netz (Bootstrap 100 %,
  `IsTor: true` auf `check.torproject.org/api/ip`), `.onion`-Seiten luden mit
  HTTP 200 (Tor Project und DuckDuckGo) und `tor newnym` über Cookie-Auth
  funktionierte. **Phase 1** prüfte das echte Beenden aller laufenden
  `tor.exe`-Prozesse durch `down`. **Phase 2** killte `tor.exe` hart und prüfte:
  Oxyd setzt `status.closed`, bricht frische Navigationen selbst sofort mit
  `net::ERR_ABORTED` ab (statt nur auf Proxy-Timeout zu warten) **und der
  Supervisor-Prozess belegt den alten SOCKS-Port selbst exklusiv**, sodass kein
  fremder Prozess ihn übernehmen kann (Port-Rebinding; 2-s-Dauerprobe auf Fremd-
  `bind` grün). Nach `down` sind alle `tor.exe`-Prozesse der Sitzung beendet und der geblockte
  Port wieder freigegeben.
- **Brückenmodi live auf Windows 11 verifiziert** (`tests/tor_live.py --transport
  obfs4,snowflake,meek`): `obfs4`, `snowflake` und `meek` (`meek_lite`) laufen
  über die eigene `lyrebird.exe` des Bundles mit den Bridges aus `pt_config.json`,
  erreichen Bootstrap 100 % mit `IsTor: true` und laden `.onion`-Seiten mit HTTP
  200. Nach `down` bleiben weder `tor.exe` noch `lyrebird.exe`-Prozesse der
  Runtime zurück (Waisen-Check explizit mitgeprüft).
- **Weitere Transporte und eigene Bridges (`webtunnel`, `conjure`, `OXYD_TOR_BRIDGES`):**
  `webtunnel` ist live durch Oxyd auf Windows 11 grün getestet (100 %, `IsTor:
  true`, `.onion` HTTP 200, keine Waisen). `conjure` nutzt die Bundle-eigene
  `conjure-client.exe` (verbindet sich bis `Connected to a relay`, externe
  Station meldete im Test `station is under high load`, nach `down` keine
  Waisen). `OXYD_TOR_BRIDGES` validiert jede Bridge-Zeile streng gegen den
  gewählten Transport (Typ und Zielangabe, Verbot von Steuerzeichen -> kein
  Einschleusen fremder `torrc`-Direktiven; falsche Einträge führen zum sofortigen
  Startfehler statt still ignoriert zu werden).
- **SOCKS5- und Fail-closed-Erzwingung lokal offline geprüft (im CI-Workflow
  aufgenommen)** (`tests/tor_offline.py` mit `oxyd-tor-fixture` als lokaler
  `tor.exe`, `OXYD_TOR_NO_DOWNLOAD=1`): SOCKS5-Zwang inklusive `ATYP=DOMAINNAME`
  (kein lokales DNS) und HTTPS auf Port 443, Loopback-Bypass-Schutz
  (`<-loopback>` – ein lokaler Köder-HTTP-Server wird nie direkt erreicht),
  kein Direkt-Fallback bei Proxy-Fehlern, Cookie-Auth am Control-Port sowie nach
  hartem Kill der Fixture-`tor.exe` der Fail-closed-Lockdown (`status.closed`,
  `net::ERR_ABORTED` für HTTP/HTTPS, fehlschlagende `fetch`- und sofort
  geschlossene `WebSocket`-Aufrufe ohne eine einzige Verbindung am lokalen
  Köder-Server, und Port-Rebinding-Guard bis `down`). Lokal unter Windows 11
  grün durchgelaufen; in `ci.yml` nach `tests/sessions.py` aufgenommen.
- **Grenze:** Oxyd ist kein Tor Browser und bietet keinen vollständigen
  Fingerprint-Schutz (siehe README/Threat-Model: WebGL/Canvas/TZ-Sperren sind
  Best-Effort-Härtung, kein Ersatz für Tor-Browser). Der Tor-Modus ist Beta.

### Editor

- Der Editor öffnet nur lokal übergeben Dateien und speichert nur an den
  zugeordneten Pfad bzw. den im Windows-Speichern-Dialog gewählten Pfad.
- Dateien werden als UTF-8 bis 16 MiB gelesen; ungültige Kodierungen und
  größere Dateien werden nicht überschrieben. Das Speichern erfolgt atomar über
  eine Temp-Datei, `fsync` und `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`.
- Vor dem Überschreiben prüft Oxyd, ob sich die Datei außerhalb verändert hat.
  Auf Windows werden der Read-Only-Zustand der alten Datei übernommen und die
  Rechte (ACL) der neuen Temp-Datei aus dem Zielverzeichnis vererbt.

### Zustandsdateien und Dateisystem

- Browser-Zustand wird über `atomic_write` geschrieben: neue Temp-Datei mit
  `create_new` im Zielverzeichnis, `sync_all`, `rename`. Ein Symlink am
  Zielpfad wird durch die neue Datei ersetzt, nicht befolgt.
- Zugriffsschutz unter Windows: Zustandsdateien liegen unter
  `%APPDATA%\Oxyd` (Verlauf, Lesezeichen, Einstellungen, Bibliothek) und
  `%LOCALAPPDATA%\Oxyd` (CEF-Profile, Filter, Mods). Die ACLs dieser
  benutzereigenen Profilordner schützen sie vor anderen Benutzerkonten; ein
  Linux-artiges `0600` existiert unter Windows nicht. Andere Prozesse des
  **gleichen** Benutzers können die Dateien weiterhin lesen.
- Zustandsdateien werden größenbegrenzt (`read_bounded`) gelesen; übergroße
  oder kaputte Dateien führen zu sicheren Defaults bzw. Fehlermeldungen.
- Mod-Wallpaper werden nur akzeptiert, wenn der kanonische Pfad innerhalb des
  Mod-Ordners liegt; aus dem Ordner führende Symlinks werden abgelehnt.

### Updates und Lieferkette

- Windows-Pakete werden in GitHub Actions gebaut (`release.yml`) und enthalten
  `oxyd.exe` (CEFs `bootstrap.exe`), `oxyd.dll` (Oxyd-Clientbibliothek) und
  `oxyd-cli.exe` sowie die CEF-Laufzeitdateien (`libcef.dll`, `chrome_elf.dll`
  usw.). Installer und Portable sind aktuell **nicht code-signiert**
  (SmartScreen-Warnung beim ersten Start).
- Beim lokalen Build (`scripts/build-win.ps1`) und im Release-Workflow lädt
  der Build CEF exakt in der Version aus `oxyd/Cargo.toml` per HTTPS vom
  Spotify-CDN und prüft SHA-1 und Größe gegen `index.json`.
- Filterlisten lädt der Browser selbst per HTTPS (`curl.exe` mit
  `--proto =https`) im Hintergrund nach; Listen werden auf Inhalt validiert und
  über eine Temp-Datei ersetzt. Im Offline-Testbetrieb nutzen Tests lokale
  Platzhalterdateien und rufen nichts aus dem Netz.
- **Signierter Auto-Update-Pfad:** Der Client lädt `update.json` und eine
  64-Byte-Detached-Signatur aus dem separaten GitHub-Release `updates`. Die
  Signatur wird mit dem im Client eingebetteten Ed25519-Schlüssel geprüft, bevor
  Schema, Semver, exakte Windows-Release-URL, Paketgröße und SHA-256 akzeptiert
  werden. Downgrades und identische Versionen werden nicht angeboten. Der
  Installer wird vor dem Start erneut geprüft und nur nach manueller Bestätigung
  aus einer installierten Version gestartet; portable Builds werden nicht in den
  Standard-Installationspfad umgeleitet. Versionierte Release-Assets bleiben
  unverändert, nur der signierte `updates`-Zeiger wird vorgezogen. Der private
  Schlüssel liegt ausschließlich als `OXYD_UPDATE_SIGNING_KEY` in GitHub Actions;
  `OXYD_UPDATE_MANIFEST_URL` und `OXYD_UPDATE_PUBLIC_KEY` dienen ausschließlich
  Offline-Tests mit Loopback-Fixtures und dürfen produktiv nicht gesetzt sein.
  Der normale Build ignoriert beide Variablen vollständig; nur ein separater
  Testbuild mit Cargo-Feature `update-test` wertet sie aus.
- **Restrisiko:** SHA-1 und Größe stammen aus demselben HTTPS-Index wie der
  Download. Kompromittierung des CDNs oder ein TLS-Angriff mit gültigem
  Zertifikat sind nicht ausgeschlossen. Manuell heruntergeladene Windows-Pakete
  sind wegen fehlendem Authenticode weiterhin nicht kryptografisch dem
  Herausgeber zugeordnet; der Ed25519-Signaturschlüssel schützt dagegen den
  Auto-Update-Kanal unabhängig vom Download-Server.

## Bekannte Grenzen (Zusammenfassung)

- Kein Code-Signing der Windows-Pakete (`bootstrap.exe` und `oxyd.dll` beide
  unsigniert); Chromium-Sicherheitslücken bleiben
  bis zum nächsten Oxyd-Release im Browser.
- Gleichberechtigte lokale Prozesse (Schadsoftware im Benutzerkonto,
  manipulierte `PATH`-Einträge) liegen außerhalb des Schutzziels.
- Der Agent-Modus öffnet CDP auf Loopback ohne Socket-ACL.

## Sicherheitslücken melden

Bitte Sicherheitslücken **nicht** als öffentliches Issue melden, sondern über
GitHubs vertrauliche Sicherheitsmeldung („Report a vulnerability“) im
Repository `domi7602/oxyd`. Bitte Version, Windows-Version,
Reproduktionsschritte und Auswirkungen beschreiben.
