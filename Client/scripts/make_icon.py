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
ANDROID_RES = ROOT / "android" / "app" / "src" / "main" / "res"

# Legacy launcher icon sizes per density, then the adaptive foreground canvas.
LAUNCHER = {"mdpi": 48, "hdpi": 72, "xhdpi": 96, "xxhdpi": 144, "xxxhdpi": 192}
FOREGROUND = {"mdpi": 108, "hdpi": 162, "xhdpi": 216, "xxhdpi": 324, "xxxhdpi": 432}

BACKGROUND = (11, 13, 16, 255)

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


def android_icons(tile: Image.Image, white: Image.Image) -> None:
    """Write the launcher icons the Android app uses.

    Android asks for legacy bitmaps per density and, on 8.0+, an adaptive icon built
    from a background plus a foreground layer. Both come from the same mark as the
    desktop icon so every platform shows the same Aether logo.
    """
    for density, size in LAUNCHER.items():
        directory = ANDROID_RES / f"mipmap-{density}"
        directory.mkdir(parents=True, exist_ok=True)

        tile.resize((size, size), Image.LANCZOS).save(directory / "ic_launcher.png")

        # A round icon gets a circular field instead of the rounded square.
        circular = Image.new("RGBA", (size, size), (0, 0, 0, 0))
        ImageDraw.Draw(circular).ellipse((0, 0, size - 1, size - 1), fill=BACKGROUND)
        inner = int(size * 0.72)
        fan = white.resize((inner, inner), Image.LANCZOS)
        offset = (size - inner) // 2
        circular.alpha_composite(fan, (offset, offset))
        circular.save(directory / "ic_launcher_round.png")

        canvas = FOREGROUND[density]
        foreground = Image.new("RGBA", (canvas, canvas), (0, 0, 0, 0))
        inner = int(canvas * 0.66)
        fan = white.resize((inner, inner), Image.LANCZOS)
        offset = (canvas - inner) // 2
        foreground.alpha_composite(fan, (offset, offset))
        foreground.save(directory / "ic_launcher_foreground.png")

    adaptive = ANDROID_RES / "mipmap-anydpi-v26"
    adaptive.mkdir(parents=True, exist_ok=True)
    for name in ("ic_launcher", "ic_launcher_round"):
        (adaptive / f"{name}.xml").write_text(
            '<?xml version="1.0" encoding="utf-8"?>\n'
            '<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">\n'
            '    <background android:drawable="@drawable/ic_launcher_background" />\n'
            '    <foreground android:drawable="@mipmap/ic_launcher_foreground" />\n'
            "</adaptive-icon>\n"
        )

    drawable = ANDROID_RES / "drawable"
    drawable.mkdir(parents=True, exist_ok=True)
    (drawable / "ic_launcher_background.xml").write_text(
        '<?xml version="1.0" encoding="utf-8"?>\n'
        '<vector xmlns:android="http://schemas.android.com/apk/res/android"\n'
        '    android:width="108dp"\n'
        '    android:height="108dp"\n'
        '    android:viewportWidth="108"\n'
        '    android:viewportHeight="108">\n'
        '    <path android:fillColor="#0B0D10" android:pathData="M0,0h108v108h-108z" />\n'
        "</vector>\n"
    )


def main() -> None:
    white = mark()
    ASSETS.mkdir(parents=True, exist_ok=True)
    ICONS.mkdir(parents=True, exist_ok=True)
    tile = app_icon(white)
    # The header uses the same tile: at 18 px the bare line fan turns to mush,
    # while a small solid tile keeps the mark readable.
    tile.save(ASSETS / "tile.png")
    tile.save(ICONS / "source.png")
    android_icons(tile, white)
    print(f"wrote {ASSETS / 'tile.png'}, {ICONS / 'source.png'} and the Android launcher icons")


if __name__ == "__main__":
    main()
