"""Round 5 final concept files: paw-infused directions A (Openpaw), B (P.A.W.), C (P.A.W.)."""
from pathlib import Path
import re, sys
sys.path.insert(0, str(Path(__file__).parent))
sys.path.insert(0, r"C:\Users\Rizki Aprita\.agents\skills\logo-design\scripts")
from textpath import text_path, load_font
import svglib

ROOT = Path(__file__).resolve().parents[1]          # brand/
OUT = ROOT / "concepts"
OUT.mkdir(exist_ok=True)
BLACK = "#111111"
PAPER = "#f7f7f4"
FONT = "SpaceGrotesk.ttf"
MONO = "JetBrainsMono.ttf"
W_BOLD = {"wght": 700}
W_MONO = {"wght": 500}

# ---------- paw geometry: traced from the supplied reference (brand/work/paw_trace.py) ----------
import json
_paw = json.loads((Path(__file__).parent / "paw" / "paw-meta.json").read_text(encoding="utf-8"))
PAW_D, PAW_W, PAW_H = _paw["d"], _paw["w"], _paw["h"]

def paw(cx, cy, w, color=BLACK):
    """Reference paw, centred at (cx, cy), scaled to width w (aspect preserved)."""
    s = w / PAW_W
    h = PAW_H * s
    return (f'<g transform="translate({cx - w / 2:.2f} {cy - h / 2:.2f}) scale({s:.6f})" fill="{color}">'
            f'<path d="{PAW_D}"/></g>')

def write(name, body, vb, title):
    w, h = vb[2], vb[3]
    s = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb[0]} {vb[1]} {w} {h}" width="{w}" height="{h}" '
         f'role="img" aria-labelledby="title"><title id="title">{title}</title>\n{body}\n</svg>\n')
    (OUT / name).write_text(s, encoding="utf-8")

def reframe(name, pad=None, pad_y=None, title=None):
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
    write(name, f'<g id="artwork" transform="translate({dx} {dy})">\n{inner}\n</g>', (0, 0, W, H), t)

# ================= A · Openpaw =================
A_PATH = ("M 92 28 H 66 A 30 30 0 0 0 36 58 V 198 A 30 30 0 0 0 66 228 H 190 "
          "A 30 30 0 0 0 220 198 V 94 A 30 30 0 0 0 190 64 H 150")
A_SYM = (f'<g id="frame" fill="none" stroke="{BLACK}" stroke-width="24" stroke-linecap="round" stroke-linejoin="round">'
         f'<path id="line" d="{A_PATH}"/></g>\n'
         f'<g id="live-paw">{paw(164, 146, 68)}</g>')
write("openpaw-symbol.svg", A_SYM, (0, 0, 256, 256), "phone-as-webcam — Openpaw symbol")

dA, wA = text_path("phone-as-webcam", FONT, W_BOLD, 92, -0.01, 0, 0)
word_x, base_y = 288, 160
a_lock = (f'<g id="symbol" transform="translate(0 0)">\n{A_SYM}\n</g>\n'
          f'<g id="wordmark" transform="translate({word_x} {base_y})"><path d="{dA}" fill="{BLACK}"/></g>')
write("openpaw-lockup.svg", a_lock, (0, 0, round(word_x + wA + 30), 256), "phone-as-webcam — Openpaw horizontal lockup")
reframe("openpaw-lockup.svg", pad=48, pad_y=54, title="phone-as-webcam — Openpaw horizontal lockup")

# ================= B · P.A.W. =================
B_SYM = (f'<rect id="tile" x="24" y="24" width="208" height="208" rx="58" fill="{BLACK}"/>\n'
         f'<g id="paw">{paw(128, 128, 134, color=PAPER)}</g>')
write("paw-symbol.svg", B_SYM, (0, 0, 256, 256), "phone-as-webcam — P.A.W. symbol")

# Lockup: smaller tile + wordmark + mono subline explaining the initials.
sub, _ = text_path("P.A.W.  /  PHONE AS WEBCAM", MONO, W_MONO, 19, 0.16, 0, 0)
dw, ww = text_path("phone-as-webcam", FONT, W_BOLD, 86, -0.01, 0, 0)
tile_s = 0.60
tile_x, tile_y = 24, 128 - 128 * tile_s
word_x2, base_y2 = 188, 153
b_lock = (f'<g id="symbol" transform="translate({tile_x} {tile_y}) scale({tile_s})">\n{B_SYM}\n</g>\n'
          f'<g id="wordmark" transform="translate({word_x2} {base_y2})"><path d="{dw}" fill="{BLACK}"/></g>\n'
          f'<g id="descriptor" transform="translate({word_x2 + 3} {base_y2 + 33})"><path d="{sub}" fill="{BLACK}"/></g>')
write("paw-lockup.svg", b_lock, (0, 0, 1000, 256), "phone-as-webcam — P.A.W. horizontal lockup")
reframe("paw-lockup.svg", pad=44, pad_y=44, title="phone-as-webcam — P.A.W. horizontal lockup")

# ================= C · P.A.W. =================
BRACKETS = (f'<g id="brackets" fill="none" stroke="{BLACK}" stroke-width="26" stroke-linecap="round" stroke-linejoin="round">'
            f'<path id="corner-tl" d="M 48 104 V 76 Q 48 50 74 50 H 104"/>'
            f'<path id="corner-tr" d="M 152 50 H 182 Q 208 50 208 76 V 104"/>'
            f'<path id="corner-bl" d="M 48 152 V 180 Q 48 206 74 206 H 104"/></g>')
C_SYM = BRACKETS + f'\n<g id="paw">{paw(182, 179, 62)}</g>'
write("paw-concept-symbol.svg", C_SYM, (0, 0, 256, 256), "phone-as-webcam — P.A.W. symbol")

dC, wC = text_path("phone-as-webcam", FONT, W_BOLD, 92, -0.01, 0, 0)
c_lock = (f'<g id="symbol" transform="translate(0 0)">\n{C_SYM}\n</g>\n'
          f'<g id="wordmark" transform="translate({word_x} {base_y})"><path d="{dC}" fill="{BLACK}"/></g>')
write("paw-concept-lockup.svg", c_lock, (0, 0, round(word_x + wC + 30), 256), "phone-as-webcam — P.A.W. horizontal lockup")
reframe("paw-concept-lockup.svg", pad=48, pad_y=54, title="phone-as-webcam — P.A.W. horizontal lockup")

print("A w", round(wA, 1), "B w", round(ww, 1), "C w", round(wC, 1))
