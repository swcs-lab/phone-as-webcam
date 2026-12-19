"""Outline text from variable fonts into SVG path data (for logo explorations and final wordmarks)."""
from pathlib import Path
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen

FONT_DIR = Path(__file__).parent / "fonts"


def load_font(filename: str, axes: dict | None = None) -> TTFont:
    src = FONT_DIR / filename
    key = filename.replace(".ttf", "") + "-" + "-".join(f"{k}{v}" for k, v in (axes or {}).items())
    cached = FONT_DIR / "static" / f"{key}.ttf"
    if not cached.exists():
        cached.parent.mkdir(exist_ok=True)
        font = TTFont(str(src))
        if "fvar" in font and axes:
            font = instantiateVariableFont(font, axes)
        font.save(str(cached))
    return TTFont(str(cached))


def text_path(text: str, filename: str, axes: dict | None = None, size: float = 100.0,
              tracking: float = 0.0, x: float = 0.0, baseline: float = 0.0) -> tuple[str, float]:
    """Return (path_d, advance_width). tracking is in em units, added after every glyph but the last."""
    font = load_font(filename, axes)
    cmap = font.getBestCmap()
    glyphs = font.getGlyphSet()
    hmtx = font["hmtx"].metrics
    upm = font["head"].unitsPerEm
    scale = size / upm
    pen_x = 0.0
    parts: list[str] = []
    for ch in text:
        gname = cmap[ord(ch)]
        spen = SVGPathPen(glyphs, ntos=lambda v: f"{v:.2f}".rstrip("0").rstrip("."))
        tpen = TransformPen(spen, (scale, 0, 0, -scale, x + pen_x * scale, baseline))
        glyphs[gname].draw(tpen)
        d = spen.getCommands()
        if d:
            parts.append(d)
        pen_x += hmtx[gname][0]
        if ch != text[-1]:
            pen_x += tracking * upm
    return " ".join(parts), pen_x * scale + tracking * size * (len(text) - 1)


if __name__ == "__main__":
    d, w = text_path("phone-as-webcam", "SpaceGrotesk.ttf", {"wght": 500}, 100, 0)
    print(len(d), w)
