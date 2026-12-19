"""Round 5: paw integrated into the three directions + standalone P.A.W. marks."""
from pathlib import Path
import sys
sys.path.insert(0, str(Path(__file__).parent))
from paw_study import paw, PAD, TOES, ROUND_PAD, ROUND_TOES, STAMP_PAD, STAMP_TOES, GEOM_PAD, GEOM_TOES

ROOT = Path(__file__).parent
OUT = ROOT / "paw5"
OUT.mkdir(exist_ok=True)
BLACK = "#111111"
PAPER = "#f7f7f4"

def wrap(body, name, vb="0 0 256 256", w=256, h=256):
    (OUT / f"{name}.svg").write_text(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb}" width="{w}" height="{h}"><title>{name}</title>{body}</svg>\n', encoding="utf-8")

A_PATH = ("M 92 28 H 66 A 30 30 0 0 0 36 58 V 198 A 30 30 0 0 0 66 228 H 190 "
          "A 30 30 0 0 0 220 198 V 94 A 30 30 0 0 0 190 64 H 150")
def aframe(extra=""):
    return (f'<g fill="none" stroke="{BLACK}" stroke-width="24" stroke-linecap="round" stroke-linejoin="round"><path d="{A_PATH}"/></g>' + extra)

# A variants: paw as live mark
wrap(aframe(paw(168, 146, 68, 62, pad=ROUND_PAD, toes=ROUND_TOES)), "a1-openpaw")
wrap(aframe(paw(168, 146, 74, 66, pad=PAD, toes=TOES)), "a2-openpaw-classic")
# A3: paw slightly tilted? no. A3: paw + tiny viewfinder corner tick?
# A4: paw breaking out of the frame's right edge? paw sits on bottom-right bracket
wrap(aframe(paw(210, 202, 76, 68, pad=PAD, toes=TOES, color=BLACK)), "a4-paw-on-corner")

# C variants: brackets + paw
BRACKETS = (f'<g fill="none" stroke="{BLACK}" stroke-width="26" stroke-linecap="round" stroke-linejoin="round">'
            f'<path d="M 48 104 V 76 Q 48 50 74 50 H 104"/>'
            f'<path d="M 152 50 H 182 Q 208 50 208 76 V 104"/>'
            f'<path d="M 48 152 V 180 Q 48 206 74 206 H 104"/></g>')
wrap(BRACKETS + paw(181, 178, 62, 56, pad=PAD, toes=TOES), "c1-outpaw")
wrap(BRACKETS + paw(180, 180, 68, 60, pad=ROUND_PAD, toes=ROUND_TOES), "c2-outpaw-round")
wrap(BRACKETS + paw(128, 132, 86, 76, pad=PAD, toes=TOES), "c3-paw-centered")
# C4: paw centered with original brackets spaced wider? keep.
# C5: brackets + paw where the paw's big pad is a square tile (paw + window blend)
TILE_PAD = "M 34 64 Q 34 54 44 54 H 56 Q 66 54 66 64 V 76 Q 66 86 56 86 H 44 Q 34 86 34 76 Z"
wrap(BRACKETS + paw(181, 179, 64, 58, pad=TILE_PAD, toes=TOES), "c4-outpaw-tile")

# P.A.W. standalone marks
# B1: rounded tile with knocked-out classic paw
def paw_knockout(cx, cy, w, h, squircle_pad=False, pad=ROUND_PAD, toes=ROUND_TOES):
    # draw paw in ink on a paper "halo" then black tile? Simpler: black tile then paper paw.
    return paw(cx, cy, w, h, color=PAPER, pad=pad, toes=toes)

tile_rx = 58
wrap(f'<rect x="24" y="24" width="208" height="208" rx="{tile_rx}" fill="{BLACK}"/>' + paw_knockout(128, 128, 132, 124), "b1-paw-tile")
# B2: standalone paw with a window hole in the pad
PAD_WIN = ("M 50 46 C 46 46 43 48 41 52 C 37 48 30 49 26 54 C 20 60 21 69 27 75 "
           "C 33 81 41 87 50 91 C 59 87 67 81 73 75 C 79 69 80 60 74 54 C 70 49 63 48 59 52 "
           "C 57 48 54 46 50 46 Z M 40 62 H 60 A 6 6 0 0 1 66 68 V 74 A 6 6 0 0 1 60 80 H 40 A 6 6 0 0 1 34 74 V 68 A 6 6 0 0 1 40 62 Z")
wrap(f'<path fill="{BLACK}" fill-rule="evenodd" d="{PAD_WIN}"/>' +
     "".join(f'<ellipse cx="{x}" cy="{y}" rx="{rx}" ry="{ry}" transform="rotate({rot} {x} {y})" fill="{BLACK}"/>' for x, y, rx, ry, rot in TOES)
     .replace("cx=\"18\" cy=\"40\"", "cx=\"23\" cy=\"42\""), "b2-paw-window-raw")
# Rewrite B2 cleanly with scaled/translated paw using a wrapper group
# (body above is in 100-box coords; wrap it)
B2 = ('<g transform="translate(28 28) scale(2.0)"><path fill="#111111" fill-rule="evenodd" d="' + PAD_WIN + '"/>' +
      f'<ellipse cx="19" cy="41" rx="10" ry="14" transform="rotate(-30 19 41)" fill="{BLACK}"/>' +
      f'<ellipse cx="38.5" cy="17" rx="10.5" ry="14.5" transform="rotate(-9 38.5 17)" fill="{BLACK}"/>' +
      f'<ellipse cx="61.5" cy="17" rx="10.5" ry="14.5" transform="rotate(9 61.5 17)" fill="{BLACK}"/>' +
      f'<ellipse cx="81" cy="41" rx="10" ry="14" transform="rotate(30 81 41)" fill="{BLACK}"/></g>')
wrap(B2, "b2-paw-window")
# B3: tile with knocked-out paw whose pad has a window (double meaning) -> paw paper on black tile with black hole in pad? hole would show tile black => pad hollow merges? skip
# B4: "PAW" wordmark in Space Grotesk (outlined) for reference later

if __name__ == "__main__":
    print(sorted(p.name for p in OUT.glob("*.svg")))
