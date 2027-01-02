# Changelog

## Unreleased

### Signierte manuelle Auto-Updates

- **`oxyd://settings` → Updates:** Manuelle Update-Suche im Hintergrund mit
  sichtbarem Ergebnis und bestätigter Installation. Der Browser-UI-Thread wartet
  nicht auf Netzwerk oder Hashing. Portable Builds werden nicht in den
  Standard-Installationspfad umgeleitet.
- **Ed25519-signierter Update-Kanal:** `oxyd-update-sign` erzeugt das Manifest
  `oxyd.update.v1` mit exakter Windows-Installer-URL, Größe und SHA-256 sowie
  eine 64-Byte-Detached-Signatur. `oxyd-cli update check` prüft Signatur, Schema,
  Semver und Paket und lädt nur neuere Versionen. `oxyd-cli update install`
  verifiziert Manifest und Paket unmittelbar vor dem Installer-Start erneut;
  Downgrades, Fremd-URLs und manipulierte Downloads scheitern fail-closed.
- **Release-Workflow:** Versionierte Installer-/ZIP-Assets bleiben unverändert.
  Ein separater `updates`-Release trägt das jeweils aktuelle signierte Manifest.
  Der private Schlüssel wird als `OXYD_UPDATE_SIGNING_KEY` in GitHub Actions
  erwartet, der öffentliche Schlüssel ist im Client eingebettet.
- **Offline-Test `tests/update.py`:** Erzeugt einen separaten Testschlüssel,
  signiert einen lokalen Installer und prüft Download sowie Manipulationsschutz
  komplett über Loopback ohne externes Netz.

### Von anderem Browser importieren (Edge-artiger Dialog)

- **`oxyd://import` im …-Menü („Von anderem Browser importieren…"):** Dialog
  zum Übernehmen von Lesezeichen, Verlauf und Cookies aus installierten
  Chromium-Browsern (Brave, Chrome, Edge, Vivaldi – nur installierte werden
  angeboten). Lesen und Entschlüsseln läuft in einem Hintergrundthread, das
  Mischen in Oxyds Speicher und das Cookie-Setzen über CEFs CookieManager auf
  dem UI-Thread; die Seite zeigt Fortschritt und Ergebnis (mit Fehlerursache
  pro Datenart) und aktualisiert sich selbst.
- **Lesezeichen und Verlauf voll autonom** direkt aus dem Quellprofil
  (Bookmarks-JSON und History-SQLite liegen unverschlüsselt): Lesezeichen mit
  Ordnerpfaden (Leiste wie in der Quelle, „other" unter `Weitere`, „synced"
  unter `Mobile`, `javascript:` wird übersprungen, die sichtbare Leiste
  aktualisiert sich sofort); Verlauf in den Omnibox-Speicher (max. 200) mit
  denselben Regeln wie Oxyds Verlauf (keine URLs mit Zugangsdaten, keine
  Onion-Adressen).
- **Cookies: zwei Wege, ehrlich unterschieden.** Profil-Schlüssel älterer
  Browser ohne App-Bound (v10) werden autonom über klassisches DPAPI
  entschlüsselt. Seit Chromium 127 ist der Schlüssel app-bound: Der
  Elevation-Service des Quell-Browsers wird per COM aufgerufen – exakt der
  Weg aus Chromiums `app_bound_encryption_win.cc` (`CoCreateInstance` mit
  gepinnten CLSID/IID je Browser-Flavor, `CoSetProxyBlanket` mit
  PKT_PRIVACY/IMPERSONATE/DYNAMIC_CLOAKING, `IElevator::DecryptData`,
  „APPB"-Präfix, BSTR-Rohbytes, v20 = Präfix+Nonce+Chiffre+Tag mit
  AES-256-GCM) – die Pfad-Validierung in `caller_validation.cc` lehnt
  fremde Prozesse aber **by Design** ab (0x8004A007, gegen das echte Brave
  verifiziert): Der Schlüssel ist an den Installationspfad des Quell-Browsers
  gebunden, kein anderer Browser – auch Edge nicht – kann solche Cookies
  autonom übernehmen. Der Dialog erklärt das und bietet den legitimen Weg:
  **Cookie-Export-Datei direkt im Dialog importieren** (native Dateiauswahl,
  Netscape-`cookies.txt` und Cookie-Editor-JSON, automatische Formaterkennung,
  Host-/Domain-Typ, Secure, HttpOnly, SameSite und Ablauf bleiben erhalten;
  Oxyd verschlüsselt mit seinem eigenen Profilschlüssel neu). Brave-typische
  v20-Profile zeigen so den klaren Grund statt stiller Import-Fehler; die
  CLSIDs/IIDs sind pro Browser-Flavor gepinnt (Brave gegen Registry und
  Typelib der installierten `elevation_service.exe` verifiziert:
  IElevatorChrome-Flavor), Vivaldi ohne bekannte GUIDs bietet keine
  Cookie-Entschlüsselung an (im Dialog begründet).
- **Erweiterungen übernehmen (best effort):** Chromium speichert
  installierte Erweiterungen entpackt unter `<profil>/Extensions/<id>/<v>/`;
  der Import kopiert sie nach
  `%LOCALAPPDATA%\Oxyd\extensions\<profil>\…` und registriert sie in
  `%APPDATA%\Oxyd\<profil>.extensions.json`. CEF bietet **keine**
  Load-Extension-API, und im OnBeforeCommandLineProcessing angehängte
  Switches erreichen die Erweiterungs-Initialisierung nicht (nur die
  OS-Kommandozeile des Browserprozesses zählt; beides gegen diese Version
  verifiziert). Oxyd startet sich deshalb beim GUI-Start einmal **unsichtbar
  vor der Fenster-Erstellung** mit `--load-extension` und einem
  Marker-Switch neu; der Nachfolgeprozess wartet zuvor auf das Ende des
  Vorgängers (ProcessSingleton, sonst „Opening in existing browser
  session"). Ende-zu-Ende mit einer MV3-Erweiterung (Service Worker) gegen
  den echten Start verifiziert. Ehrliche Grenzen im Dialog dokumentiert:
  kein Store, keine Toolbar-Buttons/Popups, kein Auto-Update; einfache
  Erweiterungen laufen, komplexe nur teilweise. Headless und private
  Sitzungen laden wie bisher keine Erweiterungen.
- Chromiums History-DB für `chrome://history` wird vom GUI-Import bewusst
  nicht geschrieben (der laufende Prozess hält sie offen); sie mischt
  weiterhin `oxyd-cli import brave` bei geschlossenem Oxyd.
- **Neue Unit-Tests** (u. a. v10/v20-Blob-Roundtrip mit echtem AES-GCM,
  DPAPI-Roundtrip, Netscape-/JSON-Cookie-Export-Parser mit Zeit- und
  Host/Domain-Mapping, Chromium-Bookmarks-Baum, GUID-Parser, Ordner- und
  URL-Filter, Erweiterungs-Erkennung/Übernahme) plus manueller Echttest
  gegen installiertes Brave
  (`cargo test -p oxyd --lib import -- --ignored`, Brave geschlossen).
- `oxyd`: neue Abhängigkeiten `rusqlite` (bundled, Quell-DBs lesen),
  `aes-gcm` und `base64`; `windows-sys` um `Win32_System_Com`, `_Ole`,
  `_Rpc`, `Win32_System_Threading` und `Win32_Security_Cryptography`
  erweitert.

### Profildaten-Import per CLI

- **`oxyd-cli import cookies --file <pfad>`:** Import von Cookie-Exporten im
  Netscape-`cookies.txt`- und Cookie-Editor-JSON-Format per CDP
  (`Storage.setCookies`, Fallback `Network.setCookies`) in ein Oxyd-Profil.
  Der Import startet bei Bedarf eine eigene headless-Sitzung mit dem
  Zielprofil und stoppt sie danach; eine bereits laufende Sitzung wird bei
  passendem Profil übernommen (explizites `--profile` muss passen, sonst
  Verweigerung). Cookies werden nie selbst entschlüsselt – Chromium
  verschlüsselt sie mit dem eigenen Profilschlüssel. Brave-Cookies sind
  app-bound verschlüsselt und brauchen deshalb einen Export aus Brave
  (z. B. „Get cookies.txt LOCALLY" oder Cookie-Editor).
- **`oxyd-cli import brave`:** Lesezeichen und Verlauf direkt aus dem
  installierten Brave-Profil (Standardpfad `%LOCALAPPDATA%\BraveSoftware\...`,
  per `--brave-user-data`/`--brave-profile` konfigurierbar, `--dry-run` zeigt
  nur an). Lesezeichen landen mit Ordnerpfaden in Oxyds Lesezeichenleiste
  (Leiste wie in Brave, „other" unter `Weitere`, „synced" unter `Mobile`,
  `javascript:`-Lesezeichen werden übersprungen), der Verlauf im
  Omnibox-Speicher (max. 200 Einträge, wie im Browser) und in Chromiums
  History-DB für `chrome://history` – mit Originalzeitpunkten und Besuchen,
  dedupliziert per URL. Gleiche Sicherheitsregeln wie im Browser: keine URLs
  mit Zugangsdaten, keine Onion-Adressen, keine überlangen Adressen. Beide
  Browser müssen dafür geschlossen sein; bei explizitem `--brave-user-data`
  entfällt der Brave-Laufzeitcheck (Kopien/Testfixtures).
- **Offline-Test `tests/import.py`** (in der CI aufgenommen): Cookie-Import
  end-to-end gegen einen lokalen HTTP-Server (Persistenz über Sitzungen
  hinweg, Übernahme laufender Sitzungen, Profilwechsel-Schutz, Fehlerfälle),
  Brave-Import aus einem Fixture-Profil (Ordner-Mapping, Safe-URL-Filter,
  Deduplizierung, Probelauf) und die History-DB-Mischung.

### Build

- `oxyd-cli`: neue Abhängigkeit `rusqlite` (bundled) für den
  History-Import; `windows-sys` um `Win32_System_Diagnostics_ToolHelp`
  erweitert (Prozess-Wächter: `import brave` verweigert bei laufendem
  Brave oder Oxyd).

## 0.3.0-beta.1 – 2026-12-25

### Installer und Updates

- **Externes Oxyd-Icon im Bundle und Installer:** Build, Release-Stage,
  Startmenü-/Desktop-Verknüpfungen und Deinstallationseintrag verwenden jetzt
  `oxyd.ico` statt einer eingebetteten EXE-Icon-Ressource. Der SHA-256-Vergleich
  im Build stellt sicher, dass genau das geprüfte Icon ausgeliefert wird.
- **Sauberer Upgrade-Pfad:** Der Inno-Setup-Installer behält den bisherigen
  Installationsordner, schließt laufende Oxyd-Prozesse und entfernt die
  veralteten Dateien `bootstrap.exe`, `bootstrapc.exe` und `oxyd_helper.exe`.
  Profildaten bleiben bei Update und Deinstallation erhalten.
- **Isolierter Installer-Test:** CI und Release-Workflow installieren,
  aktualisieren (inkl. überschriebener `oxyd.dll` und laufender Prozesse) und
  deinstallieren den Installer in einem temporären Benutzerprofil. Der Test
  nutzt eine eigene `AppId`, einen eigenen Namen und deaktivierte
  Shell-Verknüpfungen. Ein echter Upgrade-Pfad von `0.0.0-legacy` auf die aktuelle
  Version prüft Altdateien, laufende Prozesse, externe Icons,
  Deinstallationseintrag und Erhalt beider Profilbereiche.
- **Reproduzierbarerer Build:** Das Bundle wird vor jedem Build sauber neu
  angelegt. Inno Setup ist auf **6.7.4** mit festem SHA-256 gepinnt; der
  Installer installiert strikt nur für den aktuellen Benutzer. `scripts/build-win.ps1`
  unterstützt `-SkipBuild`, `-SkipCefDownload`, eine `.pending`-Sperre bei
  abgebrochenem CEF-Abgleich sowie eine `ProductVersion`-Prüfung von
  `libcef.dll` und kopiert `LICENSE` SHA-256-geprüft nach `target\bundle\`.
- **Release-Readiness-Fixes:**
  - `AppId`-Escaping in `scripts/oxyd.iss` und `scripts/build-installer.ps1`
    auf einfaches `}` am Ende korrigiert (`tests/release_assets.py` angepasst),
    damit die Anwendungs-ID mit `v0.2.0` übereinstimmt (Inno entescapet nur
    `{{`, nicht `}}`).
  - `scripts/build-installer.ps1` prüft im Stage-Check nun alle zentralen
    Laufzeitdateien (`oxyd.exe`, `oxyd.dll`, `oxyd-cli.exe`, `libcef.dll`,
    `icudtl.dat`, `resources.pak`, `locales`, `oxyd.ico`, `LICENSE`).
  - `.github/workflows/release.yml` setzt `--prerelease` für Prerelease-Tags
    (z. B. `0.3.0-beta.1`) und `persist-credentials: false` im `publish`-Job.
  - `oxyd-cli/src/main.rs`: `insert()` wartet vor `Enter` nun begrenzt auf den
    sichtbaren Feld-Commit statt blind 50 ms zu schlafen.
  - Cargo-Paketversion für `oxyd` und `oxyd-cli` auf `0.3.0-beta.1` gesetzt
    (`Cargo.lock` entsprechend aktualisiert).

### Browser und Tor

- **Focus-Startseite, Chrome und Alltags-Verbesserungen:** Überarbeitete
  Focus-Startseite mit echten Arbeitsbereichen und Verlauf, einheitliche
  Tab-Breiten und Anzeige des Startfensters erst nach geladener Startseite;
  dazu Einstellungssuche, verbesserte Fokusführung und Downloadstatus sowie
  Koordination paralleler Tab-Aufrufe und Adblock-Ausnahmen.
- **Zweiter Start aktiviert die laufende Oxyd-Instanz:** CEFs
  `OnAlreadyRunningAppRelaunch` wird jetzt behandelt. Ein zweiter Start über
  Startmenü oder Verknüpfung stellt das bestehende Oxyd-Fenster wieder her und
  öffnet übergebene URLs als Tabs, statt CEFs standardmäßiges Chromium-Fenster
  anzuzeigen. Der neue Offline-Test `tests/relaunch.py` prüft zwei echte Starts
  mit demselben isolierten Profil auf genau diesen Fall.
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

### Windows-Alltag: Dialoge, Berechtigungen, Downloads und Drucken

- **JavaScript-Dialoge frieren Webseiten nicht mehr ein (`win_dialogs.rs`):**
  Unter CEF `RuntimeStyle::ALLOY` hatte Oxyd keine JS-Dialoge – `alert()` ließ
  die Seite dauerhaft einfrieren, ohne dass ein Fenster erschien. Oxyd zeigt
  `alert`/`confirm`/`prompt`/`beforeunload` jetzt mit eigenen nativen
  Win32-Dialogen (in-process über einen eigenen UI-Task nach Return des
  CEF-Handlers, keine PowerShell-Subprozesse) inkl. Anzeige des Ursprungs.
  Schutzmechanismen: max. 5 sichtbare `alert`/`confirm`/`prompt`-Dialoge pro
  10 Sekunden und Browser (Spam-Schleifen werden unterdrückt; `beforeunload`
  regelt Chromium zusätzlich), kein Stapeln modaler Dialoge
  (`ModalGuard`), Generationsverwurf nach `on_reset_dialog_state` mit explizitem,
  doppeltaufrufsicherem `cont()` (sicherer Standardwert) und sauberes
  Weiterreichen von `WM_QUIT` im eigenen Prompt-Fenster. **CEF-Vertrag:** Nach
  jedem normal geschlossenen Dialog ruft CEF intern `DialogClosed` ->
  `CancelDialogs` -> `OnResetDialogState` auf; deshalb wird die Spam-Historie
  dort **nicht** zurückgesetzt. Bei einem echten Reset werden veraltete geplante
  Dialoge verworfen und bereits sichtbare eigene Dialoge gezielt geschlossen –
  `MessageBoxW` mit `MB_OK`/`MB_YESNO` ignoriert `WM_CLOSE`, deshalb wird
  `WM_COMMAND` (`IDOK` bzw. `IDNO`) verwendet. Das Schließen ist an die
  Browser-ID des Dialogs gebunden: Ein Reset in Tab B schließt niemals den
  `beforeunload`-/Permission-Dialog von Tab A (Unit-Test der Browser-ID-Bindung).
  Permission-Prompts unterscheiden `ACCEPT` (Ja), `DENY` (echtes Nein),
  `DISMISS` (Esc/Abbruch) und `IGNORE` (CEF-Reset, ohne Profil-Persistenz).
  Fenster-Schließen mit offenem
  modalem Dialog wird von CEF bis zur Dialogantwort verzögert und danach ohne
  Taskkill-Hänger selbst fortgesetzt (im Test nachgewiesen).
- **Berechtigungen mit nativer Rückfrage statt Endlos-`pending`:**
  `PermissionHandler` (`on_show_permission_prompt` und
  `on_request_media_access_permission`) fragt für Benachrichtigungen, Kamera,
  Mikrofon, Bildschirm, Standort und Zwischenablage per nativem `Ja`/`Nein`-
  Dialog nach (Bezug auf `requesting_origin`). Ja -> `ACCEPT`, echtes Nein ->
  `DENY` (profilspeichernd), Esc/Abbruch -> `DISMISS`, CEF-Reset -> `IGNORE`
  (jeweils ohne ungewollte Persistenz). Ohne Dialog (Headless) bzw. im
  Tor-Modus bei Medienzugriff wird sofort abgelehnt – nichts bleibt ewig
  `pending`.
- **Downloads landen ohne Dialog in `%USERPROFILE%\Downloads`:**
  `on_before_download` übergibt CEF einen expliziten Zielpfad mit
  `show_dialog = 0` statt ins Standard-Temp-Verzeichnis oder einen erzwungenen
  Speichern-Dialog zu laufen. Nur der bereinigte Basisdateiname ohne Pfad wird
  übernommen (Path-Traversal-Schutz), DOS-Gerätenamen (`CON.txt`, `LPT1.pdf` …)
  werden mit `Oxyd-` vorangestellt, die Endung bleibt auch bei langen Namen
  erhalten und bestehende Dateien werden durch Zähler `(1)`, `(2)` … nie
  überschrieben.
- **Drucken (`Strg+P` und `window.print()`) speichert PDF statt leerem Fenster
  oder Einfrieren:** In CEF ist `PrintHandler` für Linux vorgesehen und greift
  unter Windows-Alloy nicht; `host.print()` zeigte dort nur ein leeres
  `#32770`-Fenster, `window.print()` aus JavaScript fror die Seite sogar ein.
  **Strg+P** (Menü und Tastenkürzel) ruft direkt `host.print_to_pdf` nach
  `%USERPROFILE%\Downloads\<host>.pdf` (max. 1× pro 2 s und Browser, mit
  Kollisionszähler und Rückmeldung des Pfads). Für Webseiten-`window.print()`
  installiert Oxyd im `RenderProcessHandler::on_context_created` synchron einen
  Shim in der Hauptwelt **jedes Frames** (inkl. iframes und `about:blank`) – damit
  ist er auch vor Inline-`<script>` im HTML-Head aktiv und keine Ladezeit-Race.
  Er ist nicht überschreibbar und hält Token sowie den nativen `Image`-
  Konstruktor in der Closure. Der Aufruf erzeugt eine unsichtbare Anfrage an
  `oxyd-print://export?token=<128-Bit-Sitzungs-Token>&p=…`; diese wird im
  `RequestHandler` auf dem IO-Thread abgefangen, nur bei `is_navigation == 0`
  und gültigem Token auf den UI-Thread zum **stillen PDF-Export** weitergeleitet
  und immer lokal per `Reject` verworfen – nie Richtung Netz/DNS/Tor. Eine
  lockfreie **15-s-Drosselung greift bereits vor `post_task`**, der Export ist
  zusätzlich auf dem UI-Thread gedrosselt und zeigt **keinen modalen Dialog**:
  Eine Webseite kann daher weder UI-Tasks fluten noch Popup-Spam auslösen; im
  Headless wird `window.print()` ohne PDF-Schreiben verworfen. Direktes Drucken
  über einen Windows-Druckdialog bietet Oxyd damit nicht (PDF extern drucken).

### Tests

- **Neu: `tests/dialogs.py` (offline, in `ci.yml` – insgesamt zehn Python-Tests inkl. `cef_version.py`, `release_assets.py` und `relaunch.py`):**
  Prüft im echten sichtbaren Fenster mit isoliertem `USERPROFILE` und lokalen
  HTTP-Servern auf `127.0.0.1` (`#32770`- und eigene Win32-Fenster, Buttons per
  `BM_CLICK`, Strg+P per fail-closed `SendInput`, Prozessbäume per Win32-
  Toolhelp-Snapshot statt PowerShell): `alert`, `confirm` (OK/Abbrechen),
  `prompt` (Initialtext, Eingabe, Abbrechen), Notification-Berechtigung
  (Ja=`granted`, Nein=`denied` auf getrenntem Origin), Kamera-Anfrage (Nein ->
  `NotAllowedError` ohne Stream bzw. sofortiger Gerätefehler ohne Kamera),
  Download ohne Dialog im isolierten Downloads-Ordner, **Strg+P** -> PDF und
  **`window.print()`** -> stille PDF ohne Einfrieren/Popup (aktiv schon vor
  Inline-`<script>`, auch im iframe, unüberschreibbar, `Image`-Override-Trap
  wird abgefangen; gefälschte `oxyd-print:`-URLs ohne Token erzeugen nichts;
  eine Schleife aus 10 weiteren Aufrufen erzeugt wegen der 15-s-Bremse keine
  zusätzlichen PDFs). Die **Browser-ID-Bindung** des aktiven Dialogs wird per
  Unit-Test geprüft (Reset für Browser B darf Browser As Modal nicht schließen).
  **Alert-Spam** (7 Alerts): Es werden tatsächlich sichtbare
  Dialoge gezählt (max. 5, der Rest läuft ohne weiteres Klicken durch) – der
  Test schlägt fehl, sobald ein sechster Dialog aufgeht. Dazu kommen
  **beforeunload** nach echter CDP-Mausklick-Aktivierung (Abbrechen bleibt, OK
  navigiert), eine eigene Browser-Session für **externe Navigation bei offenem
  Alert** (Load-Deferrer wartet auf OK, dann navigiert alles sauber) sowie
  **Fenster-WM_CLOSE bei offenem Modal** (CEF verzögert stabil und beendet nach
  OK komplett ohne Taskkill/Restprozesse). Im Headless-Teil werden
  nicht-blockierende Antworten für `alert`/`confirm`, `beforeunload` und
  Berechtigungen sowie `window.print()` als No-op ohne PDF-Schreiben geprüft.
  Lokal unter Windows 11 mehrfach hintereinander grün;
  in `.github/workflows/ci.yml` und `AGENTS.md` aufgenommen.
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
- **Weitere Sicherheitshärtungen (Release-Readiness):** `on_load_error`
  (`simple_handler/mod.rs`) HTML-escapet und percent-encodet `failed_url` und
  `error_text` in der `data:`-Fehlerseite; `page_styles_css_for` (`mods.rs`)
  prüft die Symlink-Grenze per `canonicalize` + `starts_with`, und
  `strip_external_imports` filtert zusätzlich Kommentare, Inline-`@import` und
  ersetzt externe `url(...)`-Aufrufe durch `url("data:,")`; Downloads in
  `tor.rs` und `adblock.rs` erzwingen HTTPS auch über Redirects
  (`--proto =https`/`--proto-redir =https`).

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
  - Ergänzt: `tests/cef_version.py` (CEF-Version, Pending-Sperre und SHA-1-Prüfung
    in `build-win.ps1`), `tests/release_assets.py` (Installer-/Release-Verträge),
    `tests/layout.py` (lokal, ohne `SendInput`: 100/125/150-%-Skalierung,
    Größenwechsel und Fokus), `tests/performance.py` (optionaler Benchmark) sowie
    Release-Readiness-Fixes in `tests/research.py` (`import os` und
    standardmäßige Diagnoseausgabe bei `#query`-Timeout) und
    `tests/security.py` (verschärfte WebSocket-Ablehnungsprüfung).
- Release-Workflow ruft `.github/workflows/ci.yml` mit `release_bundle: true`
  auf, verpackt das geprüfte Bundle ohne Neubau als Windows-Installer,
  Portable-ZIP und `SHA256SUMS`, prüft Release-Tag (kein Überschreiben
  bestehender Releases), setzt `--prerelease` für Prerelease-Tags und
  `persist-credentials: false` im `publish`-Job. CEF-Download exakt gepinnt
  und per SHA-1/Größe aus dem offiziellen Buildindex geprüft.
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
