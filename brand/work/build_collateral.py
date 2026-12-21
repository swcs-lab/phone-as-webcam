"""Build vector collateral: README banner, social card, stickers, seamless pattern."""
from pathlib import Path
import sys
sys.path.insert(0, str(Path(__file__).parent))
from textpath import text_path
import build_kit as kit

ROOT = Path(__file__).resolve().parents[1]
APPS = ROOT / "applications"; APPS.mkdir(exist_ok=True)
SOCIAL = ROOT / "social"; SOCIAL.mkdir(exist_ok=True)
SYSTEM = ROOT / "system"; SYSTEM.mkdir(exist_ok=True)

INK, PAPER, SIGNAL = kit.INK, kit.PAPER, kit.SIGNAL
GRAY = "#9C9C94"
DIM = "#6F6F69"
RULE = "#2A2A27"
FONT, MONO = kit.FONT, kit.MONO
W_MED = {"wght": 500}; W_SEMI = {"wght": 600}; W_BOLD = {"wght": 700}; M_MED = {"wght": 500}; M_SEMI = {"wght": 600}

def T(text, font, axes, size, tracking, x, y, fill, id_=None):
    d, w = text_path(text, font, axes, size, tracking, x, y)
    idattr = f' id="{id_}"' if id_ else ""
    return f'<path{idattr} d="{d}" fill="{fill}"/>', w

def sym(x, y, scale, bc, pc, rot=0):
    cx = cy = 128 * scale
    inner = kit.symbol_markup(bc, pc, gid="sym")
    return f'<g transform="translate({x} {y}) scale({scale})' + (f' rotate({rot} 128 128)' if rot else '') + f'">{inner}</g>'

def icon_tile(x, y, size, rotate=0, tile=INK, bc=PAPER, pc=SIGNAL, shadow=True):
    s = size / 256.0
    body = ''
    if shadow:
        body += f'<rect x="{x + 8}" y="{y + 10}" width="{size}" height="{size}" rx="{58*s:.2f}" fill="#000000" opacity="0.45" transform="rotate({rotate} {x + size/2} {y + size/2})"/>'
    body += f'<g transform="rotate({rotate} {x + size/2} {y + size/2})"><g transform="translate({x} {y}) scale({s})"><rect width="256" height="256" rx="58" fill="{tile}"/>{kit.symbol_markup(bc, pc, gid="tile-sym")}</g></g>'
    return body

def svg_file(path, w, h, body, title):
    path.write_text(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}" role="img" aria-labelledby="title"><title id="title">{title}</title>\n{body}\n</svg>\n', encoding="utf-8")

# ======================= README banner 1600 x 420 =======================
W, H = 1600, 420
parts = [f'<rect width="{W}" height="{H}" fill="{INK}"/>']
# subtle construction grid on the right
parts.append(f'<g stroke="#1B1B18" stroke-width="1">' + "".join(f'<path d="M {x} 0 V {H}"/>' for x in range(1200, 1600, 40)) + "".join(f'<path d="M 1200 {y} H 1600"/>' for y in range(0, H + 1, 40)) + '</g>')
parts.append(sym(58, 84, 1.0, PAPER, SIGNAL))
# wordmark
wm_x, wm_base, wm_size = 344, 231, 86
d, ww = text_path("phone-as-webcam", FONT, W_BOLD, wm_size, -0.01, wm_x, wm_base)
parts.append(f'<path id="wordmark" d="{d}" fill="{PAPER}"/>')
# tagline with Signal full stop
tag, tsize, tx, ty = "Nothing in between", 33, wm_x + 3, 300
td, tw = text_path(tag, FONT, W_MED, tsize, -0.005, tx, ty)
parts.append(f'<path id="tagline" d="{td}" fill="{PAPER}"/>')
dotd, _ = text_path(".", FONT, W_BOLD, tsize, 0, tx + tw + 0.5, ty)
parts.append(f'<path id="tagline-stop" d="{dotd}" fill="{SIGNAL}"/>')
# descriptor
desc = "ANDROID → WINDOWS  ·  H.264 + HEVC  ·  USB OR WI-FI  ·  NO ACCOUNT. NO CLOUD."
dd, dw = T(desc, MONO, M_MED, 16.5, 0.12, wm_x + 3, 348, GRAY, "descriptor")
parts.append(dd)
parts.append(f'<path d="M 64 382 H 1536" stroke="{RULE}" stroke-width="2"/>')
parts.append(icon_tile(1318, 104, 212, rotate=-7, tile=SIGNAL, bc=INK, pc=INK))
svg_file(APPS / "readme-banner.svg", W, H, "\n".join(parts), "phone-as-webcam — README banner")

# ======================= Social card 1200 x 630 =======================
W, H = 1200, 630
parts = [f'<rect width="{W}" height="{H}" fill="{INK}"/>']
# oversized low-contrast paw watermark, bottom-right
wm_s = 0.66
parts.append(f'<g transform="translate(735 268) scale({wm_s})" fill="#1C1B18"><path d="{kit.PAW_D}"/></g>')
# top-left tile + eyebrow
parts.append(icon_tile(72, 62, 88, rotate=0, tile=SIGNAL, bc=INK, pc=INK, shadow=False))
eb, _ = T("P.A.W.  /  PHONE AS WEBCAM", MONO, M_MED, 17, 0.16, 182, 100, SIGNAL, "eyebrow")
parts.append(eb)
eb2, _ = T("LOCAL. DIRECT. CLEAN-ROOM.", MONO, M_MED, 15, 0.14, 182, 128, GRAY, "eyebrow-2")
parts.append(eb2)
# tagline
tag, tsize, tx, ty = "Nothing in between", 56, 68, 243
td, tw = text_path(tag, FONT, W_MED, tsize, -0.015, tx, ty)
parts.append(f'<path id="tagline" d="{td}" fill="{PAPER}"/>')
dotd, _ = text_path(".", FONT, W_BOLD, tsize, 0, tx + tw + 1, ty)
parts.append(f'<path id="tagline-stop" d="{dotd}" fill="{SIGNAL}"/>')
# wordmark
wm_size, wm_x, wm_base = 92, 68, 396
wd, ww = text_path("phone-as-webcam", FONT, W_BOLD, wm_size, -0.01, wm_x, wm_base)
parts.append(f'<path id="wordmark" d="{wd}" fill="{PAPER}"/>')
# divider + descriptors
parts.append(f'<path d="M 72 448 H 1128" stroke="{RULE}" stroke-width="2"/>')
d1, _ = T("YOUR ANDROID PHONE AS A WEBCAM + MIC FOR WINDOWS.", MONO, M_MED, 16.5, 0.10, 72, 490, GRAY, "line-1")
d2, _ = T("NO ACCOUNT. NO CLOUD. NO VENDOR IN THE MIDDLE.", MONO, M_MED, 16.5, 0.10, 72, 518, GRAY, "line-2")
parts += [d1, d2]
# tilted orange tile bottom-right
parts.append(icon_tile(1000, 394, 144, rotate=7, tile=SIGNAL, bc=INK, pc=INK))
svg_file(SOCIAL / "social-card.svg", W, H, "\n".join(parts), "phone-as-webcam — social card")

# ======================= Stickers =======================
# round P.A.W. sticker
body = (f'<circle cx="256" cy="256" r="246" fill="#FFFFFF"/>'
        f'<circle cx="256" cy="256" r="224" fill="{SIGNAL}"/>'
        f'<g transform="translate(0 0)">{sym(102, 110, 1.22, INK, INK)}</g>')
svg_file(APPS / "sticker-round-paw.svg", 512, 512, body, "phone-as-webcam — P.A.W. round sticker")
# paw badge sticker
body = (f'<circle cx="256" cy="256" r="246" fill="{SIGNAL}"/>'
        f'<circle cx="256" cy="256" r="208" fill="{INK}"/>')
ps = 190 / kit.PAW_W; px = 256 - 190 / 2; py = 256 - kit.PAW_H * ps / 2
body += f'<g transform="translate({px:.2f} {py:.2f}) scale({ps:.5f})" fill="{SIGNAL}"><path d="{kit.PAW_D}"/></g>'
svg_file(APPS / "sticker-paw.svg", 512, 512, body, "phone-as-webcam — paw badge sticker")

# ======================= Seamless patterns =======================
def bracket_group(rot, x, y, scale, fill):
    # top-left bracket, rotated around its own 128,128 centre, then placed
    return (f'<g transform="translate({x} {y}) scale({scale}) rotate({rot} 128 128)" fill="{fill}">'
            f'<path d="{kit.TL}"/></g>')

def paw_mark(cx, cy, w, fill, rot=0):
    s = w / kit.PAW_W; h = kit.PAW_H * s
    return (f'<g transform="rotate({rot} {cx} {cy}) translate({cx - w/2:.2f} {cy - h/2:.2f}) scale({s:.6f})" fill="{fill}"><path d="{kit.PAW_D}"/></g>')

for name, bg, line, accent, accent2 in [
    ("pattern-dark", INK, "#22211E", SIGNAL, "#2A2A25"),
    ("pattern-light", PAPER, "#E2E1D9", SIGNAL, "#D5D4CA"),
]:
    S = 320
    p = [f'<rect width="{S}" height="{S}" fill="{bg}"/>']
    # 2 x 2 cells, brackets rotated in pinwheel rhythm; two are ghosts, two are line-weight
    cells = [(0, 0, 0, line), (160, 0, 90, accent2), (0, 160, 270, accent2), (160, 160, 180, line)]
    for (cx, cy, rot, col) in cells:
        p.append(bracket_group(rot, cx + 24, cy + 24, 0.44, col))
    p.append(paw_mark(240, 80, 34, accent))
    p.append(paw_mark(80, 240, 34, accent))
    svg_file(SYSTEM / f"{name}.svg", S, S, "\n".join(p), f"phone-as-webcam — {name} pattern tile")

print("collateral written")
