# Oxyd – Grafikplan (Entwurf)

> Hinweis: historischer Entwurf aus der frühen Projektphase (Linux/GTK). Oxyd ist inzwischen Windows-only; System-Hell/Dunkel kommt unter Windows aus der Registry.

Ziel: Oxyd soll nicht nur funktionieren, sondern wie ein ruhiger, moderner
Linux-Browser aussehen und sich in die Desktop-Umgebung einfügen. Der Plan
ordnet, was heute steht, welche visuellen Defizite das sind und in welcher
Reihenfolge wir sie angehen.

## Stand

P0 ist grundlegend umgesetzt (Dezember 2026): Design-Tokens in
`oxyd/src/shared/theme.rs`, Erkennung von Hell/Dunkel (System + `OXYD_THEME`),
Icon-Varianten unter `resources/icons/light/` mit `scripts/make-icons.py` und
die Verkabelung in Toolbar, Menüs, Lesezeichenleiste, Fenster und Startseite.
Das native Adressfeld übernimmt die Oxyd-Palette über die CEF-Theme-Farben.

## Leitprinzipien

1. **Weniger ist mehr.** Eine Adressleiste, eine Tab-Leiste, klare Zustände.
   Keine Doppelung von Elementen, die der Fenstermanager bereits liefert.
2. **Zuerst Struktur, dann Schmuck.** Tab-Leiste und eine konsistente
   Token-Ebene vor einzelnen Hover-Effekten.
3. **System statt Zwang.** Hell/Dunkel folgt dem System und dem GTK-Thema;
   Oxyds eigene Akzente bleiben erhalten, überlagern sie aber nicht.
4. **Ein Design-System.** Farben, Abstände, Radien, Iconstil und
   Bewegung kommen aus einer gemeinsamen Quelle, nicht aus Einzelabfragen.
5. **Zustände sichtbar.** Laden, blockiert, privat, Tor, Fehler und
   deaktivierte Aktionen sind sofort erkennbar.
6. **Tastatur und Screenreader.** Jede sichtbare Aktion bleibt erreichbar,
   Fokus ist sichtbar, Kontraste halten WCAG AA.

## Ausgangslage vor P0 (Dezember 2026)

Die folgenden Punkte beschreiben den Stand vor den unten dokumentierten
Maßnahmen; der aktuelle Umsetzungsstand steht bei P0–P3.

- Fenster: nativer WM-Rahmen mit Titelleiste (Titel = Seitentitel), darunter
  die eigene Toolbar. Diese Fläche ist damit doppelt belegt.
- Toolbar (`oxyd/src/shared/chrome.rs`): eine horizontale Box mit Zurück,
  Vorwärts, Neuladen, Startseite, Adressfeld (flex), Lesezeichen-Stern,
  Neu, Tabs, Menü. Farben teils hart kodiert (`#242424`, Menü `#222429`).
- Tabs: keine sichtbare Tab-Leiste. Offene Tabs leben in einem Menü
  (`chrome.rs`, `menu()`), Tab-Favicons und Ladezustände fehlen dort.
- Adressfeld: reines `Textfield`. Kein Favigon/Schloss, keine
  URL-Hervorhebung, kein Ladebalken, keine Vorschlagsliste, kein
  Unterscheiden von Suche und URL.
- Feedback: Werbeblocker-Zähler und Tor-Status stehen nur im Menü bzw. in
  einer Badge, die nur in privaten Sitzungen erscheint.
- Startseite (`oxyd/resources/home.html`): HTML/CSS, zentriertes Suchfeld,
  dunkler Verlauf, Akzentvarianten (`cool`, `tor`, `blank`). Das ist die
  einzige Fläche mit echtem Design – und sie sieht auch gut aus.
- Theme: `on_theme_changed` setzt nur eine Button-Farbe. Es gibt keine
  Systemerkennung Hell/Dunkel; Menüs und Panels sind dunkel im Code,
  unabhängig vom GTK-Thema.
- Icons: zehn PNGs (`back`, `forward`, `reload`, `home`, `star`, `saved`,
  `new`, `tabs`, `menu`, `blue`), teils nur eine Dichte.
- Fenstergröße: 1200×800, Position/Größe wird nicht gemerkt.

### Technische Grenzen (cef-rs 158)

- Native Oberflächen bestehen aus `Panel`/`BoxLayout`, `LabelButton`,
  `Textfield`, `Image`. CSS gibt es dort nicht; Styling läuft über
  Hintergrundfarben, Insets, Abstände, Tooltips und `set_theme_color`.
- Bilder werden als PNG über `image.add_png` geladen – keine SVGs in der
  Toolbar.
- Die Titelleiste lässt sich mit dem aktuellen cef-rs nicht ausblenden
  (kein `set_title_bar_enabled`). Eigenes Chrome (Client-Side Decorations)
  ist deshalb nicht ohne CEF-Anpassung oder einen Framework-Patch machbar.
- Menüs werden nativ gezeichnet; `MenuColorType` wirkt nur auf einzelne
  Einträge, nicht auf die komplette native Optik.
- `Textfield::apply_text_color` eignet sich im Linux-Build nicht für die
  Grundfarbe. `Window::set_theme_color` setzt Text, Platzhalter, Hintergrund,
  Auswahl und Fokus gemeinsam, auch bei abweichendem GTK-Thema.

## Maßnahmen

### P0 · Fundament (S)

Ziel: konsistente Basis, ohne derzeitige Funktion zu ändern.

- **Design-Tokens anlegen:** eine Rust-Konstanten- oder Modul-Ebene mit
  Farben (Hintergrund, Fläche, Rand, Text, Text gedämpft, Akzent, Erfolg,
  Warnung, Gefahr), Radien, Insets, Icongrößen und Abstandsschritten.
  Betroffen: neues `oxyd/src/shared/theme.rs`, `chrome.rs`, `simple_app.rs`.
- **Thema um Hell/Dunkel erweitern:** System-/GTK-Thema erkennen und
  `theme_changed` konsequent an Panel, Textfield, Menüs und Fenster
  durchreichen. Hartkodierte Menüfarben durch Token-Variablen ersetzen.
- **Icon-Baseline:** bestehende Icons auf einen einheitlichen Stil
  (Stroke, Raster, Padding) prüfen und als PNG-Sätze für 1×/2×/3×
  bereitstellen. Fehlende Zustände (ausgewählt, deaktiviert, privat)
  ergänzen.
- **Abnahme:** Oxyd wirkt in heller und dunkler GTK-Umgebung konsistent;
  Tab-Leiste, Stern und Lesezeichenleiste beziehen ihre Farben aus `theme.rs`.
  Das Adressfeld bleibt nativ; Icon-Varianten gibt es für 2×, weitere
  Dichten folgen mit P2.

### P1 · Struktur: echte Tab-Leiste (L)

**Stand:** Tab-Leiste umgesetzt (Dezember 2026). Eine interne BrowserView
(`chrome/tabs.rs`, `resources/tabs.html`) zeigt Titel, Favicons, Lade- und
Pausensymbol, Schließen-Button und „+“. Ziehen und Strg+Umschalt+BildAuf/BildAb
ändern die Reihenfolge, ohne den aktiven Browser auszutauschen. Bei vielen
Tabs scrollt die Leiste horizontal. Der Tabs-Button öffnet ausserdem einen
Umschalter (`chrome/tabs_menu.rs`, `resources/tabs-menu.html`) mit Favicons,
Host-/URL-Vorschau, Zustands-Badges, Suche, Tastatursteuerung und Tab-Aktionen.
Neue Tabs gleiten kurz ein, geschlossene kollapieren weich, ladende Tabs zeigen
einen Fortschrittsbalken am unteren Rand und der aktive Tab trägt eine
Akzentlinie mit Glow und Flossenkanten (Dezember 2026; `prefers-reduced-motion`
schaltet die Animationen ab).
Offen: Favicon in der nativen Titelleiste.

Ziel: das größte strukturelle und visuelle Upgrade – deckt Roadmap-Abschnitt 3
(zusammen mit Session-Wiederherstellung).

- **Tab-Streifen über der Adressleiste** (Roadmap §3): Segmentleiste mit
  Favicon, Titel, Ladeindikator und Schließen-Button; aktiver Tab farblich
  abgehoben; inaktive Tabs gedämpft.
- **Interaktion:** Klick zum Aktivieren, Mittelklick/`Strg+W` schließt,
  Ziehen zum Umsortieren und „Neuer Tab“-Button am Rand. Die Leiste bleibt
  auch bei einem einzelnen Tab sichtbar.
- **Tabs-Menü als Auswahlhilfe behalten**, aber mit Favicons, Vorschautext
  und Kennzeichnung pausierter Tabs aufwerten.
- **Fenster-Titel:** aktiven Tab-Titel und Favicon in der nativen Titelleiste
  spiegeln, damit die Doppel-Leiste sinnvoll gefüllt ist.
- **Betroffen:** `chrome.rs` (Layout, `Ui`), `shared/session.rs`
  (Sitzungsdaten), `resources/icons/*`, ggf. `home.html`.
- **Abnahme:** Drei Tabs lassen sich visuell unterscheiden, gezielt
  aktivieren und schließen; der aktive Tab ist auch nach Neustart wieder
  findbar; die Leiste passt ohne Scrollen bis ~10 Tabs und kippt danach in
  eine kompakte Ansicht.

### P2 · Adressfeld und Seitenfeedback (M)

**Stand:** Teilweise umgesetzt (Dezember 2026) – Brave-artige Kopfzeile mit
zentraler Omnibox, Lesezeichen-Button links, Schloss-Indikator in der
Adressleiste (HTTPS grün, HTTP rot) und Shield mit kompaktem
Werbeblocker-Zähler rechts. Das Shield zeigt pro Tab die Blockierungen der
Seite, häufige Hosts, Sitzungssumme und die Ausnahme für die Website.
Reload wechselt während des Ladens zum Stopp-Button. Der Fortschrittsbalken
am unteren Rand der Lesezeichenleiste folgt dem aktiven Tab. Die Omnibox hat ein
Vorschlags-Dropdown aus Verlauf, Lesezeichen und offenen Tabs inklusive
Tastaturnavigation und direktem Tab-Wechsel. Die Lesezeichenleiste unterstützt
Favicons aus dem Sitzungscache, Drag-and-drop und ein natives Kontextmenü.
Offen: Favicon sowie Host-/Pfad-Hervorhebung
im Textfeld (cef-rs-Grenze).

- **Adressfeld-Design:** Favicon/Schloss links, Host in kräftigerer Farbe,
  Pfad gedämpft; Sicherheitsfarbe bei HTTP; Reload wird zum Stopp-Icon
  während des Ladens; Fokus-Ring und dezenter Übergang.
- **Vorschläge:** kleines Dropdown aus Verlauf und Lesezeichen, filterbar,
  mit Tastaturnavigation; Treffer hervorheben.
- **Status-Badges in der Toolbar:** Werbeblocker-Zähler und Tor-/Privat-Status
  dauerhaft sichtbar (Tooltip mit Details), nicht nur im Menü.
- **Lesezeichenleiste:** interne CEF-Overlay-Fläche ohne sichtbares
  Eingabefeld; URLs lassen sich aus der Adressleiste hineinziehen, vom
  Lesezeichen-Icon herausziehen und per Rechtsklick-Menü umbenennen, bearbeiten,
  kopieren oder löschen.
- **Ladeverlauf:** schmaler Fortschrittsbalken unter der Toolbar oder als
  Füllung im Reload-Button.
- **Abnahme:** Beim Navigieren sind Laden, Blockieren und Sicherheitszustand
  sofort lesbar; die Adressleiste zeigt nie eine irreführende URL.

### P3 · Startseite und Identität (M)

**Stand:** Die Startseite kombiniert Suche, lokale Schnellzugriffe und
„Zuletzt geschlossen“. Das eingebettete Bergpanorama passt sich an Thema und
Akzentfarbe an und entfällt bei leerer Startseite. Das Tageszeit-Panorama
(Dezember 2026) wählt Morgengrauen, Tag, Abendrot oder Nacht nach der lokalen
Uhrzeit, wandert Sonne und Mond entlang des Horizonts, zeigt nachts Sterne und
verstärkt die Abendglut; unter Einstellungen lässt sich eine feste Szene wählen.
Einzelne Websites lassen sich für die Sitzung ausblenden.
Private Fenster zeigen den Modus statt persönlicher Links. Die internen Seiten
für Einstellungen, Arbeitsbereiche und Recherche haben eine gemeinsame
Navigation und passen sich hellen, dunklen und schmalen Fenstern an.

- **Startseite erweitern:** Speed-Dial mit Top-Seiten (Favicons, entfernen),
  Bereich „Zuletzt geschlossen“, Hinweis bei privater/Tor-Sitzung; optional
  DSGVO-freundliche Widgets (Uhr/Wetter nur als explizite Wahl).
- **Identität:** eigenes Wortmarke-Icon in Titelleiste und Startseite;
  Animationen dezent (200–300 ms), `prefers-reduced-motion` respektieren.
- **Abnahme:** Die Startseite fühlt sich wie Teil desselben Systems an,
  funktioniert auf schmalen Fenstern und im Hell/Dunkel-Wechsel.

### P4 · Integrierter Dateibearbeitung (M)

**Stand:** Umgesetzt (Dezember 2026). Lokale `.md`-, `.markdown`- und `.txt`-
Dateien werden in einer internen Editor-Seite geöffnet. Die Oberfläche nutzt
dieselben Design-Tokens wie Startseite und Einstellungen, bietet eine
Markdown-/Textvorschau und zeigt Dateiname, Pfad, Zeilen, Zeichen sowie den
Speicherstatus. Speichern läuft über den CEF-Message-Router; Token- und
Frameprüfung verhindern Schreibzugriff durch Webseiten. Lese- und Kodierungsfehler
sind sichtbar und sperren das Überschreiben der Originaldatei.

- **Dateitypen:** UTF-8-basierte Markdown- und Textdateien bis 16 MiB; CRLF bleibt erhalten.
- **Speichern:** Strg+S, Strg+Umschalt+S und systemeigener „Speichern unter“-Dialog.
  Der Schreibvorgang ist atomar; externe Dateiänderungen werden als Konflikt gemeldet.
- **Vorschau:** Strg+E schaltet zwischen Editor und Vorschau um; Escape kehrt zurück.
- **Änderungsschutz:** Schließen, Reload und Navigieren werden bei ungespeicherten
  Inhalten bestätigt; ein laufender Speichervorgang sperrt die Eingabe. Verlassene
  Editoren bleiben über die Browser-History erreichbar.
- **Abnahme:** Markdown und Text lassen sich öffnen, bearbeiten, speichern und in
  der Vorschau prüfen. Große Inhalte bleiben vollständig; fehlerhafte Dateien werden
  nicht zerstört.

### Später · Fenster-Chrome (XL, riskant)

- Prüfen, ob cef-rs einen Schalter für eine rahmene Titelleiste bzw. eigene
  Fensterdekoration erhalten kann. Ohne das bleibt die native Titelleiste
  der sauberste Weg – sie liefert Schatten, Snapping und Fensterverwaltung.

## Reihenfolge und Aufwand

| Phase | Inhalt | Aufwand | Abhängigkeit |
|---|---|---|---|
| P0 | Tokens, Hell/Dunkel, Icon-Baseline | S | – |
| P1 | Tab-Leiste | L | P0 |
| P2 | Adressfeld, Badges, Ladebalken | M | P0, teils P1 |
| P3 | Startseite, Identität | M | P0 |
| P4 | Integrierter Dateibearbeitung | M | P0, P3 |
| – | Fenster-Chrome | XL | CEF-Anpassung |

Empfohlen: **P0 → P1 → P2/P3 → P4**. P0 und P2/P3 sind weitgehend unabhängig;
P1 ist das sichtbarste Ergebnis und baut auf P0 auf.

## Offene Entscheidungen

1. Native Titelleiste behalten oder später eigene Fensterdekoration?
2. Tab-Leiste immer sichtbar oder nur ab zwei Tabs? → Entschieden: immer sichtbar.
3. Startseite → Entschieden: Schnellzugriffe, wahlweise nur Suche oder leer.
4. Eigene Icon-Bibliothek (z. B. Lucide/Phosphor) vs. eigene Zeichnung?

## Risiken

- cef-rs begrenzt native Oberflächen stark; ganz neue Widgets bedeuten
  ggf. eigene `View`-Delegates oder HTML-Overlays.
- Wayland und X11 können sich in Rahmen, Skalierung und Fokus
  unterscheiden – jede Phase muss auf beiden laufen.
- Animationen und Transparenzen kosten GPU/CPU; Oxyd will ruhig bleiben.
