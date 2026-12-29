#!/usr/bin/env python3
"""Makes the icons and the first pictures of the installed page in `public/` from the sign in `src/ui/Mark.tsx`.

Needs Google Chrome and Pillow. After a change of the sign or of the accent colour: design/icons.py
"""

import pathlib
import re
import subprocess
import tempfile

from PIL import Image

WEB = pathlib.Path(__file__).resolve().parent.parent
PUBLIC = WEB / "public"
ACCENT = re.search(r"--accent: (#\w+)", (WEB / "src/styles/tokens.css").read_text())[1]
SIGN = re.search(r"<svg.*</svg>", (WEB / "src/ui/Mark.tsx").read_text(), re.S)[0]
SIGN = re.sub(r" width=\{size\}.*? aria-label=\{.*?\}", " xmlns='http://www.w3.org/2000/svg' width='1024' height='1024'", SIGN)
SIGN = SIGN.replace("var(--accent)", ACCENT).replace("var(--on)", "#fff")
TILE = re.search(r"\s*<rect width='48'.*?/>", SIGN)[0]
PIECES = re.compile(r"(<rect x='([\d.]+)' y='([\d.]+)' width='([\d.]+)' height='([\d.]+)' rx='([\d.]+)' />\s*){3}")


def draw(svg):
    """A picture of 1024 x 1024 with the background left out."""
    with tempfile.TemporaryDirectory() as folder:
        page, picture = pathlib.Path(folder, "sign.html"), pathlib.Path(folder, "sign.png")
        page.write_text(f"<body style='margin:0'>{svg}")
        chrome = ["google-chrome", "--headless=new", "--disable-gpu", "--hide-scrollbars", f"--user-data-dir={folder}/chrome"]
        look = ["--window-size=1024,1024", "--default-background-color=00000000", f"--screenshot={picture}"]
        subprocess.run([*chrome, *look, page.as_uri()], check=True, capture_output=True, timeout=60)
        return Image.open(picture).convert("RGBA").crop((0, 0, 1024, 1024))


def one_piece(match):
    # at 16 pixels three pieces are only a blur
    x, _, width, height, rx = match.groups()[1:]
    first = float(re.search(r"y='([\d.]+)'", match[0])[1])
    last = float(match[3]) + float(height)
    return f"<rect x='{x}' y='{first}' width='{width}' height='{last - first:.1f}' rx='{rx}' />"


def on_colour(sign, width, height, share):
    """The sign without its tile in the middle of a field; `share` is that of the shorter side."""
    size = round(min(width, height) * share)
    field = Image.new("RGBA", (width, height), ACCENT)
    field.alpha_composite(sign.resize((size, size), Image.LANCZOS), ((width - size) // 2, (height - size) // 2))
    return field.convert("RGB")


full, bare, small = draw(SIGN), draw(SIGN.replace(TILE, "")), draw(PIECES.sub(one_piece, SIGN))


def icon(size):
    return (small if size < 24 else full).resize((size, size), Image.LANCZOS)


SIZES = {"favicon-16x16": 16, "favicon-32x32": 32, "dlnaicon-48": 48, "dlnaicon-120": 120, "icon": 192, "logo": 512}
for name, size in SIZES.items():
    icon(size).save(PUBLIC / f"{name}.png", optimize=True)
icon(48).save(PUBLIC / "favicon.ico", sizes=[(16, 16), (32, 32), (48, 48)], append_images=[icon(16), icon(32)])
bare.resize((150, 150), Image.LANCZOS).save(PUBLIC / "mstile-150x150.png", optimize=True)
# iOS and Android cut the corners themselves, Android up to a circle
on_colour(bare, 180, 180, 1).save(PUBLIC / "apple-touch-icon.png", optimize=True)
on_colour(bare, 512, 512, 0.84).save(PUBLIC / "icon-maskable.png", optimize=True)
for file in PUBLIC.glob("apple-splash-*.jpg"):
    width, height = map(int, file.stem.split("-")[2:])
    on_colour(bare, width, height, 0.5).save(file, quality=90, optimize=True)
