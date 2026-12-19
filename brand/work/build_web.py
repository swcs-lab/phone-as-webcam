"""Render raster icon deliverables (web/PWA/favicon/social avatar) from the SVG masters."""
from pathlib import Path
import json, subprocess, sys, shutil
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
ICON = ROOT / "icon"
WEB = ROOT / "web"; WEB.mkdir(exist_ok=True)
SOCIAL = ROOT / "social"; SOCIAL.mkdir(exist_ok=True)
RENDER = r"C:\Users\Rizki Aprita\.agents\skills\logo-design\scripts\render_png.py"

def render(svg, out, size=None, width=None, height=None, bg=None):
    cmd = [sys.executable, RENDER, str(svg), "-o", str(out)]
    if size: cmd += ["--size", str(size)]
    if width: cmd += ["--width", str(width)]
    if height: cmd += ["--height", str(height)]
    if bg: cmd += ["--bg", bg]
    subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL)

# favicon + rounded app icon (transparent outside the squircle)
fav = ICON / "app-icon-signal.svg"
for s in (16, 32, 48):
    render(fav, WEB / f"favicon-{s}.png", size=s)
shutil.copyfile(fav, WEB / "favicon.svg")
# multi-resolution ICO from the three PNGs
ims = [Image.open(WEB / f"favicon-{s}.png").convert("RGBA") for s in (16, 32, 48)]
ims[0].save(WEB / "favicon.ico", format="ICO", sizes=[(16, 16), (32, 32), (48, 48)], append_images=ims[1:])

# PWA / homescreen icons (full bleed, platform mask applies)
for name, svg, size in [
    ("icon-192.png", ICON / "app-icon-full-signal.svg", 192),
    ("icon-512.png", ICON / "app-icon-full-signal.svg", 512),
    ("icon-dark-512.png", ICON / "app-icon-full-dark.svg", 512),
    ("apple-touch-icon.png", ICON / "app-icon-full-signal.svg", 180),
    ("maskable-512.png", ICON / "app-icon-maskable-signal.svg", 512),
    ("maskable-dark-512.png", ICON / "app-icon-maskable-dark.svg", 512),
]:
    render(svg, WEB / name, size=size)

(WEB / "site.webmanifest").write_text(json.dumps({
    "name": "phone-as-webcam",
    "short_name": "phone-as-webcam",
    "description": "Your Android phone as a webcam and microphone for Windows. Local, direct, clean-room.",
    "start_url": "/",
    "display": "standalone",
    "background_color": "#111111",
    "theme_color": "#FF4F1F",
    "icons": [
        {"src": "/icon-192.png", "sizes": "192x192", "type": "image/png", "purpose": "any"},
        {"src": "/icon-512.png", "sizes": "512x512", "type": "image/png", "purpose": "any"},
        {"src": "/maskable-512.png", "sizes": "512x512", "type": "image/png", "purpose": "maskable"},
    ],
}, indent=2) + "\n", encoding="utf-8")

(WEB / "head-snippet.html").write_text('''<!-- phone-as-webcam brand icons -->
<link rel="icon" href="/favicon.ico" sizes="any">
<link rel="icon" href="/favicon.svg" type="image/svg+xml">
<link rel="apple-touch-icon" href="/apple-touch-icon.png">
<link rel="manifest" href="/site.webmanifest">
<meta name="theme-color" content="#FF4F1F">
<meta property="og:image" content="/social-card.png">
''', encoding="utf-8")

# social avatars
render(ICON / "app-icon-signal.svg", SOCIAL / "avatar-1024.png", size=1024)
render(ICON / "app-icon-dark.svg", SOCIAL / "avatar-dark-1024.png", size=1024)
render(ICON / "app-icon-paw.svg", SOCIAL / "avatar-paw-1024.png", size=1024)

print("web icons written:", sorted(p.name for p in WEB.iterdir()))
