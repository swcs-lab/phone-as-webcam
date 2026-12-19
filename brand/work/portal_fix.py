from pathlib import Path
OUT = Path("brand/work/explore3")
BLACK = "#111111"
def rrect(x, y, w, h, r):
    return (f"M {x + r} {y} H {x + w - r} A {r} {r} 0 0 1 {x + w} {y + r} V {y + h - r} "
            f"A {r} {r} 0 0 1 {x + w - r} {y + h} H {x + r} A {r} {r} 0 0 1 {x} {y + h - r} "
            f"V {y + r} A {r} {r} 0 0 1 {x + r} {y} Z")
def portal(name, portrait, landscape, hole):
    px, py, pw, ph, pr = portrait; lx, ly, lw, lh, lr = landscape; hx, hy, hw, hh, hr = hole
    d = " ".join([rrect(px, py, pw, ph, pr), rrect(lx, ly, lw, lh, lr), rrect(hx, hy, hw, hh, hr)])
    s = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256">'
         f'<path fill="{BLACK}" fill-rule="evenodd" d="{d}"/></svg>\n')
    (OUT / f"{name}.svg").write_text(s, encoding="utf-8")
portal("c1-base", (86, 28, 86, 200, 26), (28, 94, 200, 68, 28), (96, 100, 64, 60, 14))
portal("c2-slim", (92, 28, 72, 200, 22), (28, 100, 200, 56, 24), (97, 99, 62, 58, 12))
portal("c3-squarehole", (88, 28, 80, 200, 24), (28, 98, 200, 60, 26), (98, 98, 60, 60, 10))
portal("c4-low", (88, 24, 80, 208, 24), (28, 104, 200, 60, 26), (98, 104, 60, 60, 10))
portal("c5-asym", (86, 24, 84, 208, 24), (24, 92, 208, 64, 28), (97, 97, 62, 54, 12))
