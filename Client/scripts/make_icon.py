#!/usr/bin/env python3
"""Build the client icon and header mark from Aether's own logo (Docs/Aether_ar.png).

The mark is the white line fan on the right of the banner. It is cropped, turned
into a white-on-transparent image for the interface, and composed on a rounded
near-black tile for the app icon.
"""
from pathlib import Path

from PIL import Image, ImageDraw

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
BANNER = ROOT.parent / "Docs" / "Aether_ar.png"
ASSETS = ROOT / "src" / "assets"
ICONS = ROOT / "src-tauri" / "icons"

# The fan sits right of the wordmark, which ends near x=1350 in the 2560x1280
# banner. A 1000 px square from there holds the apex and the spread of lines
# without catching the text.
CROP = (1355, 0, 2355, 1000)


def mark() -> Image.Image:
    source = Image.open(BANNER).convert("RGB")
    crop = source.crop(CROP).convert("L")
    # Luminance becomes alpha, so the black field disappears and the lines keep
    # their antialiasing. White RGB keeps it usable as a CSS mask.
    out = Image.new("RGBA", crop.size, (255, 255, 255, 255))
    out.putalpha(crop)
    return out


def app_icon(white: Image.Image) -> Image.Image:
    size, radius = 1024, 224
    tile = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    draw = ImageDraw.Draw(tile)
    draw.rounded_rectangle((0, 0, size - 1, size - 1), radius=radius, fill=(11, 13, 16, 255))

    inner = int(size * 0.72)
    scaled = white.resize((inner, inner), Image.LANCZOS)
    offset = (size - inner) // 2
    tile.alpha_composite(scaled, (offset, offset))
    return tile


def main() -> None:
    white = mark()
    ASSETS.mkdir(parents=True, exist_ok=True)
    ICONS.mkdir(parents=True, exist_ok=True)
    tile = app_icon(white)
    # The header uses the same tile: at 18 px the bare line fan turns to mush,
    # while a small solid tile keeps the mark readable.
    tile.save(ASSETS / "tile.png")
    tile.save(ICONS / "source.png")
    print(f"wrote {ASSETS / 'tile.png'} and {ICONS / 'source.png'}")


if __name__ == "__main__":
    main()
