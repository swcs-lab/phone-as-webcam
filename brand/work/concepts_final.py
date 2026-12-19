"""Write the three refined concept files (symbols + horizontal lockups) into brand/concepts/."""
from pathlib import Path
import sys
sys.path.insert(0, str(Path(__file__).parent))
from textpath import text_path, load_font

ROOT = Path(__file__).resolve().parents[1]          # brand/
OUT = ROOT / "concepts"
OUT.mkdir(exist_ok=True)
BLACK = "#111111"
PAPER = "#f7f7f4"
FONT = "SpaceGrotesk.ttf"
W_BOLD = {"wght": 700}

def write(name, body, vb, title):
    w, h = vb[2], vb[3]
    s = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb[0]} {vb[1]} {w} {h}" width="{w}" height="{h}" '
         f'role="img" aria-labelledby="title"><title id="title">{title}</title>\n{body}\n</svg>\n')
    (OUT / name).write_text(s, encoding="utf-8")

def reframe(name, out_name=None, pad=None, pad_y=None, title=None):
    """Centre the real painted bbox in a clean canvas with equal clear space, wrapping the art in one translate group."""
    import re, sys as _sys
    _sys.path.insert(0, r"C:\Users\Rizki Aprita\.agents\skills\logo-design\scripts")
    import svglib
    p = OUT / name
    raw = p.read_text(encoding="utf-8")
    root = svglib.load_svg(str(p))[1]
    x1, y1, x2, y2 = svglib.document_geometry(root)["bbox"]
    cw, ch = x2 - x1, y2 - y1
    pad = int(round(cw * 0.04)) if pad is None else pad
    pad_y = pad if pad_y is None else pad_y
    W, H = round(cw + 2 * pad), round(ch + 2 * pad_y)
    dx, dy = round(pad - x1), round(pad_y - y1)
    inner = re.search(r"</title>\s*(.*?)\s*</svg>", raw, re.S).group(1)
    t = title or re.search(r"<title[^>]*>(.*?)</title>", raw).group(1)
    body = f'<g id="artwork" transform="translate({dx} {dy})">\n{inner}\n</g>'
    write(out_name or name, body, (0, 0, W, H), t)

# ============ A · Open Frame ============
# One continuous 24-unit line: starts at the top-right of a portrait phone, runs down its left side,
# across the bottom and opens into a wider landscape frame; a solid 32-diameter dot marks the live point.
SW = 24
A_PATH = ("M 92 28 H 66 A 30 30 0 0 0 36 58 V 198 A 30 30 0 0 0 66 228 H 190 "
          "A 30 30 0 0 0 220 198 V 94 A 30 30 0 0 0 190 64 H 150")
A_SYM = (f'<g id="symbol" fill="none" stroke="{BLACK}" stroke-width="{SW}" stroke-linecap="round" stroke-linejoin="round">'
         f'<path id="line" d="{A_PATH}"/></g>\n'
         f'<circle id="live-dot" cx="168" cy="146" r="16" fill="{BLACK}"/>')
write("open-frame-symbol.svg", A_SYM, (0, 0, 256, 256), "phone-as-webcam — Open Frame symbol")

dA, wA = text_path("phone-as-webcam", FONT, W_BOLD, 92, -0.01, 0, 0)
word_x, base_y = 288, 160
vbA = (0, 0, round(word_x + wA + 26), 312)
a_lock = (f'<g id="symbol" transform="translate(6 28)">\n{A_SYM}\n</g>\n'
          f'<g id="wordmark" transform="translate({word_x} {base_y + 28})"><path d="{dA}" fill="{BLACK}"/></g>')
write("open-frame-lockup.svg", a_lock, vbA, "phone-as-webcam — Open Frame horizontal lockup")

# ============ B · Alias ============
def as_tile(size=256, scale=0.76, rx=64, pad_x=12.0, pad_y=10.7, track=-0.05, fill=BLACK, text_fill=PAPER, bg=False, bg_color=BLACK):
    f = load_font(FONT, W_BOLD)
    xh = f["OS/2"].sxHeight / f["head"].unitsPerEm * 100
    _, w100 = text_path("as", FONT, W_BOLD, 100, track, 0, 0)
    th0, tw0 = xh + 2 * pad_y, w100 + 2 * pad_x
    th = size * scale
    s = th / th0
    tw = tw0 * s
    tx, ty = (size - tw) / 2, (size - th) / 2
    base_y = ty + pad_y * s + xh * s
    d, _ = text_path("as", FONT, W_BOLD, 100 * s, track, tx + pad_x * s, base_y)
    body = f'<rect id="tile" x="{tx:.2f}" y="{ty:.2f}" width="{tw:.2f}" height="{th:.2f}" rx="{rx}" fill="{fill}"/>'
    if bg:
        body = f'<rect id="tile" x="0" y="0" width="{size}" height="{size}" rx="{rx}" fill="{fill}"/>'
    body += f'<path id="as" d="{d}" fill="{text_fill}"/>'
    return body, (tx, ty, tw, th)

b_sym, _ = as_tile()
write("alias-symbol.svg", f'<g id="symbol">\n{b_sym}\n</g>', (-60, 0, 376, 256), "phone-as-webcam — Alias symbol")
reframe("alias-symbol.svg", pad=14, pad_y=14, title="phone-as-webcam — Alias symbol")

def alias_wordmark(size=92, tracking=-0.02, gap=13.0, tile_h=70.0, rx=None, pad_x=12.0, text_track=-0.05, fill=BLACK, tile_fill=BLACK, text_in_tile=PAPER):
    f = load_font(FONT, W_BOLD)
    xh = f["OS/2"].sxHeight / f["head"].unitsPerEm * size
    d1, w1 = text_path("phone", FONT, W_BOLD, size, tracking, 0, 0)
    th = size * tile_h / 100.0
    tw100 = text_path("as", FONT, W_BOLD, 100, text_track, 0, 0)[1]
    pad = size * pad_x / 100.0
    tw = tw100 * size / 100.0 + 2 * pad
    tx, ty = w1 + gap, -th
    xh_as = th - 2 * pad
    as_scale = xh_as / xh
    base_as = ty + pad + xh_as
    d_as, _ = text_path("as", FONT, W_BOLD, size * as_scale, text_track, tx + (tw - tw100 * as_scale) / 2, base_as)
    x2 = tx + tw + gap
    d2, w2 = text_path("webcam", FONT, W_BOLD, size, tracking, x2, 0)
    r = rx if rx is not None else size * 0.20
    body = (f'<path d="{d1}" fill="{fill}"/><rect x="{tx:.2f}" y="{ty:.2f}" width="{tw:.2f}" height="{th:.2f}" rx="{r:.2f}" fill="{tile_fill}"/>'
            f'<path d="{d_as}" fill="{text_in_tile}"/><path d="{d2}" fill="{fill}"/>')
    return body, x2 + w2

wB, wb_width = alias_wordmark(size=92)
pad_l = 16
b_lock = f'<g id="wordmark" transform="translate({pad_l} 160)">\n{wB}\n</g>'
vbB = (0, 0, round(wb_width + pad_l * 2), 256)
write("alias-lockup.svg", b_lock, vbB, "phone-as-webcam — Alias wordmark lockup")

# ============ C · Outframe ============
C_SYM = (f'<g id="brackets" fill="none" stroke="{BLACK}" stroke-width="26" stroke-linecap="round" stroke-linejoin="round">'
         f'<path id="corner-tl" d="M 48 104 V 76 Q 48 50 74 50 H 104"/>'
         f'<path id="corner-tr" d="M 152 50 H 182 Q 208 50 208 76 V 104"/>'
         f'<path id="corner-bl" d="M 48 152 V 180 Q 48 206 74 206 H 104"/></g>\n'
         f'<rect id="corner-released" x="160" y="158" width="48" height="48" rx="13" fill="{BLACK}"/>')
write("outframe-symbol.svg", C_SYM, (0, 0, 256, 256), "phone-as-webcam — Outframe symbol")

dC, wC = text_path("phone-as-webcam", FONT, W_BOLD, 92, -0.01, 0, 0)
vbC = (0, 0, round(word_x + wC + 26), 312)
c_lock = (f'<g id="symbol" transform="translate(12 28)">\n{C_SYM}\n</g>\n'
          f'<g id="wordmark" transform="translate({word_x} {base_y + 28})"><path d="{dC}" fill="{BLACK}"/></g>')
write("outframe-lockup.svg", c_lock, vbC, "phone-as-webcam — Outframe horizontal lockup")

# Centre every lockup on its true painted geometry with equal clear space.
reframe("open-frame-lockup.svg", pad=48, pad_y=54, title="phone-as-webcam — Open Frame horizontal lockup")
reframe("alias-lockup.svg", pad=38, pad_y=54, title="phone-as-webcam — Alias wordmark lockup")
reframe("outframe-lockup.svg", pad=48, pad_y=54, title="phone-as-webcam — Outframe horizontal lockup")

print("wordmark widths:", round(wA, 1), round(wC, 1), "alias:", round(wb_width, 1))
print("viewBoxes:", vbA, vbB, vbC)
