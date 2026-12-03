#!/usr/bin/env python3
"""Generate app/macos/AppIcon.icns: a pixel-art microphone on a 32x32 grid.

Standard library only. Run from anywhere:  python3 scripts/make-icon.py
Needs macOS `iconutil` for the final .icns.
"""

import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

# 32x32 pixel art. Background is drawn separately (rows/cols 3..28).
#   K outline  H highlight  L metal  D grille hole  B band  R red LED  W stand
ART = """
................................
................................
................................
................................
................................
..............KKKK..............
.............KHLLLK.............
............KHDLDLDK............
............KHLDLDLK............
............KHDLDLDK............
............KHLDLDLK............
........WW..KHDLDLDK..WW........
........WW..KBBBBBRK..WW........
........WW..KHLLLLLK..WW........
........WW..KHLLLLLK..WW........
........WW..KHLLLLLK..WW........
........WW..KHLLLLLK..WW........
.........WW..KHLLLK..WW.........
..........WWW.KKKK.WWW..........
............WWWWWWWW............
...............WW...............
...............WW...............
...............WW...............
...............WW...............
...........WWWWWWWWWW...........
...........WWWWWWWWWW...........
................................
................................
................................
................................
................................
................................
"""

COLORS = {
    "K": (15, 23, 42),
    "H": (248, 250, 252),
    "L": (203, 213, 225),
    "D": (100, 116, 139),
    "B": (71, 85, 105),
    "R": (239, 68, 68),
    "W": (226, 232, 240),
}
TOP, BOTTOM = (30, 58, 138), (109, 40, 217)  # background gradient (indigo → violet)
BG0, BG1 = 3, 28  # background square, inclusive
CORNER = {0: 4, 1: 2, 2: 1, 3: 1}  # pixel-stepped rounded corners: distance from edge → inset


def grid() -> list[list[tuple[int, int, int, int]]]:
    rows = [r for r in ART.strip("\n").split("\n")]
    assert len(rows) == 32 and all(len(r) == 32 for r in rows), "ART must be 32x32"
    px = [[(0, 0, 0, 0)] * 32 for _ in range(32)]
    for y in range(BG0, BG1 + 1):
        inset = CORNER.get(min(y - BG0, BG1 - y), 0)
        band = (y - BG0) // 4 / ((BG1 - BG0) // 4)  # stepped gradient, 4-pixel bands
        c = tuple(round(a + (b - a) * band) for a, b in zip(TOP, BOTTOM))
        for x in range(BG0 + inset, BG1 - inset + 1):
            px[y][x] = (*c, 255)
    for y, row in enumerate(rows):
        for x, ch in enumerate(row):
            if ch in COLORS:
                px[y][x] = (*COLORS[ch], 255)
    return px


def scale(px, size: int):
    if size >= 32:  # nearest neighbour keeps the pixels crisp
        f = size // 32
        return [[px[y // f][x // f] for x in range(size)] for y in range(size)]
    f = 32 // size  # box filter for 16px
    out = []
    for y in range(size):
        row = []
        for x in range(size):
            cells = [px[y * f + j][x * f + i] for j in range(f) for i in range(f)]
            a = sum(c[3] for c in cells)
            if a == 0:
                row.append((0, 0, 0, 0))
            else:
                row.append(tuple(round(sum(c[k] * c[3] for c in cells) / a) for k in range(3)) + (a // len(cells),))
        out.append(row)
    return out


def png(px) -> bytes:
    h, w = len(px), len(px[0])
    raw = b"".join(b"\x00" + bytes(v for p in row for v in p) for row in px)

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def main() -> None:
    root = Path(__file__).resolve().parent.parent
    out = root / "app/macos/AppIcon.icns"
    px = grid()
    with tempfile.TemporaryDirectory() as tmp:
        iconset = Path(tmp) / "AppIcon.iconset"
        iconset.mkdir()
        for base in (16, 32, 128, 256, 512):
            (iconset / f"icon_{base}x{base}.png").write_bytes(png(scale(px, base)))
            (iconset / f"icon_{base}x{base}@2x.png").write_bytes(png(scale(px, base * 2)))
        if len(sys.argv) > 1:  # optional: also save a 512px preview PNG
            shutil.copy(iconset / "icon_512x512.png", sys.argv[1])
        subprocess.run(["iconutil", "-c", "icns", str(iconset), "-o", str(out)], check=True)
    print(f"wrote {out}")


if __name__ == "__main__":
    main()
