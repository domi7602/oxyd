#!/usr/bin/env python3
"""Erzeugt Icon-Varianten und die Statussymbole der Toolbar.

Die Line-Icons sind als helle Linien auf transparentem Grund gezeichnet.
Im hellen Thema bleiben sie sonst fast unsichtbar. Dieses Skript leitet aus
dem Alphakanal jeder Line-Icon ein dunkles Farbbild ab und legt es unter
``oxyd/resources/icons/light/`` ab. Die gefuellten Zustaende (``saved``,
``blue``) behalten ihre Farbe und brauchen keine Variante.

Zusaetzlich zeichnet das Skript die kleinen Statussymbole ``lock``,
``lock_off`` und ``stop`` direkt in beiden benoetigten Formen.

Aufruf:
    python3 scripts/make-icons.py

Voraussetzungen: Pillow und rsvg-convert (librsvg).
"""
from pathlib import Path
import subprocess

ICONS = Path(__file__).resolve().parents[1] / "oxyd" / "resources" / "icons"
# Die Omnibox-Icons clock/globe/close zeichnet scripts/make-omnibox-icons.py
# (reine Stdlib, ohne Pillow); hier nur fuer die Light-Ableitung gelistet.
LINE_ICONS = ["back", "forward", "home", "menu", "new", "reload", "search", "shield", "star", "tabs", "stop", "clock", "globe", "close"]
# Dunkles Tintenfarbton fuer hellflaechen, nahe an theme.rs (Palette.text_muted).
INK = (60, 66, 76)
# Helle Linienfarbe wie bei den bestehenden Icons.
PAPER = (238, 240, 246)
SUCCESS = (127, 201, 138)
DANGER = (224, 122, 122)
SIZE = 40
SCALE = 4


def _canvas():
    from PIL import Image, ImageDraw

    image = Image.new("RGBA", (SIZE * SCALE, SIZE * SCALE), (0, 0, 0, 0))
    return image, ImageDraw.Draw(image)


def _save(image, name):
    from PIL import Image

    image = image.resize((SIZE, SIZE), Image.LANCZOS)
    image.save(ICONS / f"{name}.png")


def draw_stop():
    image, draw = _canvas()
    s = SCALE
    draw.rounded_rectangle([12 * s, 12 * s, 28 * s, 28 * s], radius=3 * s, fill=PAPER + (255,))
    _save(image, "stop")


def draw_search():
    image, draw = _canvas()
    s = SCALE
    draw.ellipse([9 * s, 9 * s, 27 * s, 27 * s], outline=PAPER + (255,), width=3 * s)
    draw.line([24 * s, 24 * s, 32 * s, 32 * s], fill=PAPER + (255,), width=3 * s)
    _save(image, "search")


def draw_shield():
    image, draw = _canvas()
    s = SCALE
    points = [
        (20 * s, 6 * s),
        (31 * s, 11 * s),
        (30 * s, 22 * s),
        (27 * s, 29 * s),
        (20 * s, 34 * s),
        (13 * s, 29 * s),
        (10 * s, 22 * s),
        (9 * s, 11 * s),
        (20 * s, 6 * s),
    ]
    draw.line(points, fill=PAPER + (255,), width=3 * s, joint="curve")
    draw.line(
        [(14 * s, 20 * s), (18 * s, 24 * s), (26 * s, 16 * s)],
        fill=PAPER + (255,),
        width=3 * s,
        joint="curve",
    )
    _save(image, "shield")


def draw_lock(color, name, open_shackle=False):
    image, draw = _canvas()
    s = SCALE
    # Korpus
    draw.rounded_rectangle(
        [11 * s, 18 * s, 29 * s, 32 * s], radius=3 * s, fill=color + (255,)
    )
    # Buegel
    box = [15 * s, 10 * s, 25 * s, 21 * s]
    if open_shackle:
        box = [19 * s, 7 * s, 29 * s, 18 * s]
    draw.arc(box, start=180, end=360, fill=color + (255,), width=3 * s)
    if open_shackle:
        # Rechten Buegelstab weglassen, damit der Aufstand sichtbar ist.
        draw.line([19 * s, 12.5 * s, 19 * s, 18 * s], fill=color + (255,), width=3 * s)
    _save(image, name)


def derive_light_variants() -> None:
    from PIL import Image

    out = ICONS / "light"
    out.mkdir(exist_ok=True)
    for name in LINE_ICONS:
        source = Image.open(ICONS / f"{name}.png").convert("RGBA")
        if source.size != (SIZE, SIZE):
            raise SystemExit(f"{name}.png: {source.size} statt {SIZE}x{SIZE}")
        alpha = source.getchannel("A")
        ink = Image.new("RGBA", source.size, INK + (0,))
        ink.putalpha(alpha)
        target = out / f"{name}.png"
        ink.save(target)
        print(f"{target.relative_to(ICONS.parent)} ({source.size[0]}x{source.size[1]})")


def main() -> None:
    try:
        from PIL import Image  # noqa: F401
    except ImportError:
        raise SystemExit("Pillow fehlt: pip install pillow")

    for size, name in [(32, "oxyd"), (128, "oxyd-app")]:
        subprocess.run(["rsvg-convert", "-w", str(size), "-h", str(size),
                        ICONS / "oxyd.svg", "-o", ICONS / f"{name}.png"], check=True)
    draw_stop()
    draw_search()
    draw_shield()
    draw_lock(SUCCESS, "lock")
    draw_lock(DANGER, "lock_off", open_shackle=True)
    print("stop.png, search.png, shield.png, lock.png, lock_off.png")
    derive_light_variants()
    draw_lock((47, 125, 79), "light/lock")
    draw_lock((192, 57, 43), "light/lock_off", open_shackle=True)


if __name__ == "__main__":
    main()
