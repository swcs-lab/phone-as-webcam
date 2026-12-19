"""Build refined A/B/C concept symbols and lockups; render for inspection."""
from pathlib import Path
import sys, html
sys.path.insert(0, str(Path(__file__).parent))
from textpath import text_path, load_font

ROOT = Path(__file__).parent
OUT = ROOT / "explore4"
OUT.mkdir(exist_ok=True)
BLACK = "#111111"
PAPER = "#f7f7f4"
FONT = "SpaceGrotesk.ttf"

def svg(body, name, vb="0 0 256 256", w=256, h=256, title="phone-as-webcam concept"):
    s = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb}" width="{w}" height="{h}" '
         f'role="img" aria-labelledby="title"><title id="title">{title}</title>{body}</svg>\n')
    (OUT / f"{name}.svg").write_text(s, encoding="utf-8")
    return s

# ---------------- A: Open Frame symbol (one continuous line + live dot) ----------------
A_D = ("M 100 28 H 72 A 28 28 0 0 0 44 56 V 200 A 28 28 0 0 0 72 228 H 196 A 32 32 0 0 0 228 196 "
       "V 96 A 32 32 0 0 0 196 64 H 150")
def a_body(color=BLACK, dot_color=BLACK, sw=24, dot_r=16, dot_x=176, dot_y=146):
    return (f'<g fill="none" stroke="{color}" stroke-width="{sw}" stroke-linecap="round" stroke-linejoin="round">'
            f'<path d="{A_D}"/></g><circle cx="{dot_x}" cy="{dot_y}" r="{dot_r}" fill="{dot_color}"/>')

# ---------------- C: Outframe symbol (viewfinder with released corner tile) ----------------
def c_body(color=BLACK):
    return (f'<g fill="none" stroke="{color}" stroke-width="26" stroke-linecap="round" stroke-linejoin="round">'
            f'<path d="M 48 104 V 76 Q 48 50 74 50 H 104"/>'
            f'<path d="M 152 50 H 182 Q 208 50 208 76 V 104"/>'
            f'<path d="M 48 152 V 180 Q 48 206 74 206 H 104"/></g>'
            f'<rect x="160" y="158" width="48" height="48" rx="13" fill="{color}"/>')

# ---------------- B: AS tile symbol ----------------
def b_parts(size=256, scale=0.76, rx=64, tracking=-0.05, font=FONT, axes=None, tile=True):
    axes = axes or {"wght": 700}
    f = load_font(font, axes)
    upm = f["head"].unitsPerEm
    xh = f["OS/2"].sxHeight / upm * 100
    _, w100 = text_path("as", font, axes, 100, tracking, 0, 0)
    # tile geometry at 100px: padding x = 12% of 100, pad y = 10.7% of 100
    pad_x = 12.0
    pad_y = 10.7
    th0 = xh + 2 * pad_y
    tw0 = w100 + 2 * pad_x
    th = size * scale
    s = th / th0
    tw = tw0 * s
    tx, ty = (size - tw) / 2, (size - th) / 2
    base_y = ty + pad_y * s + xh * s
    d, _ = text_path("as", font, axes, 100 * s, tracking, tx + pad_x * s, base_y)
    if tile:
        body = (f'<rect x="{tx:.2f}" y="{ty:.2f}" width="{tw:.2f}" height="{th:.2f}" rx="{rx}" fill="{BLACK}"/>'
                f'<path d="{d}" fill="{PAPER}"/>')
    else:
        body = f'<path d="{d}" fill="{BLACK}"/>'
    return body, (tx, ty, tw, th, rx, pad_x, pad_y, s, xh, base_y)

def b_body(**kw):
    return b_parts(**kw)[0]

# ---------------- Wordmarks ----------------
def wordmark_plain(font=FONT, axes=None, size=100, tracking=0.0):
    axes = axes or {"wght": 700}
    d, w = text_path("phone-as-webcam", font, axes, size, tracking, 0, 0)
    return d, w

def wordmark_as_tile(font=FONT, axes=None, size=100, tracking=-0.02, gap=13.0, tile_h=70.0, rx=16.0, pad_x=12.0, text_tracking=-0.05):
    """phone [as] webcam with the tile spanning ascender height; coordinates relative to baseline 0, starting x 0."""
    axes = axes or {"wght": 700}
    f = load_font(font, axes)
    upm = f["head"].unitsPerEm
    xh = f["OS/2"].sxHeight / upm * size
    # base text at size; use per-word placement
    d1, w1 = text_path("phone", font, axes, size, tracking, 0, 0)
    tile_h = size * tile_h / 100.0
    tw0_100, _ = text_path("as", font, axes, 100, text_tracking, 0, 0)
    pad = size * pad_x / 100.0
    tw100 = text_path("as", font, axes, 100, text_tracking, 0, 0)[1]
    tile_w = (tw100 * size / 100.0) + 2 * pad
    tile_x = w1 + gap
    tile_y = -tile_h
    as_size = size
    # center "as" x-height box in tile
    s = tile_h / ((xh + 2 * pad) * (100.0 / size) / 100.0) if False else 1.0
    # pad top/bottom equal: pad_y = (tile_h - xh_as)/2 where xh_as = xh * as_scale
    # choose as_scale so pad = pad_x*size/100 -> xh_as = tile_h - 2*pad
    xh_as = tile_h - 2 * pad
    as_scale = xh_as / xh
    base_as = tile_y + pad + xh_as
    d_as, _ = text_path("as", font, axes, size * as_scale, text_tracking, tile_x + (tile_w - (tw100 * as_scale)) / 2, base_as)
    x2 = tile_x + tile_w + gap
    d2, w2 = text_path("webcam", font, axes, size, tracking, x2, 0)
    return d1, d_as, d2, (tile_x, tile_y, tile_w, tile_h), w2 + x2

def as_tile_wordmark(size=100, **kw):
    d1, d_as, d2, (tx, ty, tw, th), total = wordmark_as_tile(size=size, **kw)
    return (f'<path d="{d1}" fill="{BLACK}"/><rect x="{tx:.2f}" y="{ty:.2f}" width="{tw:.2f}" height="{th:.2f}" rx="{size*0.20:.2f}" fill="{BLACK}"/>'
            f'<path d="{d_as}" fill="{PAPER}"/><path d="{d2}" fill="{BLACK}"/>', total)

# Build symbol candidates
svg(a_body(), "a-symbol")
svg(c_body(), "c-symbol")
svg(b_body(), "b-symbol")

# Lockups: symbol height 256 on the left, wordmark beside it.
def make_h_lockup(name, symbol_body, symbol_vb_w, word_body, word_vb, word_x_shift, sym_scale=1.0, total_h=256):
    pass

# A lockup: symbol occupies x 0..256, wordmark starts at 300, scaled to size 92, baseline 150 (wordmark visual center ~ 113?)
# At size 92: x-height box = baseline-44.7 .. baseline; ascender box = baseline-64.4 .. baseline. Visual center = baseline-32.2.
# symbol visual center y=128. set baseline=160 -> center=127.8. Good.
dA, wA = wordmark_plain(size=92, axes={"wght": 700}, tracking=-0.01)
svg(f'<g transform="translate(0 0)">{a_body()}</g><path transform="translate(296 160)" d="{dA}" fill="{BLACK}"/>',
    "a-lockup", vb="0 0 1100 256", w=1100, h=256)

wB, totalB = as_tile_wordmark(size=92)
svg(f'<g transform="translate(0 164)">{wB}</g>', "b-lockup", vb=f"0 0 {totalB:.0f} 256", w=f"{totalB:.0f}", h=256)

# C lockup: symbol 0..220? use translation to align; wordmark at size 92 weight 700
dC, wC = wordmark_plain(size=92, axes={"wght": 700}, tracking=-0.01)
svg(f'<g transform="translate(0 0)">{c_body()}</g><path transform="translate(296 160)" d="{dC}" fill="{BLACK}"/>',
    "c-lockup", vb="0 0 1100 256", w=1100, h=256)

if __name__ == "__main__":
    print("done")
