# /// script
# dependencies = ["pillow==13.0.0"]
# ///
"""Render the approved logo SVGs into the Windows icons and Linux desktop PNG.

With resvg 0.45.1 on PATH, run: uv run scripts/make_icon.py
Each size is rendered directly from its master. Windows uses 32-bit bitmaps
with a mask below 256px and a PNG at 256px.
"""
import io
from pathlib import Path
import struct
import subprocess

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
SIZES = (16, 20, 24, 32, 40, 48, 64, 96, 128, 256)


def render(master, size):
    return subprocess.check_output(["resvg", "--width", str(size), str(master), "-c"])


def image(master, size):
    """A PNG for 256, else a DIB: BGRA rows bottom up, then a 1-bit mask."""
    png = render(master, size)
    if size == 256:
        return png
    with Image.open(io.BytesIO(png)) as im:
        px = im.convert("RGBA").tobytes("raw", "BGRA")
    rows = [px[y * size * 4:(y + 1) * size * 4] for y in reversed(range(size))]
    mask = b""
    for row in rows:
        bits = bytearray((size + 31) // 32 * 4)
        for x in range(size):
            if row[x * 4 + 3] == 0:
                bits[x // 8] |= 0x80 >> (x % 8)
        mask += bytes(bits)
    return struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, 0, 0, 0, 0, 0) + b"".join(rows) + mask


def write_ico(master, output):
    blobs = [image(master, size) for size in SIZES]
    out = struct.pack("<HHH", 0, 1, len(SIZES))
    offset = 6 + 16 * len(SIZES)
    for size, blob in zip(SIZES, blobs):
        out += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(blob), offset)
        offset += len(blob)
    output.write_bytes(out + b"".join(blobs))


def main():
    assets = ROOT / "assets"
    standalone = assets / "longshot-standalone.svg"
    hero = assets / "longshot-hero.svg"
    write_ico(standalone, assets / "longshot.ico")
    write_ico(hero, assets / "longshot-hero.ico")
    (assets / "longshot-hero.png").write_bytes(render(hero, 512))


if __name__ == "__main__":
    main()
