# Changelog

## 0.2.0 – noch nicht veröffentlicht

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
