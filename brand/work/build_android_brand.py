"""Write Android brand resources (adaptive icons, notification icon, fonts, colours, themes)."""
from pathlib import Path
import json, shutil

ROOT = Path(__file__).resolve().parents[2]
BRAND = ROOT / "brand"
RES = ROOT / "android" / "app" / "src" / "main" / "res"

paw = json.loads((BRAND / "work" / "paw" / "paw-meta.json").read_text(encoding="utf-8"))
PAW_D, PAW_W, PAW_H = paw["d"], paw["w"], paw["h"]
TL = "M 35 104 A 13 13 0 0 0 61 104 V 74 A 11 11 0 0 1 72 63 H 104 A 13 13 0 0 0 104 37 H 72 A 37 37 0 0 0 35 74 Z"
TR = "M 221 104 A 13 13 0 0 1 195 104 V 74 A 11 11 0 0 0 184 63 H 152 A 13 13 0 0 1 152 37 H 184 A 37 37 0 0 1 221 74 Z"
BL = "M 35 152 A 13 13 0 0 1 61 152 V 182 A 11 11 0 0 0 72 193 H 104 A 13 13 0 0 1 104 219 H 72 A 37 37 0 0 1 35 182 Z"
BRACKETS = f"{TL} {TR} {BL}"
ps = 62.0 / PAW_W
pox, poy = 182 - 31.0, 179 - PAW_H * ps / 2

def write(rel, text):
    p = RES / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(text, encoding="utf-8")
    print("wrote", p.relative_to(ROOT))

# ---- colours ----
write("values/colors.xml", """<?xml version="1.0" encoding="utf-8"?>
<resources>
    <!-- phone-as-webcam — Outpaw palette (brand/colors.json) -->
    <color name="pw_signal">#FF4F1F</color>
    <color name="pw_ink">#111111</color>
    <color name="pw_paper">#F7F7F4</color>
    <color name="pw_night">#1B1B19</color>
    <color name="pw_graphite">#454540</color>
    <color name="pw_muted">#9C9C94</color>
    <color name="pw_mist">#E4E3DC</color>
    <color name="pw_white">#FFFFFF</color>
    <color name="ic_launcher_background">@color/pw_signal</color>
</resources>
""")

# ---- adaptive launcher foreground + monochrome + notification icon ----
# 108dp adaptive canvas; the 256-unit Outpaw grid is scaled to 72dp and centred (18dp margins).
outer_t = 18.0
outer_s = 72.0 / 256.0
foreground = f"""<?xml version="1.0" encoding="utf-8"?>
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    android:width="108dp"
    android:height="108dp"
    android:viewportWidth="108"
    android:viewportHeight="108">
    <group android:translateX="{outer_t:g}" android:translateY="{outer_t:g}" android:scaleX="{outer_s:.6f}" android:scaleY="{outer_s:.6f}">
        <path android:fillColor="#111111" android:pathData="{BRACKETS}" />
        <group android:translateX="{pox:.3f}" android:translateY="{poy:.3f}" android:scaleX="{ps:.6f}" android:scaleY="{ps:.6f}">
            <path android:fillColor="#111111" android:pathData="{PAW_D}" />
        </group>
    </group>
</vector>
"""
write("drawable/ic_launcher_foreground.xml", foreground)

mono = foreground.replace("#111111", "#FFFFFF")
write("drawable/ic_launcher_monochrome.xml", mono)

# notification small icon: 24dp monochrome paw (system tints it)
stat_s = 20.0 / PAW_W
stat_x = (24.0 - 20.0) / 2
stat_y = (24.0 - PAW_H * stat_s) / 2
write("drawable/ic_stat_paw.xml", f"""<?xml version="1.0" encoding="utf-8"?>
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    android:width="24dp"
    android:height="24dp"
    android:viewportWidth="24"
    android:viewportHeight="24">
    <group android:translateX="{stat_x:.3f}" android:translateY="{stat_y:.3f}" android:scaleX="{stat_s:.6f}" android:scaleY="{stat_s:.6f}">
        <path android:fillColor="#FFFFFFFF" android:pathData="{PAW_D}" />
    </group>
</vector>
""")

for name in ("ic_launcher.xml", "ic_launcher_round.xml"):
    write(f"mipmap-anydpi-v26/{name}", """<?xml version="1.0" encoding="utf-8"?>
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/ic_launcher_background" />
    <foreground android:drawable="@drawable/ic_launcher_foreground" />
    <monochrome android:drawable="@drawable/ic_launcher_monochrome" />
</adaptive-icon>
""")

# ---- fonts ----
font_dir = RES / "font"
font_dir.mkdir(parents=True, exist_ok=True)
for src, dst in [
    ("SpaceGrotesk-Medium.ttf", "space_grotesk_medium.ttf"),
    ("SpaceGrotesk-Bold.ttf", "space_grotesk_bold.ttf"),
    ("JetBrainsMono-Medium.ttf", "jetbrains_mono_medium.ttf"),
    ("JetBrainsMono-SemiBold.ttf", "jetbrains_mono_semibold.ttf"),
]:
    shutil.copyfile(BRAND / "fonts" / src, font_dir / dst)
    print("copied font", dst)

# ---- themes ----
base_items = """    <item name="android:windowBackground">@color/pw_paper</item>
    <item name="android:statusBarColor">@color/pw_paper</item>
    <item name="android:windowLightStatusBar">true</item>
    <item name="android:colorAccent">@color/pw_signal</item>
    <item name="android:colorPrimary">@color/pw_ink</item>
    <item name="android:windowNoTitle">true</item>
    <item name="android:fontFamily">@font/space_grotesk_medium</item>"""
write("values/themes.xml", f"""<?xml version="1.0" encoding="utf-8"?>
<resources>
    <style name="Theme.PhoneAsWebcam" parent="@android:style/Theme.Material.Light.NoActionBar">
{base_items}
    </style>
</resources>
""")
v27_items = base_items + """
    <item name="android:navigationBarColor">@color/pw_paper</item>
    <item name="android:windowLightNavigationBar">true</item>"""
write("values-v27/themes.xml", f"""<?xml version="1.0" encoding="utf-8"?>
<resources>
    <style name="Theme.PhoneAsWebcam" parent="@android:style/Theme.Material.Light.NoActionBar">
{v27_items}
    </style>
</resources>
""")
v31_items = v27_items + """
    <item name="android:windowSplashScreenBackground">@color/pw_signal</item>
    <item name="android:windowSplashScreenAnimatedIcon">@mipmap/ic_launcher</item>"""
write("values-v31/themes.xml", f"""<?xml version="1.0" encoding="utf-8"?>
<resources>
    <style name="Theme.PhoneAsWebcam" parent="@android:style/Theme.Material.Light.NoActionBar">
{v31_items}
    </style>
</resources>
""")
