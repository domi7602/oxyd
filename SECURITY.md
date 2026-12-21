# Sicherheit in Oxyd

Dieses Dokument beschreibt das Bedrohungsmodell, die wichtigsten
Vertrauensgrenzen und die eingebauten Schutzmaßnahmen. Es richtet sich an
Entwickler, Prüfer und Nutzer, die Oxyd auf einem eigenen Rechner betreiben.

## Unterstützte Version

Sicherheitsupdates betreffen den aktuellen Entwicklungsstand (`main`) und die
jeweils letzte veröffentlichte Version. Oxyd ist ein junger Browser; die
CEF-/Chromium-Laufzeit wird über die Release-Pakete und den lokalen Updater
aktualisiert.

## Bedrohungsmodell

Oxyd schützt **Webseiten davor, auf lokale Daten oder Funktionen zuzugreifen**,
und trennt normale, private und Tor-Sitzungen voneinander. Es schützt **nicht**
vor einem Angreifer, der bereits als derselbe Benutzer auf dem Rechner läuft
oder den Browserprozess selbst kontrolliert.

| Bereich | Vertrauenswürdig? | Grenze |
|---|---|---|
| Webseiten (HTTP/HTTPS, auch in Tabs, Pop-ups, iframes) | nein | Renderer-Sandbox, Same-Origin-Policy, CEF-Netzwerkschicht, interner Navigationsfilter |
| Interne Seiten (`oxyd://…`, Tab-Leiste, Stern, Startseite) | ja | werden nur lokal als `data:`-URLs geladen, kein Remote-Inhalt, CSP `default-src 'none'` |
| Agent-Steuerung (`OXYD_AGENT_PORT`, `--agent-port`) | aus, explizit einzuschalten | privater Unix-Socket (`0600`) auf Unix; Loopback-CDP nur im Nicht-Unix-Fallback |
| Lokaler Benutzeraccount / andere Prozesse derselben UID | nein | kein Schutzziel: gleiche Rechte wie Oxyd selbst |
| Heruntergeladene Filterlisten, Webseiteninhalte | nein | werden geparst, aber nie ausgeführt |
| Installierte Mods / BetterDiscord-Importe | ja (explizite Installation) | dürfen CSS in passende Webseiten einschleusen, aber kein JavaScript in interne Seiten |
| Update-Quellen (Spotify-CDN für CEF, Ubuntu-Archive für Tor, Filter-URLs) | eingeschränkt | HTTPS, Größen-/Prüfsummenprüfung, Tests vor Aktivierung |

## Schutzmaßnahmen

### Prozesse und Sandbox

- Die CEF-Sandbox ist standardmäßig aktiv (`feature = "sandbox"`); Oxyd startet
  weder sich selbst noch Kindprozesse mit `--no-sandbox`.
- Das Paket installiert `chrome-sandbox` als setuid-Helfer (Modus 4755). Der
  lokale Updater ersetzt diesen Helfer nie durch heruntergeladene Dateien,
  sondern verlinkt weiterhin auf den bestehenden Helfer.
- Private Fenster und Tor-Sitzungen laufen in eigenen Prozessen mit eigenem
  temporären Profil, Cache und eigenen Einstellungen. Das temporäre
  Sitzungsverzeichnis wird mit Modus 0700 angelegt und beim Beenden entfernt.
- Oxyd startet externe Helfer (`curl`, `zenity`, `tar`, `tor`, `xdg-open`,
  `gsettings`, PowerShell, Explorer) ohne geerbte Browser-Deskriptoren. Dadurch
  bleiben insbesondere DevTools-Sockets nach einem Absturz nicht in
  Kindprozessen hängen.

### Agent-Steuerung und CDP

- Die Agent-Steuerung ist im normalen Desktop-Start **aus**. Sie wird nur über
  `OXYD_AGENT_PORT=<port>` oder `--agent-port=<port>` aktiviert.
- Auf Unix lauscht der CDP-Endpunkt **nicht** auf TCP. CEF wird ohne
  `--remote-debugging-port` gestartet; ein interner HTTP-/WebSocket-Proxy nutzt
  die in-process DevTools-API von CEF und horcht nur auf
  `$XDG_RUNTIME_DIR/oxyd/cdp-<port>.sock` (ohne `XDG_RUNTIME_DIR` unter
  `$HOME/.cache/oxyd`). Das Verzeichnis ist `0700`, der Socket `0600`.
- Native CEF-Switches `--remote-debugging-port` und `--remote-debugging-pipe`
  werden auf Unix entfernt, damit kein ungeschütztes TCP-Backend entsteht.
- Webinhalt kann den Socket nicht erreichen. Weder `fetch` noch WebSocket-Verbindungen
  zu einer lokalen Adresse führen zum CDP-Endpunkt.
- **Wichtig:** `0600` schützt andere Benutzerkonten, aber nicht Prozesse mit
  derselben UID. Wer den Agent-Socket aktiviert, gibt jedem lokalen Prozess
  desselben Benutzers Vollkontrolle über das laufende Profil. Auf gemeinsam
  genutzten Rechnern bleibt der Agent-Modus daher ein bewusst gewährter
  Vollzugriff.
- Der Nicht-Unix-Fallback (insbesondere Windows Beta) verwendet weiterhin den
  Loopback-CDP-Port und ist damit nicht auf dem Niveau des Unix-Sockets.

### Interne Seiten und Nachrichtenkanäle

- Interne Seiten werden als eingebettete `data:`-URLs geladen. Die
  Content-Security-Policy verbietet standardmäßig alle Ressourcen
  (`default-src 'none'`), erlaubt nur Inline-Skript/Stylesheet und
  `data:`-Bilder; Formulare und Basis-URLs sind gesperrt.
- Interne Aktionen (`oxyd-ui:`) benötigen einen pro Prozess zufälligen
  `ACTION_KEY`, eine echte Benutzer-Geste (`gesture != 0`) und müssen aus dem
  Hauptframe einer passenden internen Seite stammen. Webseiten können solche
  Aktionen daher weder per Link noch per Skript auslösen.
- Der Editor-Message-Router akzeptiert nur Anfragen aus dem Hauptframe einer
  Editor-URL, deren Token zur Anfrage und zur geöffneten Dokumentinstanz passt.
  Webseiten haben keinen Zugriff auf diesen Kanal.

### Privatsphäre und Tor

- Private und Tor-Sitzungen verwenden getrennte Profile und Prozesse.
  Sitzungscookies werden nur gespeichert, wenn die Option ausdrücklich
  aktiviert ist; für private Sitzungen ist sie wirkungslos.
- Der Tor-Modus erzwingt einen SOCKS5-Proxy ohne direkten Fallback, löst DNS
  über den Proxy auf, unterbindet nicht-proxierte WebRTC-UDP-Pfade, deaktiviert
  QUIC, WebGL, Canvas-Auslesen, DNS-Prefetch und Komponenten-Updates und setzt
  die Zeitzone auf UTC. Schlägt die WebRTC-Einschränkung fehl, beendet Oxyd
  den Start.
- Der eingebaute Werbeblocker ist im Tor-Modus aus, um zusätzliche
  Erkennungsflächen zu vermeiden.
- `.onion`-Adressen werden außerhalb des Tor-Modus blockiert. Im Tor-Modus
  werden keine privaten, lokalen oder Datei-URLs über den Schutzmechanismus
  hinaus freigegeben.
- **Grenze:** Oxyd ist kein vollständiger Tor-Browser-Fingerprintschutz. Die
  genauen Einschränkungen und Voraussetzungen stehen in der README.

### Editor

- Der integrierte Editor öffnet ausschließlich Dateien, die der Benutzer
  ausdrücklich öffnet (Kommandozeile, Dateimanager, Adressleiste) und speichert
  nur an den Pfad, der dem Dokument zugeordnet ist bzw. über den nativen
  Speichern-Dialog gewählt wurde.
- Dateien werden als UTF-8 bis 16 MiB gelesen; fehlerhafte Kodierungen sperren
  das Überschreiben. Das Speichern erfolgt atomar über eine eindeutige
  Temp-Datei (`create_new`), `fsync` und `rename`, erhält bestehende
  Dateirechte und prüft vorher, ob die Datei außerhalb von Oxyd verändert wurde.

### Zustandsdateien und Dateisystem

- Browser-Zustand (Sitzung, Verlauf, Lesezeichen, Ordner, Favicons,
  Einstellungen, Zoom, Bibliothek, Mod-Zustand) wird über einen zentralen
  `atomic_write`-Helfer geschrieben: neue Temp-Datei mit `O_EXCL`/`create_new`
  im Zielverzeichnis, Modus `0600` (Unix), `fsync`, anschließender `rename`.
  Vorhandene Temp-Pfade werden nicht wiederverwendet; ein Symlink am Zielpfad
  wird ersetzt, nicht befolgt.
- Zustandsdateien werden vor dem Einlesen größenbegrenzt (`read_bounded`):
  Einstellungen/Fenster 64 KiB, Mod-Zustand 256 KiB, Session 2 MiB,
  Verlauf/Favicons 8 MiB, Lesezeichen/Bibliothek 16 MiB, Mod-Manifest und
  Mod-CSS 256 KiB. Übergroße oder beschädigte Dateien werden verworfen bzw.
  als Fehler gemeldet, nie unbegrenzt in den Speicher geladen.
- Datenverzeichnisse für Profile und temporäre Sitzungen werden mit Modus
  `0700` angelegt. Sitzungsdateien enthalten nur HTTP(S)-URLs ohne
  Zugangsdaten, keine privaten/Tor-Fenster und keine lokalen Pfade.
- Mod-Wallpaper werden nur akzeptiert, wenn der kanonische Pfad innerhalb des
  jeweiligen Mod-Ordners liegt. Symlinks, die aus dem Mod-Ordner
  herausführen, werden abgelehnt; Mod-Ordner selbst müssen echte
  Verzeichnisse sein.

### Mods und Web-Modding

- Mods sind lokale, vom Benutzer installierte Inhalte. `manifest.json` wird
  größenbegrenzt gelesen; Pfade werden auf relative, sichere Bestandteile
  geprüft.
- `page_styles` injiziert vom Benutzer aktivierte CSS-Dateien in passende
  Webseiten. Das ist beabsichtigtes Web-Modding und kann Netzwerkanfragen der
  jeweiligen Seite beeinflussen; installierte Mods sollten deshalb aus
  vertrauenswürdigen Quellen stammen.
- Der BetterDiscord-Import entfernt externe `@import`-URLs und übernimmt die
  Datei als lokalen Mod mit Theme-Farben und angepasstem CSS.

### Updates und Lieferkette

- Tor, Snowflake und libevent werden aus Ubuntu-Paketmetadaten bezogen, gegen
  die dort angegebene SHA-256 geprüft, vor der Aktivierung getestet und nur
  nach erfolgreichem Test ausgetauscht.
- CEF wird über HTTPS vom offiziellen Spotify-Buildindex geladen und gegen
  Größe und SHA-1 aus demselben Index geprüft. Das Archiv wird mit
  `tarfile`-Filter `data` entpackt; `chrome-sandbox` und `oxyd.exe` werden nicht
  aus dem Archiv übernommen. Neue Laufzeiten werden erst nach erfolgreichen
  Tests (`tests/sessions.py`, `tests/desktop.sh`) über den `cef-current`-Symlink
  aktiviert.
- Filterlisten werden ausschließlich per HTTPS geladen, auf Mindestgröße und
  Inhalt validiert und atomar ersetzt.
- **Restrisiko:** CEF-Builds von Spotify sind nicht kryptografisch signiert;
  die Integritätsprüfung ist an TLS und den Buildindex gebunden. Eine
  Kompromittierung des CDN oder ein TLS-Angriff mit vertrauenswürdigem
  Zertifikat ist nicht ausgeschlossen. Künftige Härtung: Pinning von
  SHA-256-Werten bekannter CEF-Versionen und signierte Release-Artefakte.

## Bekannte Grenzen

- Schwachstellen in CEF/Chromium werden mit der Laufzeit übernommen; Oxyd
  ersetzt keine Chromium-Sicherheitsupdates.
- Same-User-Angreifer (Schadsoftware im Benutzerkonto, manipulierte
  `PATH`-Einträge, kompromittierte Mods) liegen außerhalb des Schutzziels.
- Der Agent-Modus ist eine absichtliche lokale Vollkontrolle und muss wie ein
  Debug-Zugang behandelt werden.
- Der Tor-Modus schützt die Netzwerkroute, aber nicht vor vollständigem
  Browser-Fingerprinting.

## Sicherheitslücken melden

Bitte Sicherheitslücken **nicht** als öffentliches Issue melden, sondern über
GitHubs vertrauliche Sicherheitsmeldung („Report a vulnerability“) im
Repository `domi7602/oxyd`. Bitte beschreibe Version, Betriebssystem,
Reproduktionsschritte und mögliche Auswirkungen. Eine Bestätigung und
Einschätzung erfolgt so schnell wie möglich; Fixes werden nach Absprache
veröffentlicht.
