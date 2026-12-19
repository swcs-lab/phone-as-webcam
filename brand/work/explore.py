"""Quick exploration sheet for phone-as-webcam symbol directions (black first)."""
from pathlib import Path
import subprocess, sys

ROOT = Path(__file__).parent
OUT = ROOT / "explore"
OUT.mkdir(exist_ok=True)
BLACK = "#111111"

def svg(body, name, title="phone-as-webcam concept"):
    s = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256" '
         f'role="img" aria-labelledby="title"><title id="title">{title}</title>{body}</svg>\n')
    (OUT / f"{name}.svg").write_text(s, encoding="utf-8")
    return OUT / f"{name}.svg"

# 1. Unfold: one continuous line starts as a portrait phone, opens into a landscape viewfinder.
#    stroke width 24; phone x 44..112, y 36..220; frame x 44..216, y 78..220; gap at top between x=92 and x=150.
svg(f'''<g fill="none" stroke="{BLACK}" stroke-width="24" stroke-linecap="round" stroke-linejoin="round">
<path d="M44 62 A 26 26 0 0 1 70 36 H 92 M 150 78 H 190 A 26 26 0 0 1 216 104 V 194 A 26 26 0 0 1 190 220 H 70 A 26 26 0 0 1 44 194 Z"/>
</g>
<circle cx="172" cy="149" r="15" fill="{BLACK}"/>''', "a-unfold")

# 2. Release: three corners of a viewfinder; the fourth corner has slipped out as a solid tile.
svg(f'''<g fill="none" stroke="{BLACK}" stroke-width="26" stroke-linecap="round" stroke-linejoin="round">
<path d="M48 108 V72 Q48 46 74 46 H110"/>
<path d="M146 46 H182 Q208 46 208 72 V108"/>
<path d="M48 146 V182 Q48 208 74 208 H110"/>
</g>
<rect x="162" y="162" width="46" height="46" rx="13" fill="{BLACK}"/>''', "b-release")

# 3. Tether: phone and screen nodes joined by a direct bar.
svg(f'''<rect x="28" y="76" width="60" height="104" rx="16" fill="{BLACK}"/>
<rect x="126" y="84" width="102" height="88" rx="16" fill="{BLACK}"/>
<rect x="80" y="116" width="54" height="24" fill="{BLACK}"/>
<circle cx="177" cy="128" r="20" fill="#ffffff"/>''', "c-tether")

# 4. Hyphen-switch: a toggle where the knob is a lens/viewfinder dot.
svg(f'''<rect x="34" y="80" width="188" height="96" rx="48" fill="none" stroke="{BLACK}" stroke-width="22"/>
<circle cx="170" cy="128" r="28" fill="{BLACK}"/>''', "d-hyphen-switch")

# 5. Unfold filled: solid phone slab and solid landscape slab fused along the bottom, separated by a gap.
svg(f'''<path fill="{BLACK}" d="M44 36 H104 A24 24 0 0 1 104 84 H84 V204 H64 A20 20 0 0 1 44 184 Z"/>
<path fill="{BLACK}" d="M136 76 H200 A36 36 0 0 1 236 112 V184 A36 36 0 0 1 200 220 H100 A24 24 0 0 1 76 196 V196 A24 24 0 0 1 100 172 H184 A12 12 0 0 0 196 160 V124 A12 12 0 0 0 184 112 H136 Z"/>''', "e-bridge")

# 6. Role-swap: portrait and landscape slabs cross; the shared square is removed.
svg(f'''<path fill="{BLACK}" fill-rule="evenodd" d="M84 28 H148 A26 26 0 0 1 174 54 V94 H196 A34 34 0 0 1 230 128 V154 A34 34 0 0 1 196 188 H174 V202 A26 26 0 0 1 148 228 H84 A26 26 0 0 1 58 202 V188 H58 A34 34 0 0 1 24 154 V128 A34 34 0 0 1 58 94 H58 V54 A26 26 0 0 1 84 28 Z
M86 106 H146 A12 12 0 0 1 158 118 V164 A12 12 0 0 1 146 176 H86 A12 12 0 0 1 74 164 V118 A12 12 0 0 1 86 106 Z"/>''', "f-roleswap")

# 7. Understudy: a portrait phone peeks from behind a landscape window, two separated solids.
svg(f'''<rect x="48" y="36" width="84" height="184" rx="24" fill="{BLACK}"/>
<rect x="104" y="88" width="124" height="100" rx="26" fill="{BLACK}" stroke="#f7f7f4" stroke-width="14"/>
<rect x="130" y="114" width="72" height="48" rx="14" fill="#f7f7f4"/>''', "g-understudy")

# 8. Pass-through: frame with a phone-shaped bite out of the left side.
svg(f'''<path fill="{BLACK}" fill-rule="evenodd" d="M72 28 H200 A40 40 0 0 1 240 68 V188 A40 40 0 0 1 200 228 H72 A28 28 0 0 1 44 200 V184 H58 A14 14 0 0 0 72 170 V86 A14 14 0 0 0 58 72 H44 V56 A28 28 0 0 1 72 28 Z M104 86 H188 A24 24 0 0 1 212 110 V146 A24 24 0 0 1 188 170 H104 Z"/>''', "h-bite")

# 9. Equals: two bars, the short one is the phone, the long one the frame.
svg(f'''<rect x="46" y="72" width="164" height="42" rx="21" fill="{BLACK}"/>
<rect x="78" y="142" width="100" height="42" rx="21" fill="{BLACK}"/>''', "i-equals")

# 10. Lens dot in a hyphen: a thick horizontal pill with two cuts making a viewfinder bracket.
svg(f'''<rect x="28" y="106" width="200" height="44" rx="22" fill="{BLACK}"/>
<circle cx="128" cy="128" r="30" fill="#f7f7f4"/>
<circle cx="128" cy="128" r="14" fill="{BLACK}"/>''', "j-hyphen-lens")

if __name__ == "__main__":
    files = sorted(OUT.glob("*.svg"))
    print("wrote", len(files), "svgs to", OUT)
