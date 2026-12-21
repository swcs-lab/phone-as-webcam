import json
from pathlib import Path
m = json.loads(Path("brand/work/paw/paw-meta.json").read_text())
svg = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {m["w"]:g} {m["h"]:g}"><path d="{m["d"]}" fill="#FF4F1F"/></svg>'
Path("brand/work/paw-final/cover-paw.svg").write_text(svg, encoding="utf-8")
print("cover paw ok")
