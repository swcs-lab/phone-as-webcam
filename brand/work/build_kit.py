"""Build the P.A.W. logo masters (SVG) for phone-as-webcam.

Outputs:
  brand/logo/*.svg   symbol / wordmark / horizontal / stacked, in the approved colour variants
  brand/icon/*.svg   app icon (signal, dark, maskable, small paw)
Geometry is filled outlines (no live strokes), wordmark is outlined (no live text).
"""
from pathlib import Path
import json, re, sys
sys.path.insert(0, str(Path(__file__).parent))
sys.path.insert(0, r"C:\Users\Rizki Aprita\.agents\skills\logo-design\scripts")
from textpath import text_path, load_font
import svglib

ROOT = Path(__file__).resolve().parents[1]
LOGO = ROOT / "logo"; LOGO.mkdir(exist_ok=True)
ICON = ROOT / "icon"; ICON.mkdir(exist_ok=True)

INK = "#111111"
PAPER = "#F7F7F4"
SIGNAL = "#FF4F1F"
BLACK = "#000000"
WHITE = "#FFFFFF"
FONT = "SpaceGrotesk.ttf"
MONO = "JetBrainsMono.ttf"
W_BOLD = {"wght": 700}

# ---- symbol geometry ----
TL = "M 35 104 A 13 13 0 0 0 61 104 V 74 A 11 11 0 0 1 72 63 H 104 A 13 13 0 0 0 104 37 H 72 A 37 37 0 0 0 35 74 Z"
TR = "M 221 104 A 13 13 0 0 1 195 104 V 74 A 11 11 0 0 0 184 63 H 152 A 13 13 0 0 1 152 37 H 184 A 37 37 0 0 1 221 74 Z"
BL = "M 35 152 A 13 13 0 0 1 61 152 V 182 A 11 11 0 0 0 72 193 H 104 A 13 13 0 0 1 104 219 H 72 A 37 37 0 0 1 35 182 Z"
_paw = json.loads((Path(__file__).parent / "paw" / "paw-meta.json").read_text(encoding="utf-8"))
PAW_D, PAW_W, PAW_H = _paw["d"], _paw["w"], _paw["h"]
PAW_CX, PAW_CY, PAW_TARGET_W = 182.0, 179.0, 62.0
_paw_s = PAW_TARGET_W / PAW_W
PAW_OX, PAW_OY = PAW_CX - PAW_TARGET_W / 2, PAW_CY - PAW_H * _paw_s / 2

def symbol_markup(bracket_color, paw_color, gid="symbol"):
    return (f'<g id="{gid}">\n'
            f'  <g id="brackets" fill="{bracket_color}"><path id="corner-tl" d="{TL}"/><path id="corner-tr" d="{TR}"/><path id="corner-bl" d="{BL}"/></g>\n'
            f'  <g id="paw" fill="{paw_color}" transform="translate({PAW_OX:.3f} {PAW_OY:.3f}) scale({_paw_s:.6f})"><path d="{PAW_D}"/></g>\n'
            f'</g>')

def write(path, body, vb, title):
    w, h = vb[2], vb[3]
    s = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb[0]} {vb[1]} {w} {h}" width="{w}" height="{h}" '
         f'role="img" aria-labelledby="title"><title id="title">{title}</title>\n{body}\n</svg>\n')
    path.write_text(s, encoding="utf-8")

def reframe_markup(inner, margin_x, margin_y):
    """Return (markup, viewBox) centring inner artwork's painted bbox with equal clear space."""
    probe = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4000 2000">{inner}</svg>'
    root = svglib.load_svg_from_string(probe) if hasattr(svglib, "load_svg_from_string") else None
    if root is None:
        tmp = ROOT / "work" / "_probe.svg"
        tmp.write_text(probe, encoding="utf-8")
        root = svglib.load_svg(str(tmp))[1]
    x1, y1, x2, y2 = svglib.document_geometry(root)["bbox"]
    W, H = round(x2 - x1 + 2 * margin_x), round(y2 - y1 + 2 * margin_y)
    dx, dy = round(margin_x - x1), round(margin_y - y1)
    return f'<g id="artwork" transform="translate({dx} {dy})">\n{inner}\n</g>', (0, 0, W, H)

# ---- 1. symbols ----
symbol_variants = {
    "color": (INK, SIGNAL, "phone-as-webcam — P.A.W. symbol, colour"),
    "dark": (PAPER, SIGNAL, "phone-as-webcam — P.A.W. symbol, for dark backgrounds"),
    "ink": (INK, INK, "phone-as-webcam — P.A.W. symbol, Ink"),
    "signal": (SIGNAL, SIGNAL, "phone-as-webcam — P.A.W. symbol, Signal one-colour"),
    "paper": (PAPER, PAPER, "phone-as-webcam — P.A.W. symbol, Paper"),
    "black": (BLACK, BLACK, "phone-as-webcam — P.A.W. symbol, black"),
    "white": (WHITE, WHITE, "phone-as-webcam — P.A.W. symbol, white"),
}
for key, (bc, pc, title) in symbol_variants.items():
    write(LOGO / f"phone-as-webcam-symbol-{key}.svg", symbol_markup(bc, pc), (0, 0, 256, 256), title)

# ---- 2. wordmark ----
WM_SIZE = 100.0
wm_d, wm_w = text_path("phone-as-webcam", FONT, W_BOLD, WM_SIZE, -0.01, 0, 0)
wm_inner_raw = f'<g id="wordmark"><path d="{wm_d}"/></g>'
# probe bbox independent of colour
probe = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2000 400">{wm_inner_raw.replace("<g id=\"wordmark\">", "<g id=\"wordmark\" fill=\"#000\">")}</svg>'
(ROOT / "work" / "_probe.svg").write_text(probe, encoding="utf-8")
root = svglib.load_svg(str(ROOT / "work" / "_probe.svg"))[1]
wx1, wy1, wx2, wy2 = svglib.document_geometry(root)["bbox"]
WM_PAD_X, WM_PAD_Y = 44, 40
WM_VB = (0, 0, round(wx2 - wx1 + 2 * WM_PAD_X), round(wy2 - wy1 + 2 * WM_PAD_Y))
WM_DX, WM_DY = round(WM_PAD_X - wx1), round(WM_PAD_Y - wy1)
wordmark_colors = {"ink": INK, "color": INK, "black": BLACK, "white": WHITE, "paper": PAPER, "signal": SIGNAL, "dark": PAPER}
for key, col in wordmark_colors.items():
    body = f'<g id="artwork" transform="translate({WM_DX} {WM_DY})"><g id="wordmark" fill="{col}"><path d="{wm_d}"/></g></g>'
    write(LOGO / f"phone-as-webcam-wordmark-{key}.svg", body, WM_VB, f"phone-as-webcam — wordmark, {key}")

# ---- 3. horizontal lockup ----
WM_L_SIZE = 92.0
WM_L_BASELINE = 152.0
WM_L_X = 288.0
lock_d, lock_w = text_path("phone-as-webcam", FONT, W_BOLD, WM_L_SIZE, -0.01, WM_L_X, WM_L_BASELINE)
H_MX, H_MY = 48, 54
h_probe = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 3000 600"><g id="art" fill="{INK}"><path d="{TL} {TR} {BL}"/><path d="{PAW_D}" transform="translate({PAW_OX:.3f} {PAW_OY:.3f}) scale({_paw_s:.6f})"/></g><path d="{lock_d}" fill="{INK}"/></svg>'
(ROOT / "work" / "_probe.svg").write_text(h_probe, encoding="utf-8")
root = svglib.load_svg(str(ROOT / "work" / "_probe.svg"))[1]
hx1, hy1, hx2, hy2 = svglib.document_geometry(root)["bbox"]
H_VB = (0, 0, round(hx2 - hx1 + 2 * H_MX), round(hy2 - hy1 + 2 * H_MY))
H_DX, H_DY = round(H_MX - hx1), round(H_MY - hy1)

lockup_colors = {
    "color": (INK, SIGNAL, INK),
    "dark": (PAPER, SIGNAL, PAPER),
    "ink": (INK, INK, INK),
    "signal": (SIGNAL, SIGNAL, SIGNAL),
    "paper": (PAPER, PAPER, PAPER),
    "black": (BLACK, BLACK, BLACK),
    "white": (WHITE, WHITE, WHITE),
}
for key, (bc, pc, tc) in lockup_colors.items():
    inner = (f'<g id="symbol" fill="{bc}"><path d="{TL} {TR} {BL}"/><path d="{PAW_D}" fill="{pc}" transform="translate({PAW_OX:.3f} {PAW_OY:.3f}) scale({_paw_s:.6f})"/></g>\n'
             f'<g id="wordmark" fill="{tc}"><path d="{lock_d}"/></g>')
    body = f'<g id="artwork" transform="translate({H_DX} {H_DY})">\n{inner}\n</g>'
    write(LOGO / f"phone-as-webcam-horizontal-{key}.svg", body, H_VB, f"phone-as-webcam — horizontal lockup, {key}")

# ---- 4. stacked lockup ----
# symbol 256 high on top, wordmark 70px below, centred, gap 46 (symbol bbox bottom 219 -> wordmark ascender top)
S_SIZE = 70.0
s_d, s_w = text_path("phone-as-webcam", FONT, W_BOLD, S_SIZE, -0.01, 0, 0)
S_SYM_SCALE = 1.0
S_GAP = 58.0
# place symbol at x=0..256, y=0..256; wordmark centre x=128 -> x0 = 128 - s_w/2 (approx; painted bbox reframed later)
S_WM_X = 128 - s_w / 2
S_BASE = 219 + S_GAP + 0.70 * S_SIZE  # wordmark ascender top = baseline - 0.70em
s_probe = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 3000 1200"><g fill="{INK}"><path d="{TL} {TR} {BL}"/><path d="{PAW_D}" transform="translate({PAW_OX:.3f} {PAW_OY:.3f}) scale({_paw_s:.6f})"/></g>'
           f'<path d="{s_d}" fill="{INK}" transform="translate({S_WM_X:.2f} {S_BASE:.2f})"/></svg>')
(ROOT / "work" / "_probe.svg").write_text(s_probe, encoding="utf-8")
root = svglib.load_svg(str(ROOT / "work" / "_probe.svg"))[1]
sx1, sy1, sx2, sy2 = svglib.document_geometry(root)["bbox"]
S_MX, S_MY = 54, 48
S_VB = (0, 0, round(sx2 - sx1 + 2 * S_MX), round(sy2 - sy1 + 2 * S_MY))
S_DX, S_DY = round(S_MX - sx1), round(S_MY - sy1)
stacked_colors = dict(lockup_colors)
for key, (bc, pc, tc) in stacked_colors.items():
    inner = (f'<g id="symbol" fill="{bc}"><path d="{TL} {TR} {BL}"/><path d="{PAW_D}" fill="{pc}" transform="translate({PAW_OX:.3f} {PAW_OY:.3f}) scale({_paw_s:.6f})"/></g>\n'
             f'<g id="wordmark" fill="{tc}" transform="translate({S_WM_X:.2f} {S_BASE:.2f})"><path d="{s_d}"/></g>')
    body = f'<g id="artwork" transform="translate({S_DX} {S_DY})">\n{inner}\n</g>'
    write(LOGO / f"phone-as-webcam-stacked-{key}.svg", body, S_VB, f"phone-as-webcam — stacked lockup, {key}")

# ---- 5. icons ----
def app_icon_svg(tile_color, bracket_color, paw_color, rx=116, bg_full=False, sym_scale=2.0, title="phone-as-webcam app icon"):
    cx = cy = 256.0
    if sym_scale == 2.0:
        tx, ty = 0.0, 0.0
    else:
        tx = 256 - 128 * sym_scale; ty = tx
    bg = f'<rect id="tile" x="0" y="0" width="512" height="512" rx="{rx}" fill="{tile_color}"/>' if not bg_full else f'<rect id="tile" width="512" height="512" fill="{tile_color}"/>'
    sym = (f'<g id="symbol" transform="translate({tx:.2f} {ty:.2f}) scale({sym_scale:.4f})">'
           f'<path d="{TL} {TR} {BL}" fill="{bracket_color}"/>'
           f'<path d="{PAW_D}" fill="{paw_color}" transform="translate({PAW_OX:.3f} {PAW_OY:.3f}) scale({_paw_s:.6f})"/></g>')
    return bg + "\n" + sym

write(ICON / "app-icon-signal.svg", app_icon_svg(SIGNAL, INK, INK), (0, 0, 512, 512), "phone-as-webcam app icon — Signal")
write(ICON / "app-icon-dark.svg", app_icon_svg(INK, PAPER, SIGNAL), (0, 0, 512, 512), "phone-as-webcam app icon — Ink")
write(ICON / "app-icon-paper.svg", app_icon_svg(PAPER, INK, SIGNAL), (0, 0, 512, 512), "phone-as-webcam app icon — Paper")
write(ICON / "app-icon-maskable-signal.svg", app_icon_svg(SIGNAL, INK, INK, bg_full=True, sym_scale=1.9), (0, 0, 512, 512), "phone-as-webcam maskable icon — Signal")
write(ICON / "app-icon-maskable-dark.svg", app_icon_svg(INK, PAPER, SIGNAL, bg_full=True, sym_scale=1.9), (0, 0, 512, 512), "phone-as-webcam maskable icon — Ink")
# full-bleed "any" icons for manifests / iOS (platform applies its own mask)
write(ICON / "app-icon-full-signal.svg", app_icon_svg(SIGNAL, INK, INK, bg_full=True, sym_scale=2.0), (0, 0, 512, 512), "phone-as-webcam app icon, full bleed — Signal")
write(ICON / "app-icon-full-dark.svg", app_icon_svg(INK, PAPER, SIGNAL, bg_full=True, sym_scale=2.0), (0, 0, 512, 512), "phone-as-webcam app icon, full bleed — Ink")

# small favicon / paw-only tile
paw_only_w = 288.0
po_s = paw_only_w / PAW_W
po_x, po_y = 256 - paw_only_w / 2, 256 - PAW_H * po_s / 2
write(ICON / "app-icon-paw.svg",
      f'<rect id="tile" x="0" y="0" width="512" height="512" rx="116" fill="{SIGNAL}"/>\n'
      f'<g id="paw" fill="{INK}" transform="translate({po_x:.2f} {po_y:.2f}) scale({po_s:.5f})"><path d="{PAW_D}"/></g>',
      (0, 0, 512, 512), "phone-as-webcam simplified paw icon")

print("logo masters:", len(list(LOGO.glob('*.svg'))), "icon masters:", len(list(ICON.glob('*.svg'))))
print("wordmark width", round(wm_w, 1), "wm viewBox", WM_VB, "horizontal viewBox", H_VB, "stacked viewBox", S_VB)
