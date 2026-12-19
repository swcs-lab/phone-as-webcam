from pathlib import Path
import json
OUT = Path("brand/work/outpaw"); OUT.mkdir(parents=True, exist_ok=True)
paw = json.loads(Path("brand/work/paw/paw-meta.json").read_text())
d = paw["d"]
TL = "M 35 104 A 13 13 0 0 0 61 104 V 74 A 11 11 0 0 1 72 63 H 104 A 13 13 0 0 0 104 37 H 72 A 37 37 0 0 0 35 74 Z"
TR = "M 221 104 A 13 13 0 0 1 195 104 V 74 A 11 11 0 0 0 184 63 H 152 A 13 13 0 0 1 152 37 H 184 A 37 37 0 0 1 221 74 Z"
BL = "M 35 152 A 13 13 0 0 1 61 152 V 182 A 11 11 0 0 0 72 193 H 104 A 13 13 0 0 1 104 219 H 72 A 37 37 0 0 1 35 182 Z"
for name, color in [("filled", "#111111")]:
    body = f'<path fill="{color}" d="{TL} {TR} {BL}"/>'
    s = 62 / paw["w"]; h = paw["h"] * s; ox, oy = 182 - 31, 179 - h/2
    body += f'<g transform="translate({ox:.3f} {oy:.3f}) scale({s:.6f})" fill="{color}"><path d="{d}"/></g>'
    (OUT / f"outpaw-{name}.svg").write_text(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256">{body}</svg>', encoding="utf-8")
    # on orange tile
    (OUT / f"outpaw-{name}-tile.svg").write_text(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256"><rect width="256" height="256" rx="58" fill="#FF4F1F"/>{body}</svg>', encoding="utf-8")
    # dark, paper brackets + orange paw
    body2 = f'<path fill="#F7F7F4" d="{TL} {TR} {BL}"/>' + f'<g transform="translate({ox:.3f} {oy:.3f}) scale({s:.6f})" fill="#FF4F1F"><path d="{d}"/></g>'
    (OUT / f"outpaw-{name}-dark.svg").write_text(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256"><rect width="256" height="256" fill="#111111"/>{body2}</svg>', encoding="utf-8")
print("ok")
