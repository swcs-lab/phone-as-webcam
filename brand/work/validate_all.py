import json, xml.etree.ElementTree as ET
from pathlib import Path
root = Path("brand")
svgs = sorted(root.glob("**/*.svg"))
bad = []
for f in svgs:
    try:
        t = f.read_text(encoding="utf-8")
        ET.fromstring(t)
        if "<text" in t or "<image" in t or "<filter" in t:
            bad.append((str(f), "live text/image/filter"))
    except Exception as e:
        bad.append((str(f), str(e)))
print("svg files:", len(svgs), "problems:", bad)
for f in ["brand/colors.json", "brand/web/site.webmanifest"]:
    json.loads(Path(f).read_text(encoding="utf-8")); print("json ok", f)
