#!/usr/bin/env python3
"""Zeichnet die Omnibox-Kategorie-Icons (Uhr, Globus, X) ohne Pillow.

Die anderen Icons entstehen mit ``scripts/make-icons.py`` (Pillow +
rsvg-convert). Diese drei kleinen Line-Icons brauchen keine neue
Werkzeugkette: Sie werden direkt als 40x40-RGBA-PNG gerendert (4x
Supersampling, weiche Kanten ueber Abstandsgleichungen) und liegen
wie ueblich in ``oxyd/resources/icons/`` (helle Linien) sowie in
``icons/light/`` (dunkle Linien fuer das helle Thema).

Aufruf:
    python3 scripts/make-omnibox-icons.py
"""

import math
import struct
import zlib
from pathlib import Path

ICONS = Path(__file__).resolve().parents[1] / "oxyd" / "resources" / "icons"
SIZE = 40
SCALE = 4
# Farben wie in scripts/make-icons.py.
INK = (60, 66, 76)
PAPER = (238, 240, 246)


def _new_canvas():
    s = SIZE * SCALE
    # [y][x] = (r, g, b, a) mit premultiplied Alpha wird nicht gebraucht:
    # Wir sammeln Abdeckung und faerben am Ende.
    return [[0.0] * s for _ in range(s)]


def _coverage_circle(canvas, cx, cy, r, feather=1.0):
    s = SIZE * SCALE
    x0, x1 = max(0, int(cx - r - feather)), min(s, int(cx + r + feather) + 1)
    y0, y1 = max(0, int(cy - r - feather)), min(s, int(cy + r + feather) + 1)
    for y in range(y0, y1):
        for x in range(x0, x1):
            d = math.hypot(x + 0.5 - cx, y + 0.5 - cy)
            a = min(1.0, max(0.0, (r + feather / 2 - d) / feather))
            if a > canvas[y][x]:
                canvas[y][x] = a


def _coverage_ring(canvas, cx, cy, r, width, feather=1.0):
    s = SIZE * SCALE
    reach = r + width / 2 + feather
    x0, x1 = max(0, int(cx - reach)), min(s, int(cx + reach) + 1)
    y0, y1 = max(0, int(cy - reach)), min(s, int(cy + reach) + 1)
    inner = r - width / 2
    for y in range(y0, y1):
        for x in range(x0, x1):
            d = math.hypot(x + 0.5 - cx, y + 0.5 - cy)
            if d <= inner:
                continue
            a = min(1.0, max(0.0, (reach - d) / feather))
            if a > canvas[y][x]:
                canvas[y][x] = a


def _coverage_segment(canvas, x1, y1, x2, y2, width, feather=1.0):
    s = SIZE * SCALE
    r = width / 2
    reach = r + feather
    x0 = max(0, int(min(x1, x2) - reach))
    x1c = min(s, int(max(x1, x2) + reach) + 1)
    y0 = max(0, int(min(y1, y2) - reach))
    y1c = min(s, int(max(y1, y2) + reach) + 1)
    dx, dy = x2 - x1, y2 - y1
    length_sq = dx * dx + dy * dy
    for y in range(y0, y1c):
        for x in range(x0, x1c):
            if length_sq == 0:
                d = math.hypot(x + 0.5 - x1, y + 0.5 - y1)
            else:
                t = ((x + 0.5 - x1) * dx + (y + 0.5 - y1) * dy) / length_sq
                t = min(1.0, max(0.0, t))
                px, py = x1 + t * dx, y1 + t * dy
                d = math.hypot(x + 0.5 - px, y + 0.5 - py)
            if d <= r:
                a = 1.0
            else:
                a = min(1.0, max(0.0, (reach - d) / feather))
            if a > canvas[y][x]:
                canvas[y][x] = a


def _stroke(canvas, width_units=3):
    """Zeichnet die gesammelte Abdeckung als Linie der gegebenen Staerke."""
    # Die Form-Funktionen fuellen direkt mit der Linienstaerke; dieser
    # Hook bleibt fuer spaetere Varianten.
    return width_units


def _save(canvas, path, rgb):
    s = SIZE * SCALE
    # Box-Downsample SCALE x SCALE -> SIZE.
    rows = []
    for y in range(SIZE):
        row = bytearray()
        for x in range(SIZE):
            acc = 0.0
            for sy in range(SCALE):
                for sx in range(SCALE):
                    acc += canvas[y * SCALE + sy][x * SCALE + sx]
            a = acc / (SCALE * SCALE)
            a = min(1.0, max(0.0, a))
            # Nicht-premultiplied: Farbe konstant, Alpha abgedeckt.
            row.extend((rgb[0], rgb[1], rgb[2], int(round(a * 255))))
        rows.append(bytes(row))

    raw = b"".join(b"\x00" + row for row in rows)

    def chunk(kind, data):
        return (
            struct.pack(">I", len(data))
            + kind
            + data
            + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
        )

    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )
    path.write_bytes(png)
    print(f"{path.relative_to(ICONS.parent)} ({SIZE}x{SIZE})")


def draw_clock(rgb, target):
    s = SCALE
    canvas = _new_canvas()
    cx, cy, r = 20 * s, 20 * s, 12 * s
    _coverage_ring(canvas, cx, cy, r, 3 * s)
    # Zeiger: 12-Uhr- und 4-Uhr-Richtung, mit runden Enden.
    _coverage_segment(canvas, cx, cy, cx, cy - 6.5 * s, 3 * s)
    _coverage_circle(canvas, cx, cy - 6.5 * s, 1.5 * s)
    _coverage_segment(canvas, cx, cy, cx + 5 * s, cy + 3.5 * s, 3 * s)
    _coverage_circle(canvas, cx + 5 * s, cy + 3.5 * s, 1.5 * s)
    _save(canvas, target, rgb)


def draw_globe(rgb, target):
    s = SCALE
    canvas = _new_canvas()
    cx, cy, r = 20 * s, 20 * s, 12 * s
    _coverage_ring(canvas, cx, cy, r, 3 * s)
    # Meridiam-Ellipse (schmal) als zwei Boegen.
    for sign in (-1, 1):
        prev = None
        steps = 48
        for i in range(steps + 1):
            t = -math.pi / 2 + math.pi * i / steps
            x = cx + sign * 5 * s * math.cos(t)
            y = cy + r * math.sin(t)
            if prev is not None:
                _coverage_segment(canvas, prev[0], prev[1], x, y, 3 * s)
            prev = (x, y)
    # Aequator.
    _coverage_segment(canvas, cx - r + 1.5 * s, cy, cx + r - 1.5 * s, cy, 3 * s)
    _save(canvas, target, rgb)


def draw_close(rgb, target):
    s = SCALE
    canvas = _new_canvas()
    inset = 12 * s
    end = SIZE * s - inset
    for (x1, y1, x2, y2) in (
        (inset, inset, end, end),
        (end, inset, inset, end),
    ):
        _coverage_segment(canvas, x1, y1, x2, y2, 3 * s)
        _coverage_circle(canvas, x1, y1, 1.5 * s)
        _coverage_circle(canvas, x2, y2, 1.5 * s)
    _save(canvas, target, rgb)


def main() -> None:
    draw_clock(PAPER, ICONS / "clock.png")
    draw_globe(PAPER, ICONS / "globe.png")
    draw_close(PAPER, ICONS / "close.png")
    light = ICONS / "light"
    light.mkdir(exist_ok=True)
    draw_clock(INK, light / "clock.png")
    draw_globe(INK, light / "globe.png")
    draw_close(INK, light / "close.png")


if __name__ == "__main__":
    main()
