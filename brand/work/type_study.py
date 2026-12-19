"""Type study: outline the brand name in candidate open fonts and render a comparison sheet."""
from pathlib import Path
import sys, html
sys.path.insert(0, str(Path(__file__).parent))
from textpath import text_path

ROOT = Path(__file__).parent
OUT = ROOT / "type-study"
OUT.mkdir(exist_ok=True)

studies = [
    ("Space Grotesk 500", "SpaceGrotesk.ttf", {"wght": 500}, 0.0),
    ("Space Grotesk 700", "SpaceGrotesk.ttf", {"wght": 700}, 0.0),
    ("Archivo 600", "Archivo.ttf", {"wght": 600, "wdth": 100}, 0.0),
    ("Archivo 700 SemiCondensed", "Archivo.ttf", {"wght": 700, "wdth": 87.5}, 0.0),
    ("JetBrains Mono 600", "JetBrainsMono.ttf", {"wght": 600}, 0.0),
    ("JetBrains Mono 800", "JetBrainsMono.ttf", {"wght": 800}, -0.01),
]

parts = ['<rect width="1500" height="760" fill="#f7f7f4"/>']
y = 100
for label, file, axes, track in studies:
    d, w = text_path("phone-as-webcam", file, axes, 84, track, 60, y)
    parts.append(f'<path d="{d}" fill="#111111"/>')
    parts.append(f'<text x="62" y="{y + 42}" font-family="Segoe UI, sans-serif" font-size="18" fill="#777">{html.escape(label)} · outline width {w:.0f}px</text>')
    y += 122
svg = f'<svg xmlns="http://www.w3.org/2000/svg" width="1500" height="760" viewBox="0 0 1500 760">{"".join(parts)}</svg>'
(OUT / "type-study.svg").write_text(svg, encoding="utf-8")
print("ok", y)
