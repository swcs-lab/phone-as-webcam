"""Round 3: refine the three candidate directions (A open-frame line, B 'as' tile, C portal cross)."""
from pathlib import Path
import sys
sys.path.insert(0, str(Path(__file__).parent))
from textpath import text_path

ROOT = Path(__file__).parent
OUT = ROOT / "explore3"
OUT.mkdir(exist_ok=True)
BLACK = "#111111"
PAPER = "#f7f7f4"

def svg(body, name, vb="0 0 256 256", w=256, h=256, title="phone-as-webcam concept"):
    s = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb}" width="{w}" height="{h}" '
         f'role="img" aria-labelledby="title"><title id="title">{title}</title>{body}</svg>\n')
    (OUT / f"{name}.svg").write_text(s, encoding="utf-8")

# ---------- A: Open Frame, one continuous line
def open_frame(name, sx=44, tx=228, top1=28, top2=64, bottom=228, sw=24, r1=28, r2=32, gap_a=100, gap_b=150, dot=(174, 144, 15), extra=""):
    # centerline: phone top-right -> left -> down -> bottom -> right -> up -> left -> frame top-left
    m = sw / 2
    d = (f"M {gap_a} {top1} H {sx + r1} A {r1} {r1} 0 0 0 {sx} {top1 + r1} V {bottom - r1} "
         f"A {r1} {r1} 0 0 0 {sx + r1} {bottom} H {tx - r2} A {r2} {r2} 0 0 0 {tx} {bottom - r2} "
         f"V {top2 + r2} A {r2} {r2} 0 0 0 {tx - r2} {top2} H {gap_b}")
    body = (f'<g fill="none" stroke="{BLACK}" stroke-width="{sw}" stroke-linecap="round" stroke-linejoin="round">'
            f'<path d="{d}"/></g>')
    if dot:
        body += f'<circle cx="{dot[0]}" cy="{dot[1]}" r="{dot[2]}" fill="{BLACK}"/>'
    body += extra
    svg(body, name)

open_frame("a1-base")
open_frame("a2-wide", gap_a=104, gap_b=154, dot=(176, 146, 16))
open_frame("a3-nodot", dot=None)
open_frame("a4-smallgap", gap_a=108, gap_b=146, dot=(176, 146, 16))
# A variant: square line caps (more technical/viewfinder)
open_frame("a5-squarecaps", gap_a=100, gap_b=156, dot=(176, 146, 16), extra="")

# Rewrite a5 with butt caps
d = ("M 100 28 H 72 A 28 28 0 0 0 44 56 V 200 A 28 28 0 0 0 72 228 H 196 A 32 32 0 0 0 228 196 "
     "V 96 A 32 32 0 0 0 196 64 H 156")
svg(f'<g fill="none" stroke="{BLACK}" stroke-width="24" stroke-linecap="butt" stroke-linejoin="round"><path d="{d}"/></g>'
    f'<circle cx="176" cy="146" r="16" fill="{BLACK}"/>', "a5-buttcaps")

# ---------- B: 'as' tile
def as_tile(names, font="SpaceGrotesk.ttf", axes=None, size=256, rx=58, pad_x_ratio=0.11, pad_y_ratio=0.10, track=-0.05, tile=True, label="as"):
    axes = axes or {"wght": 700}
    # Measure text at 100px
    _, w100 = text_path(label, font, axes, 100, track, 0, 0)
    # Compute visual cap height roughly from "as" only (x-height). We'll place text so the tile has equal optical padding.
    # Use font metrics: x-height for lowercase.
    from textpath import load_font
    f = load_font(font, axes)
    upm = f["head"].unitsPerEm
    xh = f["OS/2"].sxHeight / upm * 100
    # Tile design: width = text width + 2 * pad_x * xh ; height = xh + 2 * pad_y * xh
    pad_x = pad_x_ratio * 100
    pad_y = pad_y_ratio * xh
    tile_h = xh + 2 * pad_y
    tile_w = w100 + 2 * pad_x
    # Target tile height = size * (1 - 0.12) on 256 canvas
    target_h = size * 0.76
    s = target_h / tile_h
    tw, th = tile_w * s, target_h
    tx, ty = (size - tw) / 2, (size - th) / 2
    # Text at 100px: baseline such that x-height box [baseline - xh, baseline] centers in tile
    base_y = ty + pad_y * s + xh * s
    d, _ = text_path(label, font, axes, 100 * s, track, tx + pad_x * s, base_y)
    if tile:
        body = (f'<rect x="{tx:.2f}" y="{ty:.2f}" width="{tw:.2f}" height="{th:.2f}" rx="{rx}" fill="{BLACK}"/>'
                f'<path d="{d}" fill="{PAPER}"/>')
    else:
        body = f'<path d="{d}" fill="{BLACK}"/>'
    for nm in names:
        svg(body, nm)

as_tile(["b1-tile"], rx=64)
as_tile(["b2-tile-soft"], rx=48)
as_tile(["b3-tile-track"], rx=64, track=-0.09)
as_tile(["b4-tile-archivo"], font="Archivo.ttf", axes={"wght": 700, "wdth": 100}, rx=64, track=-0.04)
# B5: tile with a clipped top-right corner (crop-mark hint) - candidate
# We'll create: rounded tile with the top-right corner replaced by a 45-degree chamfer
as_tile(["b5-tile-chamfer-raw"], rx=64)
from pathlib import Path as _P
raw = (OUT / "b5-tile-chamfer-raw.svg")
# skip chamfer for now

# ---------- C: Portal cross (role-swap) variations
def portal(name, portrait=(86, 28, 86, 200, 26), landscape=(28, 94, 200, 68, 28), hole=(96, 100, 64, 60, 14)):
    # Build with evenodd: two rounded rects + hole isn't straightforward if hole lies inside both.
    # Union of two rects via separate subpaths (nonzero) then separate hole subpath with reversed winding.
    def rrect(x, y, w, h, r, sweep=1):
        return (f"M {x + r} {y} H {x + w - r} A {r} {r} 0 0 {sweep} {x + w} {y + r} V {y + h - r} "
                f"A {r} {r} 0 0 {sweep} {x + w - r} {y + h} H {x + r} A {r} {r} 0 0 {sweep} {x} {y + h - r} "
                f"V {y + r} A {r} {r} 0 0 {sweep} {x + r} {y} Z")
    px, py, pw, ph, pr = portrait
    lx, ly, lw, lh, lr = landscape
    hx, hy, hw, hh, hr = hole
    d = " ".join([rrect(px, py, pw, ph, pr, 1), rrect(lx, ly, lw, lh, lr, 1), rrect(hx, hy, hw, hh, hr, 0)])
    svg(f'<path fill="{BLACK}" d="{d}"/>', name)

portal("c1-base")
portal("c2-slim", portrait=(92, 28, 72, 200, 22), landscape=(28, 100, 200, 56, 24), hole=(97, 99, 62, 58, 12))
portal("c3-squarehole", portrait=(88, 28, 80, 200, 24), landscape=(28, 98, 200, 60, 26), hole=(98, 98, 60, 60, 10))
portal("c4-low", portrait=(88, 24, 80, 208, 24), landscape=(28, 104, 200, 60, 26), hole=(98, 104, 60, 60, 10))
# C5: landscape window extends further, portrait slab goes lower (asymmetric arms)
portal("c5-asym", portrait=(86, 24, 84, 208, 24), landscape=(24, 92, 208, 64, 28), hole=(97, 97, 62, 54, 12))

if __name__ == "__main__":
    print(sorted(p.name for p in OUT.glob("*.svg")))
