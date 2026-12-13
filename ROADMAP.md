# Oxyd – Roadmap (Entwurf)

Ziel: Oxyd ergänzt die Websuche von der ersten Suchanfrage bis zur überprüfbaren
Antwort. Der Agent plant die Recherche und bewertet Belege. Oxyd liefert ihm
Suchtreffer, bedienbare Seiten und nachvollziehbare Quellen.

## Erster durchgängiger Test: Recherche

Frage: „Welche Linux-Distributionen unterstützt die aktuelle stabile Version
von VS Code offiziell, und welche Mindestversionen nennt Microsoft?“

1. Suchtreffer aus der vorhandenen Websuche als URLs übernehmen. Alternativ
   über die vorhandene DuckDuckGo-Suche in Oxyd starten. Beide Wege führen
   zur gleichen Trefferliste mit Titel, URL, Vorschautext und Herkunft.
2. Relevante Originalquellen in getrennten Headless-Tabs öffnen. Den Inhalt
   lesen, weiterführenden Links folgen und bei Bedarf gezielt nachsuchen.
3. Belegstellen mit finaler URL, Seitentitel, Abschnitt, kurzem Originaltext
   und Abrufzeit erfassen. Suchvorschauen dienen nur zur Auswahl.
4. Der Agent ordnet Belege den Aussagen zu, unterscheidet offizielle
   Unterstützung von technischer Kompatibilität und benennt offene Punkte.

**Abnahme:** Beide Einstiege funktionieren. Jede genannte Versionsgrenze ist
auf einer geöffneten Seite nachprüfbar. Fehlt der Beleg, bleibt die Angabe
offen. Ein lokaler Testfall mit veraltetem Suchsnippet und unerreichbarer
Quelle prüft das Verhalten reproduzierbar.

**Reihenfolge:** Zuerst mit vorhandenem `new`, `read` und `--page` einen
Durchlauf ermöglichen. Als erste neue CLI-Funktion `extract --json` für
Haupttext, Überschriften, Links und Quellenmetadaten ergänzen. Danach
Warten und Interaktion ausbauen. Desktop-Komfort folgt nach der Recherche.

## 1 · Zuverlässig warten und klicken

- Lokale Testseite: verzögert erscheinender Button unterhalb des sichtbaren
  Bereichs, zeitweise verdeckter Button, zwei gleich beschriftete Treffer.
- `wait --selector … --state visible --timeout-ms 5000` ergänzen. Ein gemeinsames
  Zeitlimit für die ganze Aktion; bei Ablauf Fehler mit Ziel und letztem Zustand.
- `click --selector`: eindeutiges Ziel abwarten, in Sicht scrollen, Position
  erneut messen, am Klickpunkt prüfen, welches Element getroffen würde.
  Verdeckte oder deaktivierte Ziele abwarten. Nie blind ein zweites Mal klicken.
- Nach Aktionen kann der Aufrufer per `wait` den erwarteten Folgezustand prüfen.
  Das Ladeereignis allein sagt nichts über nachgeladene Inhalte aus.

**Abnahme:** 20 aufeinanderfolgende Headless-Durchläufe ohne feste Pausen im
Testablauf. Genau ein richtiger Klick pro Erfolgsfall. Bei dauerhaft verdecktem,
fehlendem oder mehrdeutigem Ziel kein Klick und ein eindeutiger Fehler.

## 2 · Seiten für Agenten lesbar machen

- `snapshot --json`: sichtbare Bedienelemente mit Rolle, zugänglichem Namen,
  Zustand und kurzer Referenz ausgeben. Mit normalen HTML-Formularen starten.
- `click --ref e3` und `fill --ref e2 "Text"`: Referenzen an Tab und Dokument
  binden. Nach Navigation oder Elementersatz veraltete Referenzen ablehnen.
- Einheitliche maschinenlesbare Fehler, etwa `timeout`, `ambiguous`, `stale_ref`.

**Abnahme:** Ein Agent kann ein lokales Suchformular ohne CSS-Selektoren,
Koordinaten oder eigenes JavaScript ausfüllen und das Ergebnis auslesen.

## 3 · Desktop und CLI zusammenbringen

- Echtes `oxyd://home` für Adressleiste, CLI und neue Tabs implementieren.
- Tab-Leiste, Strg+T/W/Tab, Links mit neuem Ziel im Tab öffnen.
- Desktop-Fokus und CLI-Ziel explizit unterscheiden; stabile Tab-IDs verwenden.
- Danach Sitzungswiederherstellung, Verlauf und Lesezeichen.

**Abnahme:** Drei Tabs öffnen, per CLI gezielt den Hintergrundtab bedienen,
aktiven Tab schließen und die verbleibenden Tabs nach Neustart wiederfinden.

## 4 · Profile und Datenschutz

- Getrennte Datenverzeichnisse für Desktop und Agenten, optional flüchtige
  Agentenprofile. CLI-Zustand und Prozessverwaltung pro Instanz trennen.
- Netzwerkfilter mit gepflegter Filter-Engine erproben; vor Integration
  Listenkompatibilität, Lizenz, Aktualisierung und Laufzeitkosten prüfen.
- Pro Website Blockierungen anzeigen und Ausnahmen erlauben.

**Abnahme:** Test-Cookies bleiben im jeweiligen Profil. Auf einer lokalen
Testseite wird eine definierte Tracker-Anfrage blockiert und nach einer
Ausnahme wieder zugelassen. CDP bleibt beim normalen Desktop-Start aus.

