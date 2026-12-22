# Oxyd – Roadmap

Ziel: Oxyd ergänzt die Websuche von der ersten Suchanfrage bis zur überprüfbaren
Antwort. Der Agent plant die Recherche und bewertet Belege. Oxyd liefert ihm
Suchtreffer, bedienbare Seiten und nachvollziehbare Quellen.

**Stand Dezember 2026:** Die Browser-Grundlagen stehen: eigene Oberfläche mit
Tab-Leiste, Sitzungswiederherstellung, Lesezeichen, Profile, private Fenster,
Tor-Modus, Werbeblocker und eine headless CLI für Agenten. Die Roadmap ist
deshalb kein Aufgabenstau mehr, sondern dokumentiert den erreichten Stand und
die nächsten Ausbaustufen.

## Erster durchgängiger Test: Recherche

**Status: umgesetzt.** Der deterministische Offline-Test
`python3 tests/research.py --runs 20` deckt den Ablauf vollständig ab.

Frage: „Welche Linux-Distributionen unterstützt die aktuelle stabile Version
von VS Code offiziell, und welche Mindestversionen nennt Microsoft?“

1. Suchtreffer aus einer vorhandenen Websuche als URLs übernehmen. Alternativ
   über die DuckDuckGo-Suche in Oxyd starten. Beide Wege führen zur gleichen
   Trefferliste mit Titel, URL, Vorschautext und Herkunft.
2. Relevante Originalquellen in getrennten Headless-Tabs öffnen. Den Inhalt
   lesen, weiterführenden Links folgen und bei Bedarf gezielt nachsuchen.
3. Belegstellen mit finaler URL, Seitentitel, DOM-basiertem Abschnitt, kurzem
   Originaltext, Abrufzeit und SHA-256 des sichtbaren Quelltexts über
   `oxyd-cli evidence --text "…" --json` erfassen. Das versionierte Schema
   `oxyd.evidence.v2` enthält zusätzlich Sprache, Kontext und optionalen
   Selektor. `results` liefert Suchtreffer als `oxyd.results.v1`.
   Suchvorschauen dienen nur zur Auswahl.
4. Der Agent ordnet Belege den Aussagen zu, unterscheidet offizielle
   Unterstützung von technischer Kompatibilität und benennt offene Punkte.

**Abnahme:** Beide Einstiege funktionieren. Jede genannte Versionsgrenze ist
auf einer geöffneten Seite nachprüfbar. Fehlt der Beleg, bleibt die Angabe
offen. Der lokale Test verwendet ein veraltetes Suchsnippet, eine unerreichbare
Quelle, einen Redirect, verzögert geladenen Inhalt sowie mehrdeutige und
versteckte Zitate. 20 aufeinanderfolgende Headless-Durchläufe laufen ohne feste
Pausen durch; jeder Erfolgsfall erzeugt genau einen Beleg.

## 1 · Zuverlässig warten und klicken

**Status: funktional umgesetzt.**

- `wait --selector … --timeout-ms 5000` wartet auf ein sichtbares, eindeutiges
  Ziel. `wait`, `click` und `fill` akzeptieren CSS oder Rolle mit optionalem
  exakten Namen.
- `click` misst die Position nach dem Scrollen erneut und prüft den Treffer am
  Klickpunkt. Verdeckte oder deaktivierte Ziele werden abgelehnt beziehungsweise
  abgewartet. Ein zweiter Klick erfolgt nicht blind.
- Nach Aktionen prüft der Aufrufer den Folgezustand mit `wait`; das
  Ladeereignis allein sagt nichts über nachgeladene Inhalte aus.

**Abnahme:** Der Recherche-Test führt 20 headless Durchläufe aus. Bei fehlendem,
verdecktem, deaktiviertem oder mehrdeutigem Ziel entsteht kein falscher Klick.

## 2 · Seiten für Agenten lesbar machen

**Status: auf Rolle/Name-Basis umgesetzt.**

- `snapshot` gibt sichtbare Bedienelemente als JSON mit Rolle, zugänglichem
  Namen, Zustand und Seiten-ID aus.
- `click` und `fill` verwenden dieselben Rollen und Namen; CSS-Selektoren
  bleiben als Alternative verfügbar.
- Fehler sind eindeutig und werden als nicht gefunden, deaktiviert, verdeckt
  oder mehrdeutig beschrieben. `--json-errors` liefert stabile Fehlercodes
  für die automatische Auswertung.

**Abnahme:** Ein Agent kann ein lokales Suchformular ohne Koordinaten oder
eigenes JavaScript ausfüllen und das Ergebnis auslesen. Der Recherche-Test
nutzt dafür `snapshot`, `fill`, `click` und `wait`.

## 3 · Desktop und CLI zusammenbringen

**Status: umgesetzt.**

- `oxyd://home` ist die gemeinsame Startseite für Adressleiste, CLI und neue
  Tabs.
- Tab-Leiste, Strg+T/W/Tab und Links mit neuem Ziel im Tab sind vorhanden.
- Desktop-Fokus und CLI-Ziel sind getrennt; stabile Tab-IDs und `--page`
  erlauben die gezielte Bedienung von Hintergrundtabs.
- Sitzungswiederherstellung, Verlauf und Lesezeichen sind implementiert.

**Abnahme:** Drei Tabs öffnen, per CLI gezielt den Hintergrundtab bedienen,
aktiven Tab schließen und die verbleibenden Tabs nach Neustart wiederfinden.
Der Desktop-Test `bash tests/desktop.sh` prüft diese Zusammenarbeit.

## 4 · Profile und Datenschutz

**Status: umgesetzt.**

- Getrennte Datenverzeichnisse für Desktop und Agenten, optionale flüchtige
  Agentenprofile und CLI-Zustand pro CDP-Instanz sind vorhanden.
- Der eingebaute Werbeblocker filtert Netzwerk- und kosmetische Regeln im
  Browserprozess. Private Sitzungen filtern ebenfalls, Tor-Sitzungen nicht.
- Das Shield zeigt Blockierungen je Seite, die häufigsten blockierten Hosts
  und die Sitzungssumme. Ausnahmen lassen sich pro Website umschalten.
- CDP bleibt beim normalen Desktop-Start aus; auf Unix horcht es nur auf einem
  privaten `0600`-Unix-Socket, nicht auf Loopback.

**Abnahme:** `tests/sessions.py`, `tests/adblock.sh` und
`cargo test -p oxyd --test engine` prüfen Profiltrennung, Proxy-Schutz,
Filterwirkung und Ausnahmen.

## 5 · Browser-UX und Alltag

**Status: Ausbau für v0.2 umgesetzt.**

- Tab-Leiste mit Favicons, Lade- und Pausensymbolen, Mittelklick und
  Umsortieren per Maus oder Tastatur. Die Omnibox wechselt zu offenen Tabs.
- Startseite mit lokalen Schnellzugriffen und „Zuletzt geschlossen“.
  `oxyd://settings` bündelt Suche, Startseite, Akzente, Cookies und Verlauf.
- `oxyd://workspaces` speichert Web-Tabs eines Fensters mit Reihenfolge
  und Auswahl und öffnet sie in einem neuen Fenster.
- „Als Quelle speichern“ übernimmt markierte Textstellen nach denselben
  Regeln wie die CLI. `oxyd://research` zeigt Belege und exportiert Markdown.

**Abnahme:** `tests/desktop.sh` prüft unter anderem die Tab-Reihenfolge,
den Wechsel ohne Neuladen, Arbeitsbereiche und die Übereinstimmung von
Desktop- und CLI-Belegen. `tests/adblock.sh` schaltet die Ausnahme im Shield.

Ladebalken in den Tabs und das aufgewertete Tabs-Menü sind ebenfalls umgesetzt.

## 6 · Qualität und Release

**Status: 0.2.0 veröffentlicht (2026-12-20).** Die Version steht als Tag
`v0.2.0` und über den Release-Workflow auf GitHub Releases bereit: `.deb`
für Ubuntu amd64 sowie Windows-Installer und Portable-ZIP. Die CI führt
Recherche-, Extraktions-, Sitzungs-, Desktop-, Sicherheits-, Editor- und
Werbeblocker-Tests aus. Die lokalen Praxisprüfungen umfassten zusätzlich
native Wayland-Eingaben für Tab-Wechsel, Tab-Verschieben und das
Recherche-Kontextmenü.

Nächste Ausbaustufe: Windows-Portierung von der Beta zur stabilen Nutzung.
Lokale Grün-Prüfung auf einem echten Windows-11-PC (Unit-Tests, Release-Build
über `scripts/build-win.ps1`, `oxyd-cli`-Smoke-Test und Desktop-Fenster) ist
bereits erfolgt; der Offline-Recherchetest läuft ebenfalls unter Windows, und
die Push-CI hat einen eigenen Windows-Job. Die Linux-CI läuft wieder grün.
Offen sind die weitere Desktop-Alltagsprüfung, der Tor-Modus mit `tor.exe`
live unter Windows sowie Code-Signing für die Windows-Pakete.
