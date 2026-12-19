"""Paw print studies + first integrations with Open Frame."""
from pathlib import Path
import math

ROOT = Path(__file__).parent
OUT = ROOT / "paw"
OUT.mkdir(exist_ok=True)
BLACK = "#111111"
PAPER = "#f7f7f4"

def wrap(body, name, vb="0 0 256 256", w=256, h=256):
    (OUT / f"{name}.svg").write_text(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb}" width="{w}" height="{h}"><title>{name}</title>{body}</svg>\n', encoding="utf-8")

# Generic paw in a 100 x 100 design box; scale and translate.
PAD = ("M 50 46 C 46 46 43 48 41 52 C 37 48 30 49 26 54 C 20 60 21 69 27 75 "
       "C 33 81 41 87 50 91 C 59 87 67 81 73 75 C 79 69 80 60 74 54 C 70 49 63 48 59 52 "
       "C 57 48 54 46 50 46 Z")
TOES = [(18, 40, 10, 14, -30), (38.5, 17, 10.5, 14.5, -9), (61.5, 17, 10.5, 14.5, 9), (82, 40, 10, 14, 30)]

def paw(cx, cy, w=100, h=100, color=BLACK, pad=PAD, toes=TOES, toe_fill=None, pad_fill=None):
    s = min(w / 100.0, h / 100.0)
    ox, oy = cx - 50 * s, cy - 50 * s
    parts = [f'<g transform="translate({ox:.2f} {oy:.2f}) scale({s:.4f})" fill="{color}">']
    parts.append(f'<path d="{pad}"/>')
    for (tx, ty, rx, ry, rot) in toes:
        parts.append(f'<ellipse cx="{tx}" cy="{ty}" rx="{rx}" ry="{ry}" transform="rotate({rot} {tx} {ty})"/>')
    parts.append("</g>")
    return "".join(parts)

# 1 classic cute
wrap(paw(128, 128, 180, 180), "p1-classic")

# 2 squircle/stamp toes + trapezoid pad
STAMP_TOES = [(20, 42, 9.5, 13, -28), (38.5, 19, 9.5, 13.5, -8), (61.5, 19, 9.5, 13.5, 8), (80, 42, 9.5, 13, 28)]
STAMP_PAD = "M 50 48 C 44 48 41 52 40 57 L 36 64 C 30 74 34 86 44 89 H 56 C 66 86 70 74 64 64 L 60 57 C 59 52 56 48 50 48 Z"
wrap(paw(128, 128, 180, 180, pad=STAMP_PAD, toes=STAMP_TOES), "p2-stamp")

# 3 smaller toes, rounder pad
ROUND_PAD = "M 50 45 C 43 45 39 49 37 54 C 33 50 26 51 22 56 C 17 63 19 72 26 78 C 33 84 42 90 50 93 C 58 90 67 84 74 78 C 81 72 83 63 78 56 C 74 51 67 50 63 54 C 61 49 57 45 50 45 Z"
ROUND_TOES = [(19, 43, 9.5, 13, -32), (38, 19, 10, 13.5, -10), (62, 19, 10, 13.5, 10), (81, 43, 9.5, 13, 32)]
wrap(paw(128, 128, 180, 180, pad=ROUND_PAD, toes=ROUND_TOES), "p3-round")

# 4 very geometric: circular toes + rounded-square pad
GEOM_PAD = "M 30 66 Q 30 54 42 54 H 58 Q 70 54 70 66 Q 70 82 56 88 H 44 Q 30 82 30 66 Z"
GEOM_TOES = [(21, 42, 10, 13, -28), (39, 20, 10, 13, -8), (61, 20, 10, 13, 8), (79, 42, 10, 13, 28)]
wrap(paw(128, 128, 180, 180, pad=GEOM_PAD, toes=GEOM_TOES), "p4-geom")

# ---- Integrations with Open Frame (A v3 geometry) ----
A_PATH = ("M 92 28 H 66 A 30 30 0 0 0 36 58 V 198 A 30 30 0 0 0 66 228 H 190 "
          "A 30 30 0 0 0 220 198 V 94 A 30 30 0 0 0 190 64 H 150")
def frame(paw_html="", dot=True, dotpos=(168, 146, 16)):
    s = (f'<g fill="none" stroke="{BLACK}" stroke-width="24" stroke-linecap="round" stroke-linejoin="round"><path d="{A_PATH}"/></g>')
    if dot:
        s += f'<circle cx="{dotpos[0]}" cy="{dotpos[1]}" r="{dotpos[2]}" fill="{BLACK}"/>'
    return s + paw_html

# A-paw1: paw replaces the live dot, same overall footprint (~64 x 60)
wrap(frame(paw(168, 146, 66, 60, pad=ROUND_PAD, toes=ROUND_TOES)), "a-paw1")
wrap(frame(paw(168, 146, 72, 66, pad=PAD, toes=TOES)), "a-paw2")
wrap(frame(paw(168, 146, 72, 66, pad=STAMP_PAD, toes=STAMP_TOES)), "a-paw3")
# A-paw4: dot stays as the recording light, tiny paw tucked at top-right inside the frame? (paw sitting on the corner?)
# A-paw5: paw is bigger and sits low-right inside the frame
wrap(frame(paw(176, 154, 80, 72, pad=ROUND_PAD, toes=ROUND_TOES)), "a-paw5")
# A-paw6: paw outside, perched on the phone's top edge? paw at (84, 26) sitting on the phone top (cat on phone)
wrap(f'<g transform="translate(0 18)">{frame("")}</g>' + paw(84, 34, 54, 48, pad=ROUND_PAD, toes=ROUND_TOES), "a-paw6")
print("ok")
