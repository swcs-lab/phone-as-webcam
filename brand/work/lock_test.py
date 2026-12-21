import sys, json
from pathlib import Path
sys.path.insert(0, "brand/work")
from textpath import text_path
OUT = Path("brand/work/paw-final")
paw = json.loads(Path("brand/work/paw/paw-meta.json").read_text())
TL = "M 35 104 A 13 13 0 0 0 61 104 V 74 A 11 11 0 0 1 72 63 H 104 A 13 13 0 0 0 104 37 H 72 A 37 37 0 0 0 35 74 Z"
TR = "M 221 104 A 13 13 0 0 1 195 104 V 74 A 11 11 0 0 0 184 63 H 152 A 13 13 0 0 1 152 37 H 184 A 37 37 0 0 1 221 74 Z"
BL = "M 35 152 A 13 13 0 0 1 61 152 V 182 A 11 11 0 0 0 72 193 H 104 A 13 13 0 0 1 104 219 H 72 A 37 37 0 0 1 35 182 Z"
d, w = text_path("phone-as-webcam", "SpaceGrotesk.ttf", {"wght":700}, 92, -0.01, 0, 0)
for base in (146, 150, 154, 158, 162):
    s = 62/paw["w"]; h = paw["h"]*s; ox, oy = 182-31, 179-h/2
    body = f'<path fill="#111111" d="{TL} {TR} {BL}"/><g transform="translate({ox:.3f} {oy:.3f}) scale({s:.6f})" fill="#FF4F1F"><path d="{paw["d"]}"/></g>' + f'<path transform="translate(288 {base})" d="{d}" fill="#111111"/>'
    (OUT/f"lock-base{base}.svg").write_text(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1120 256" width="1120" height="256">{body}</svg>', encoding="utf-8")
print("w", w)
