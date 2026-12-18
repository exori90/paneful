"""Write assets/app.ico, the same three panes that src/icon.rs draws.

Run it again after changing the drawing in src/icon.rs. Needs Pillow.
"""

import sys
from pathlib import Path

from PIL import Image

ACCENT = (0x2F, 0x7D, 0xE1, 0xFF)
LIGHT = (0xE8, 0xF0, 0xFC, 0xFF)


def draw(size: int) -> Image.Image:
    s = float(size)
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    px = img.load()
    top, bottom = s * 0.18, s * 0.82
    left, right = s * 0.06, s * 0.94
    gap = max(s * 0.06, 1.0)
    pane = (right - left - 2.0 * gap) / 3.0
    for y in range(size):
        for x in range(size):
            fx, fy = x + 0.5, y + 0.5
            if fy < top or fy > bottom or fx < left or fx > right:
                continue
            along = fx - left
            i = int(along / (pane + gap))
            if along - i * (pane + gap) > pane:
                continue
            px[x, y] = ACCENT if fy < top + s * 0.12 or i == 1 else LIGHT
    return img


def main() -> None:
    out = Path(__file__).resolve().parent.parent / "assets" / "app.ico"
    sizes = [16, 24, 32, 48, 64, 128, 256]
    big = draw(256)
    big.save(out, sizes=[(n, n) for n in sizes], append_images=[draw(n) for n in sizes[:-1]])
    print(out, file=sys.stderr)


if __name__ == "__main__":
    main()
