"""Vectorise the user-supplied paw reference into a clean SVG path (potracer).

Output: brand/work/paw/paw-ref-trace.svg + bbox info. Coordinates normalised so the paw is 1000 units wide.
The generated `as_paw(cx, cy, w, h, color)` helper is imported by the concept/kit builders.
"""
from pathlib import Path
import json
import numpy as np
from PIL import Image
import potrace

SRC = Path(r"C:\Users\Rizki Aprita\AppData\Roaming\orca\agent-session-attachments\ac9e1c85-3310-438e-8734-a74ff321b411\orca-paste-1797702143426-686d16bc-fd42-40a9-a30e-e53d8f119dc5.png")
OUT = Path(__file__).parent / "paw"
OUT.mkdir(exist_ok=True)


def build(alphamax=1.1, opttolerance=0.25, turdsize=30, border=14, unit=1000.0):
    im = Image.open(SRC).convert("L")
    a = np.asarray(im)
    ink = a < 128
    ink[:border, :] = False; ink[-border:, :] = False; ink[:, :border] = False; ink[:, -border:] = False
    ys, xs = np.where(ink)
    x0, x1, y0, y1 = xs.min(), xs.max() + 1, ys.min(), ys.max() + 1
    crop = ink[y0:y1, x0:x1]
    bm = potrace.Bitmap(crop)
    bm.invert()  # Bitmap.__init__ already inverted once; flip back so dark pixels are the traced foreground
    curves = bm.trace(turdsize=turdsize, alphamax=alphamax, opticurve=True, opttolerance=opttolerance)
    sx = unit / (x1 - x0)
    sy = sx
    parts = []
    nseg = 0
    for curve in curves:
        sp = curve.start_point
        parts.append(f"M {sp.x * sx:.1f} {sp.y * sy:.1f}".replace(".0 ", " "))
        for seg in curve.segments:
            nseg += 1
            if seg.is_corner:
                c, e = seg.c, seg.end_point
                parts.append(f"L {c.x * sx:.1f} {c.y * sy:.1f} L {e.x * sx:.1f} {e.y * sy:.1f}")
            else:
                c1, c2, e = seg.c1, seg.c2, seg.end_point
                parts.append(f"C {c1.x * sx:.1f} {c1.y * sy:.1f} {c2.x * sx:.1f} {c2.y * sy:.1f} {e.x * sx:.1f} {e.y * sy:.1f}")
        parts.append("Z")
    d = " ".join(parts).replace(".0 ", " ").replace(".0Z", "Z")
    W = unit
    H = round((y1 - y0) * sy, 1)
    return d, W, H, nseg, len(curves), (W / H)


if __name__ == "__main__":
    d, W, H, nseg, ncurves, aspect = build()
    meta = {"d": d, "w": W, "h": H, "aspect": aspect, "segments": nseg, "curves": ncurves}
    (OUT / "paw-meta.json").write_text(json.dumps(meta), encoding="utf-8")
    print(f"curves={ncurves} segments={nseg} box={W}x{H} aspect={aspect:.4f} dlen={len(d)}")
    svg = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W:g} {H:g}" width="{W:g}" height="{H:g}">'
           f'<path d="{d}" fill="#111111"/></svg>')
    (OUT / "paw-ref-trace.svg").write_text(svg, encoding="utf-8")
