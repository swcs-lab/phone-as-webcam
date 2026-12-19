"""Round 2 symbol exploration."""
from pathlib import Path
import sys
sys.path.insert(0, str(Path(__file__).parent))
from textpath import text_path

ROOT = Path(__file__).parent
OUT = ROOT / "explore2"
OUT.mkdir(exist_ok=True)
BLACK = "#111111"

def svg(body, name, title="phone-as-webcam concept"):
    s = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256" '
         f'role="img" aria-labelledby="title"><title id="title">{title}</title>{body}</svg>\n')
    (OUT / f"{name}.svg").write_text(s, encoding="utf-8")

# K. One link: portrait and landscape rounded frames interlocked like chain links.
# Portrait frame: x 48..148, y 24..232, stroke 22, rx 34. Landscape: x 108..232, y 78..178, stroke 22, rx 34.
# Cuts for over-under weave at the two intersections.
svg(f'''<g fill="none" stroke="{BLACK}" stroke-width="22" stroke-linejoin="round">
<rect x="48" y="24" width="100" height="208" rx="34" stroke-dasharray="0 0"/>
<rect x="108" y="78" width="124" height="100" rx="34" stroke="#f7f7f4" stroke-width="34"/>
<rect x="108" y="78" width="124" height="100" rx="34"/>
</g>''', "k-link")

# L. Pocket: landscape window with a phone-shaped pill hole and a lens dot.
svg(f'''<path fill="{BLACK}" fill-rule="evenodd" d="M62 52 H194 A38 38 0 0 1 232 90 V166 A38 38 0 0 1 194 204 H62 A38 38 0 0 1 24 166 V90 A38 38 0 0 1 62 52 Z
M76 90 H102 A18 18 0 0 1 120 108 V148 A18 18 0 0 1 102 166 H76 A18 18 0 0 1 58 148 V108 A18 18 0 0 1 76 90 Z
M180 108 A20 20 0 1 1 179.9 108 Z"/>''', "l-pocket")

# M. Role-swap refined: slimmer slabs, less flower.
svg(f'''<path fill="{BLACK}" fill-rule="evenodd" d="M86 28 H146 A26 26 0 0 1 172 54 V94 H196 A32 32 0 0 1 228 126 V130 A32 32 0 0 1 196 162 H172 V202 A26 26 0 0 1 146 228 H86 A26 26 0 0 1 60 202 V162 H60 A32 32 0 0 1 28 130 V126 A32 32 0 0 1 60 94 H60 V54 A26 26 0 0 1 86 28 Z
M98 98 H146 A12 12 0 0 1 158 110 V146 A12 12 0 0 1 146 158 H98 A12 12 0 0 1 86 146 V110 A12 12 0 0 1 98 98 Z"/>''', "m-roleswap2")

# N. The Frame "P": rounded-square viewfinder tile; a phone-shaped bite opens its left side; solid lens dot.
svg(f'''<path fill="{BLACK}" d="M88 28 H198 A36 36 0 0 1 234 64 V192 A36 36 0 0 1 198 228 H88 A30 30 0 0 1 58 198 V188 H66 A16 16 0 0 0 82 172 V84 A16 16 0 0 0 66 68 H58 V58 A30 30 0 0 1 88 28 Z"/>
<circle cx="170" cy="128" r="24" fill="#f7f7f4"/>
<circle cx="170" cy="128" r="11" fill="{BLACK}"/>''', "n-framep")

# O. Two panes: a landscape pane; the left third is a solid phone screen and the rest an outline.
svg(f'''<rect x="30" y="66" width="196" height="124" rx="30" fill="none" stroke="{BLACK}" stroke-width="22"/>
<path fill="{BLACK}" d="M64 45 H98 A30 30 0 0 1 128 75 V181 A30 30 0 0 1 98 211 H64 A30 30 0 0 1 34 181 V75 A30 30 0 0 1 64 45 Z" stroke="#f7f7f4" stroke-width="16"/>
<circle cx="72" cy="100" r="12" fill="#f7f7f4"/>''', "o-twopanes")

# P. Counterchange: one rounded tile split by a vertical S-seam into "p" positive and "w" negative?
# Portrait slab (solid) and landscape slab (outline) share one edge exactly.
svg(f'''<path fill="{BLACK}" d="M44 60 A26 26 0 0 1 70 34 H98 A26 26 0 0 1 124 60 V222 H70 A26 26 0 0 1 44 196 Z"/>
<rect x="124" y="86" width="88" height="88" rx="24" fill="none" stroke="{BLACK}" stroke-width="22"/>
<circle cx="168" cy="130" r="13" fill="{BLACK}"/>''', "p-join")

# Q. "Shift": a rounded-square tile; a portrait phone-shaped column is shifted up out of it, leaving a notch.
svg(f'''<path fill="{BLACK}" d="M64 40 H192 A36 36 0 0 1 228 76 V180 A36 36 0 0 1 192 216 H88 A30 30 0 0 1 58 186 V98 H44 V64 A24 24 0 0 1 68 40 Z"/>''', "q-shift")

# R. Bracket + phone: viewfinder corners on the right, phone brackets on the left, continuous line?
svg(f'''<g fill="none" stroke="{BLACK}" stroke-width="24" stroke-linecap="round" stroke-linejoin="round">
<path d="M108 36 H76 A26 26 0 0 0 50 62 V194 A26 26 0 0 0 76 220 H108"/>
<path d="M148 36 H180 A26 26 0 0 1 206 62 V96"/>
<path d="M206 160 V194 A26 26 0 0 1 180 220 H148"/>
</g>
<circle cx="128" cy="128" r="16" fill="{BLACK}"/>''', "r-bracketphone")

# S. Hyphen "bridge": two rounded tiles joined by a bold hyphen, reading as a chain / dash.
svg(f'''<circle cx="62" cy="128" r="34" fill="{BLACK}"/>
<rect x="96" y="112" width="64" height="32" rx="16" fill="{BLACK}"/>
<path fill="{BLACK}" fill-rule="evenodd" d="M168 94 H206 A34 34 0 0 1 240 128 A34 34 0 0 1 206 162 H168 A34 34 0 0 1 134 128 A34 34 0 0 1 168 94 Z M184 112 A16 16 0 1 0 184 144 A16 16 0 1 0 184 112 Z"/>''', "s-bridge")

# T. "pw" set in Space Grotesk Bold for reference
d, w = text_path("pw", "SpaceGrotesk.ttf", {"wght": 700}, 180, -0.04, 0, 0)
svg(f'<path transform="translate(28 0)" fill="{BLACK}" d="{d}"/>', "t-pw-space")

if __name__ == "__main__":
    print(sorted(p.name for p in OUT.glob("*.svg")))
