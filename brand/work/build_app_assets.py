"""Build runtime assets for the Windows GUI and Android launcher from the brand kit."""
from pathlib import Path
import shutil, subprocess, sys
from PIL import Image

ROOT = Path(__file__).resolve().parents[2]          # repo root
BRAND = ROOT / "brand"
RENDER = r"C:\Users\Rizki Aprita\.agents\skills\logo-design\scripts\render_png.py"
TMP = ROOT / "brand" / "work" / "_app-assets"
TMP.mkdir(exist_ok=True)

def render(svg, out, width=None, height=None, size=None, bg=None):
    cmd = [sys.executable, RENDER, str(svg), "-o", str(out)]
    if width: cmd += ["--width", str(width)]
    if height: cmd += ["--height", str(height)]
    if size: cmd += ["--size", str(size)]
    if bg: cmd += ["--bg", bg]
    subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL)

def rgba_raw(src, out):
    im = Image.open(src).convert("RGBA")
    out.write_bytes(im.tobytes())
    print(out.relative_to(ROOT), im.size, len(out.read_bytes()))

# ---------- Windows GUI assets ----------
ui_assets = ROOT / "crates" / "ui" / "assets"
ui_assets.mkdir(parents=True, exist_ok=True)
render(BRAND / "logo" / "phone-as-webcam-horizontal-color.svg", TMP / "horizontal.png", width=480, height=120)
rgba_raw(TMP / "horizontal.png", ui_assets / "brand-horizontal.rgba")
render(BRAND / "icon" / "app-icon-paw.svg", TMP / "tray.png", size=64)
rgba_raw(TMP / "tray.png", ui_assets / "tray-paw.rgba")

# app.ico (window / taskbar)
ico_sizes = [256, 128, 64, 48, 32, 24, 16]
ims = []
for s in ico_sizes:
    p = TMP / f"icon-{s}.png"
    render(BRAND / "icon" / "app-icon-signal.svg", p, size=s)
    ims.append(Image.open(p).convert("RGBA"))
ico_path = ui_assets / "app.ico"
ims[0].save(ico_path, format="ICO", sizes=[(s, s) for s in ico_sizes], append_images=ims[1:])
print(ico_path.relative_to(ROOT), ico_path.stat().st_size, "bytes", Image.open(ico_path).info.get("sizes"))
# Canonical brand icon for the Windows executable resource, Inno Setup and shortcuts.
brand_ico = BRAND / "icon" / "app.ico"
brand_ico.write_bytes(ico_path.read_bytes())
print(brand_ico.relative_to(ROOT), brand_ico.stat().st_size, "bytes")

# ---------- Android launcher + notification assets ----------
res = ROOT / "android" / "app" / "src" / "main" / "res"

# legacy launcher PNGs (signal tile, transparent rounded corners)
for folder, px in [("mdpi", 48), ("hdpi", 72), ("xhdpi", 96), ("xxhdpi", 144), ("xxxhdpi", 192)]:
    d = res / f"mipmap-{folder}"; d.mkdir(parents=True, exist_ok=True)
    render(BRAND / "icon" / "app-icon-signal.svg", d / "ic_launcher.png", size=px)

# round legacy icons: build an SVG with circular Signal background + Ink symbol
paw = __import__("json").loads((BRAND / "work" / "paw" / "paw-meta.json").read_text(encoding="utf-8"))
round_icon_svg = (BRAND / "work" / "paw-final" / "round-icon.svg")
TL = "M 35 104 A 13 13 0 0 0 61 104 V 74 A 11 11 0 0 1 72 63 H 104 A 13 13 0 0 0 104 37 H 72 A 37 37 0 0 0 35 74 Z"
TR = "M 221 104 A 13 13 0 0 1 195 104 V 74 A 11 11 0 0 0 184 63 H 152 A 13 13 0 0 1 152 37 H 184 A 37 37 0 0 1 221 74 Z"
BL = "M 35 152 A 13 13 0 0 1 61 152 V 182 A 11 11 0 0 0 72 193 H 104 A 13 13 0 0 1 104 219 H 72 A 37 37 0 0 1 35 182 Z"
ps = 62.0 / paw["w"]; pox, poy = 182 - 31.0, 179 - paw["h"] * ps / 2
round_icon_svg.write_text(
    f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512" width="512" height="512">'
    f'<circle cx="256" cy="256" r="256" fill="#FF4F1F"/>'
    f'<g transform="translate(61 61) scale(1.5234)">'
    f'<path fill="#111111" d="{TL} {TR} {BL}"/>'
    f'<path fill="#111111" d="{paw["d"]}" transform="translate({pox:.3f} {poy:.3f}) scale({ps:.6f})"/></g></svg>', encoding="utf-8")
for folder, px in [("mdpi", 48), ("hdpi", 72), ("xhdpi", 96), ("xxhdpi", 144), ("xxxhdpi", 192)]:
    d = res / f"mipmap-{folder}"
    render(round_icon_svg, d / "ic_launcher_round.png", size=px)
print("android launcher PNGs written")

