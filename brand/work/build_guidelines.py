"""Build the phone-as-webcam brand guidelines: 6-page HTML, page PNGs and PDF."""
from pathlib import Path
import shutil, subprocess, sys, tempfile, os
sys.path.insert(0, r"C:\Users\Rizki Aprita\.agents\skills\logo-design\scripts")
import render_png

ROOT = Path(__file__).resolve().parents[1]
BOARD = ROOT / "board"; BOARD.mkdir(exist_ok=True)
PAGES = BOARD / "pages"; PAGES.mkdir(exist_ok=True)
FONTS = ROOT / "work" / "fonts" / "static"

def rel(p):
    """Path relative to the brand/ folder, for a portable guidelines.html."""
    return Path(p).resolve().relative_to(ROOT.resolve()).as_posix()

BASE_TAG = f'<base href="{ROOT.resolve().as_uri()}/">'

def img(p, style="", cls=""):
    c = f' class="{cls}"' if cls else ""
    return f'<img{c} src="{rel(p)}" style="{style}" alt="">'

CSS = f"""
@font-face {{ font-family:'Space Grotesk'; src:url('fonts/SpaceGrotesk-Medium.ttf') format('truetype'); font-weight:500; }}
@font-face {{ font-family:'Space Grotesk'; src:url('fonts/SpaceGrotesk-Bold.ttf') format('truetype'); font-weight:700; }}
@font-face {{ font-family:'JetBrains Mono'; src:url('fonts/JetBrainsMono-Medium.ttf') format('truetype'); font-weight:500; }}
@font-face {{ font-family:'JetBrains Mono'; src:url('fonts/JetBrainsMono-SemiBold.ttf') format('truetype'); font-weight:600; }}
@page {{ size: 13.333in 8.333in; margin: 0; }}
:root {{ --ink:#111111; --paper:#F7F7F4; --signal:#FF4F1F; --gray:#6F6F69; --rule:#DEDED6; --graphite:#454540; --mist:#E4E3DC; --night:#1B1B19; }}
* {{ box-sizing:border-box; margin:0; padding:0; }}
html, body {{ -webkit-print-color-adjust:exact; print-color-adjust:exact; }}
body {{ font-family:'Space Grotesk', sans-serif; font-weight:500; color:var(--ink); background:#cccccc; }}
.page {{ width:1280px; height:800px; position:relative; overflow:hidden; background:var(--paper); page-break-after:always; break-after:page; }}
.page:last-child {{ page-break-after:auto; break-after:auto; }}
.page.dark {{ background:var(--ink); color:var(--paper); }}
.pad {{ padding:52px 64px 0 64px; position:relative; height:100%; }}
.kicker {{ font-family:'JetBrains Mono'; font-weight:500; font-size:11.5px; letter-spacing:.17em; text-transform:uppercase; color:var(--signal); }}
.mono {{ font-family:'JetBrains Mono'; font-weight:500; letter-spacing:.10em; text-transform:uppercase; }}
.muted {{ color:var(--gray); }}
.dim {{ color:#8E8E86; }}
h1 {{ font-weight:700; font-size:46px; line-height:1.02; letter-spacing:-.025em; margin-top:13px; }}
h2 {{ font-weight:700; font-size:25px; line-height:1.08; letter-spacing:-.015em; }}
.lead {{ font-size:18.5px; line-height:1.38; letter-spacing:-.005em; }}
.small {{ font-size:13.5px; line-height:1.45; }}
.tiny {{ font-family:'JetBrains Mono'; font-weight:500; font-size:10.5px; line-height:1.5; letter-spacing:.12em; text-transform:uppercase; }}
.orange {{ color:var(--signal); }}
.paper {{ color:var(--paper); }}
.rule {{ height:1px; background:var(--rule); }}
.rule.dark {{ background:#2B2B28; }}
.footer {{ position:absolute; left:64px; right:64px; bottom:26px; display:flex; justify-content:space-between; align-items:center; border-top:1px solid var(--rule); padding-top:11px; font-family:'JetBrains Mono'; font-size:10px; letter-spacing:.14em; text-transform:uppercase; color:#8E8E86; }}
.dark .footer {{ border-color:#2B2B28; color:#7E7E76; }}
.card {{ background:#FFFFFF; border-radius:22px; border:1px solid #E9E8E1; }}
.chip {{ display:inline-flex; align-items:center; gap:8px; background:#FFFFFF; border:1px solid var(--rule); border-radius:999px; padding:7px 13px; font-family:'JetBrains Mono'; font-size:11px; font-weight:500; letter-spacing:.04em; white-space:nowrap; }}
.tag {{ font-family:'JetBrains Mono'; font-weight:500; font-size:10.5px; letter-spacing:.14em; text-transform:uppercase; color:var(--gray); }}
"""

def footer(n, dark=False):
    return f'<div class="footer"><span>phone-as-webcam — brand guidelines · v1.0</span><span>P.A.W. / phone as webcam</span><span>{n:02d} / 06</span></div>'

# ---------------------------------------------------------------- cover
cover = f"""
<div class="page dark">
  <div style="position:absolute;inset:0;background-image:linear-gradient(#1A1A17 1px, transparent 1px), linear-gradient(90deg, #1A1A17 1px, transparent 1px);background-size:64px 64px;opacity:.55"></div>
  <div style="position:absolute;right:-150px;top:274px;width:690px;opacity:.95">{img(ROOT/'work'/'paw-final'/'cover-paw.svg','width:690px;opacity:.13;filter:brightness(0) invert(1);')}</div>
  <div class="pad">
    <div style="display:flex;justify-content:space-between;align-items:center">
      <div class="kicker">Brand guidelines · v1.0</div>
      <div class="tiny dim">December 2026 · P.A.W.</div>
    </div>
    <div style="margin-top:88px;margin-left:-6px">{img(ROOT/'logo'/'phone-as-webcam-horizontal-dark.svg','width:900px;display:block')}</div>
    <div style="font-size:64px;font-weight:500;letter-spacing:-.035em;line-height:1;margin-top:46px;margin-left:6px">Nothing in between<span class="orange">.</span></div>
    <div class="lead dim" style="margin-top:22px;margin-left:8px;max-width:600px;color:#A9A9A1">Your Android phone as a webcam and microphone for Windows.<br>Local, direct, clean-room.</div>
    <div style="position:absolute;right:64px;top:132px;width:256px;transform:rotate(7deg);filter:drop-shadow(14px 18px 0 rgba(0,0,0,.55))">{img(ROOT/'icon'/'app-icon-signal.svg','width:256px;display:block')}</div>
    <div style="position:absolute;left:70px;bottom:96px;display:flex;gap:14px;align-items:center">
      <span class="tiny orange">P.A.W.</span><span class="tiny" style="color:#6E6E66">Phone As Webcam — the initials were hiding in the name.</span>
    </div>
  </div>
  {footer(1, True)}
</div>
"""

# ---------------------------------------------------------------- mark
clearbox = f"""
<div style="position:relative;width:310px;height:284px;display:flex;align-items:center;justify-content:center">
  <div style="position:absolute;inset:24px 28px;border:1.5px dashed var(--signal);border-radius:18px"></div>
  {img(ROOT/'logo'/'phone-as-webcam-symbol-color.svg','width:212px;display:block;position:relative')}
  <div class="tiny orange" style="position:absolute;left:50%;top:0;transform:translateX(-50%);background:#fff;padding:0 8px">clear space x</div>
</div>
<div class="tiny" style="color:var(--gray);text-align:center;letter-spacing:.06em;text-transform:none;font-size:10.5px">x = one bracket arm = 26 units on the 256 grid</div>"""
mark = f"""
<div class="page">
  <div class="pad">
    <div style="display:flex;justify-content:space-between;align-items:flex-end">
      <div><div class="kicker">01 · The mark</div><h1>P.A.W.</h1></div>
      <div class="lead" style="width:610px;margin-bottom:3px">Three corners of a viewfinder hold their place. The fourth slips out as a paw print. Your phone doesn't have to become new hardware — it just steps out of its frame and into the camera's.</div>
    </div>
    <div style="display:grid;grid-template-columns:440px 1fr;gap:36px;margin-top:24px">
      <div class="card" style="height:432px;padding:16px 20px 18px;display:flex;flex-direction:column;align-items:center;justify-content:space-between">
        {clearbox}
        <div style="display:flex;gap:8px;flex-wrap:wrap;justify-content:center">
          <span class="chip">Symbol 24 px / 8 mm</span><span class="chip">Horizontal 180 px / 42 mm</span><span class="chip">Stacked 110 px / 28 mm</span>
        </div>
        <div class="tiny" style="color:var(--gray);text-align:center">Below 24 px, use the app tile. Never redraw the paw by hand.</div>
      </div>
      <div>
        <div style="display:grid;grid-template-columns:1fr 1fr;gap:14px">
          <div style="background:#fff;border:1px solid #E9E8E1;border-radius:16px;padding:15px 17px 16px">
            <div class="tag orange">01 · Three corners</div>
            <div class="small" style="margin-top:7px;line-height:1.42">Filled 26-unit monoline, 24-unit corner radius, 13-unit round caps. The missing bottom-right corner is the release.</div>
          </div>
          <div style="background:#fff;border:1px solid #E9E8E1;border-radius:16px;padding:15px 17px 16px">
            <div class="tag orange">02 · One escapee</div>
            <div class="small" style="margin-top:7px;line-height:1.42">The reference paw, redrawn as one smooth vector shape. 62 units wide, centred in the freed corner with 34-unit gaps.</div>
          </div>
          <div style="background:#fff;border:1px solid #E9E8E1;border-radius:16px;padding:15px 17px 16px">
            <div class="tag orange">03 · Then the words</div>
            <div class="small" style="margin-top:7px;line-height:1.42">Space Grotesk Bold, always lowercase, −0.01em tracking. Outlined in every master — don't retype it in the font.</div>
          </div>
          <div style="background:#fff;border:1px solid #E9E8E1;border-radius:16px;padding:15px 17px 16px">
            <div class="tag orange">04 · The wink</div>
            <div class="small" style="margin-top:7px;line-height:1.42"><b>P.A.W.</b> is hiding in the name: Phone As Webcam. It belongs in eyebrows, stickers and footers — never as a replacement for the name.</div>
          </div>
        </div>
        <div style="display:grid;grid-template-columns:1.35fr 1fr;gap:14px;margin-top:16px">
          <div class="card" style="height:150px;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:9px;padding:10px 18px">
            {img(ROOT/'logo'/'phone-as-webcam-horizontal-color.svg','height:86px;display:block;max-width:100%')}
            <div class="tag" style="text-align:center">Horizontal · default for headers and README</div>
          </div>
          <div class="card" style="height:150px;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:7px;padding:8px 10px">
            {img(ROOT/'logo'/'phone-as-webcam-stacked-color.svg','height:98px;display:block;max-width:100%')}
            <div class="tag" style="text-align:center;font-size:9.5px">Stacked · square or narrow spaces</div>
          </div>
        </div>
      </div>
    </div>
  </div>
  {footer(2)}
</div>
"""

# ---------------------------------------------------------------- colour
def swatch(bg, fg, name, hexv, rgb, cmyk, panto, role, border=False):
    b = "border:1px solid #D9D8D0;" if border else ""
    return f"""<div style="background:{bg};color:{fg};{b}border-radius:22px;padding:22px 24px 20px;height:206px;display:flex;flex-direction:column;justify-content:space-between">
      <div><div class="tag" style="color:{fg};opacity:.7">{name}</div><div style="font-size:37px;font-weight:700;letter-spacing:-.03em;margin-top:5px;line-height:1">{hexv}</div></div>
      <div><div class="tiny" style="opacity:.72;letter-spacing:.06em;text-transform:none;font-size:10.5px">RGB {rgb} · CMYK {cmyk}</div>
      <div class="tiny" style="opacity:.72;letter-spacing:.06em;text-transform:none;font-size:10.5px;margin-top:2px">Pantone {panto} (approx.)</div>
      <div class="small" style="margin-top:9px;font-size:12.5px;line-height:1.3;font-weight:500">{role}</div></div></div>"""

def pair(bg, logo, label, sub, border=False):
    b = "border:1px solid #D9D8D0;" if border else ""
    return f"""<div style="flex:1"><div style="background:{bg};{b}border-radius:16px;height:112px;display:flex;align-items:center;justify-content:center">{img(logo,'width:84px;display:block')}</div>
      <div class="tiny" style="margin-top:8px;letter-spacing:.10em;font-size:9.5px">{label}</div><div class="tag" style="font-size:9.5px;letter-spacing:.04em;text-transform:none;margin-top:2px">{sub}</div></div>"""

colour = f"""
<div class="page">
  <div class="pad">
    <div style="display:flex;justify-content:space-between;align-items:flex-end">
      <div><div class="kicker">02 · Colour</div><h1>Orange. Paper. Ink.</h1></div>
      <div class="lead" style="width:350px;margin-bottom:2px;font-size:16px">Signal is the only loud colour. Ink does the talking; Paper gives it room. The category lives in blue — this system doesn't.</div>
    </div>
    <div style="display:grid;grid-template-columns:repeat(3,1fr);gap:18px;margin-top:22px">
      {swatch('var(--signal)','#111111','Signal','#FF4F1F','255 79 31','0 69 88 0','1655 C','Paw, app tile, live states, one accent.')}
      {swatch('var(--ink)','#F7F7F4','Ink','#111111','17 17 17','0 0 0 93','Black 6 C','Wordmark, brackets, body text.')}
      {swatch('#F7F7F4','#111111','Paper','#F7F7F4','247 247 244','0 0 1 3','Warm Gray 1 C','Warm background, reversed type, breathing room.', True)}
    </div>
    <div style="display:grid;grid-template-columns:1.5fr 1fr;gap:30px;margin-top:22px">
      <div>
        <div style="display:flex;justify-content:space-between;align-items:baseline"><div class="tag">Approved pairs</div><div class="tiny" style="letter-spacing:.08em;color:var(--gray)">Ink + Paper carry the layout · Signal is an event</div></div>
        <div style="display:flex;gap:14px;margin-top:10px">
          {pair('#F7F7F4', ROOT/'logo'/'phone-as-webcam-symbol-color.svg', 'Paper · Ink + Signal', 'Default light surface', True)}
          {pair('#111111', ROOT/'logo'/'phone-as-webcam-symbol-dark.svg', 'Ink · Paper + Signal', 'Dark UI, README, terminal')}
          {pair('#FF4F1F', ROOT/'logo'/'phone-as-webcam-symbol-ink.svg', 'Signal · Ink only', 'Tile, sticker, loud moment')}
        </div>
        <div style="display:flex;height:14px;border-radius:999px;overflow:hidden;margin-top:20px;border:1px solid #D9D8D0">
          <div style="width:62%;background:var(--ink)"></div><div style="width:30%;background:var(--paper)"></div><div style="width:8%;background:var(--signal)"></div>
        </div>
        <div style="display:flex;justify-content:space-between;margin-top:7px" class="tiny"><span>Ink ~62%</span><span>Paper ~30%</span><span class="orange">Signal ~8%</span></div>
        <div class="small muted" style="margin-top:15px;line-height:1.42">Ink on Paper <b>17.6 : 1</b> · Ink on Signal <b>5.7 : 1</b> · Signal on Ink <b>5.7 : 1</b> · Signal on Paper <b>3.1 : 1</b> — paw, marks and large graphics only, never small text.</div>
      </div>
      <div>
        <div class="tag">Neutrals &amp; dark surfaces</div>
        <div style="display:grid;grid-template-columns:1fr 1fr 1fr;gap:10px;margin-top:10px">
          <div style="height:58px;border-radius:12px;background:#454540"></div><div style="height:58px;border-radius:12px;background:#E4E3DC;border:1px solid #D9D8D0"></div><div style="height:58px;border-radius:12px;background:#1B1B19"></div>
        </div>
        <div style="display:grid;grid-template-columns:1fr 1fr 1fr;gap:10px;margin-top:8px">
          <div><div class="tiny" style="letter-spacing:.08em">Graphite</div><div class="tag" style="text-transform:none;letter-spacing:.03em">#454540 · secondary text</div></div>
          <div><div class="tiny" style="letter-spacing:.08em">Mist</div><div class="tag" style="text-transform:none;letter-spacing:.03em">#E4E3DC · rules, UI</div></div>
          <div><div class="tiny" style="letter-spacing:.08em">Night</div><div class="tag" style="text-transform:none;letter-spacing:.03em">#1B1B19 · surfaces</div></div>
        </div>
        <div style="background:#fff;border:1px solid #E9E8E1;border-radius:16px;padding:14px 16px;margin-top:16px">
          <div class="tag orange">Print notes</div>
          <div class="small" style="margin-top:5px;line-height:1.4">Pantone values are starting approximations — proof Signal on uncoated stock before a large run. In one-colour print, use Ink (or Paper on dark) and let form carry the mark.</div>
        </div>
      </div>
    </div>
  </div>
  {footer(3)}
</div>
"""

# ---------------------------------------------------------------- type & voice
tt = "".join(f'<div style="display:flex;gap:20px;padding:9px 0;border-top:1px solid var(--rule)"><div style="width:30px" class="tag orange">0{i+1}</div><div style="flex:1"><div style="font-size:16.5px;font-weight:700;letter-spacing:-.01em;line-height:1.2">“{s}”</div><div class="small muted" style="margin-top:2px;font-size:12.5px">Instead of “{n}”</div></div></div>' for i, (s, n) in enumerate([
    ("Your phone. Already a camera.", "Unlock the power of seamless visual collaboration."),
    ("No account. No cloud. No vendor in the middle.", "Cloud-native, enterprise-grade streaming."),
    ("Built from the spec, not from someone else's binary.", "Next-generation, AI-powered video."),
]))
type_page = f"""
<div class="page">
  <div class="pad">
    <div style="display:flex;justify-content:space-between;align-items:flex-end">
      <div><div class="kicker">03 · Type &amp; voice</div><h1>Space Grotesk + JetBrains Mono.</h1></div>
      <div class="lead" style="width:390px;margin-bottom:2px;font-size:16px">Space Grotesk is friendly enough for a paw and exact enough for a protocol. JetBrains Mono is the machine talking: commands, labels, telemetry.</div>
    </div>
    <div style="display:grid;grid-template-columns:1fr 1fr;gap:18px;margin-top:20px">
      <div class="card" style="padding:17px 24px;height:248px;position:relative;overflow:hidden">
        <div style="display:flex;justify-content:space-between"><div class="tag">Display &amp; body</div><div class="tag">OFL 1.1</div></div>
        <div style="font-size:132px;font-weight:700;letter-spacing:-.06em;line-height:.92;margin-top:2px">Aa</div>
        <div class="small" style="margin-top:0;letter-spacing:.01em;line-height:1.3;font-size:12.5px">ABCDEFGHIJKLMNOPQRSTUVWXYZ<br>abcdefghijklmnopqrstuvwxyz 0123456789</div>
        <div style="position:absolute;right:24px;bottom:17px;text-align:right"><div style="font-weight:700;font-size:20px;letter-spacing:-.02em">Space Grotesk</div><div class="tag" style="margin-top:2px">Bold 700 · Medium 500</div></div>
      </div>
      <div style="background:var(--ink);color:var(--paper);border-radius:22px;padding:17px 24px;height:248px;position:relative;overflow:hidden">
        <div style="display:flex;justify-content:space-between"><div class="tag orange">Code, labels, telemetry</div><div class="tag dim">OFL 1.1</div></div>
        <div style="font-family:'JetBrains Mono';font-weight:500;font-size:108px;letter-spacing:-.08em;line-height:.98;margin-top:2px">Aa</div>
        <div style="font-family:'JetBrains Mono';font-size:12px;line-height:1.65;color:#B9B9B1;margin-top:0"><span class="orange">$</span> phone-as-webcam --connect 192.168.1.8:4699<br><span class="orange">→</span> ANDROID → WINDOWS / USB OR WI-FI / 48 kHz</div>
        <div style="position:absolute;right:24px;bottom:17px;text-align:right"><div style="font-family:'JetBrains Mono';font-weight:600;font-size:17px">JetBrains Mono</div><div class="tag dim" style="margin-top:2px">Medium 500 · SemiBold 600</div></div>
      </div>
    </div>
    <div style="display:grid;grid-template-columns:repeat(3,1fr);gap:14px;margin-top:13px">
      <div style="background:#fff;border:1px solid #E9E8E1;border-radius:16px;padding:11px 15px"><div class="tag orange">Wordmark</div><div class="small" style="margin-top:4px;line-height:1.38;font-size:12.5px">Always use the supplied SVG. Outlined from Space Grotesk Bold at −0.01em: the type licence is OFL, the drawing is ours.</div></div>
      <div style="background:#fff;border:1px solid #E9E8E1;border-radius:16px;padding:11px 15px"><div class="tag orange">Tagline</div><div class="small" style="margin-top:4px;line-height:1.38;font-size:12.5px">“Nothing in between.” Space Grotesk Medium, sentence case, always with the Signal full stop.</div></div>
      <div style="background:#fff;border:1px solid #E9E8E1;border-radius:16px;padding:11px 15px"><div class="tag orange">Labels &amp; code</div><div class="small" style="margin-top:4px;line-height:1.38;font-size:12.5px">JetBrains Mono 500, uppercase, +0.12–0.16em tracking, 10.5–14 px. Real arrows → in copy, ASCII in commands.</div></div>
    </div>
    <div style="display:grid;grid-template-columns:300px 1fr;gap:26px;margin-top:15px;align-items:start">
      <div><div class="tag">Voice</div><div style="font-size:25px;font-weight:700;letter-spacing:-.02em;line-height:1.08;margin-top:6px">Direct. Exact.<br>Quietly clever.</div><div class="small muted" style="margin-top:8px;line-height:1.4">Write like a good README: say what it does, cut the adjectives, let the engineering be the flex. The paw earns one wink — not a joke in every sentence.</div></div>
      <div>{tt}</div>
    </div>
  </div>
  {footer(4)}
</div>
"""

# ---------------------------------------------------------------- in use
inuse = f"""
<div class="page dark">
  <div class="pad">
    <div style="display:flex;justify-content:space-between;align-items:flex-end">
      <div><div class="kicker">04 · In use</div><h1>In the repo, the dock, the terminal.</h1></div>
      <div class="lead" style="width:390px;margin-bottom:2px;font-size:16px;color:#B9B9B1">The mark has to survive a 3 a.m. bug report as well as a launch post. Three filled corners and one paw: no gradients, no hairlines, no effects.</div>
    </div>
    <div style="display:grid;grid-template-columns:700px 1fr;gap:20px;margin-top:20px">
      <div>
        <div style="background:#191917;border:1px solid #2B2B28;border-radius:18px;padding:12px">{img(ROOT/'applications'/'readme-banner.png','width:100%;display:block;border-radius:10px')}</div>
        <div style="display:flex;justify-content:space-between;margin-top:7px"><div class="tiny" style="letter-spacing:.10em">README banner</div><div class="tiny dim" style="letter-spacing:.08em">1600 × 420</div></div>
        <div style="display:flex;gap:14px;margin-top:14px">
          <div style="flex:1;background:#191917;border:1px solid #2B2B28;border-radius:18px;padding:14px;display:flex;align-items:center;justify-content:space-around">
            {img(ROOT/'icon'/'app-icon-signal.svg','width:80px;display:block')}{img(ROOT/'icon'/'app-icon-dark.svg','width:80px;display:block')}{img(ROOT/'icon'/'app-icon-paw.svg','width:80px;display:block')}
          </div>
          <div style="width:140px;background:#191917;border:1px solid #2B2B28;border-radius:18px;padding:12px;display:flex;align-items:center;justify-content:center">{img(ROOT/'applications'/'sticker-round-paw.png','width:92px;display:block;transform:rotate(-8deg)')}</div>
          <div style="width:140px;background:#F7F7F4;border-radius:18px;padding:12px;display:flex;flex-direction:column;justify-content:center;align-items:center;color:var(--ink)"><div style="display:flex;align-items:center;gap:7px;background:#fff;border:1px solid #DEDED6;border-radius:7px 7px 0 0;padding:6px 8px;font-size:9px;font-weight:700;white-space:nowrap">{img(ROOT/'web'/'favicon-16.png','width:14px;height:14px')} phone-as-webcam</div><div style="width:100%;height:26px;background:#fff;border:1px solid #DEDED6;border-top:0;border-radius:0 0 7px 7px;display:flex;align-items:center;padding:0 7px" class="tag">https://…</div></div>
        </div>
        <div style="display:flex;justify-content:space-between;margin-top:7px"><div class="tiny" style="letter-spacing:.10em">App tiles · round sticker · browser tab</div><div class="tiny dim" style="letter-spacing:.08em">Signal, Ink, paw-simple</div></div>
        <div style="display:flex;gap:14px;align-items:center;margin-top:22px;padding-top:16px;border-top:1px solid #2B2B28">
          <div class="tiny orange" style="letter-spacing:.12em;white-space:nowrap">One-colour fallback</div>
          <div class="small" style="color:#A9A9A1;line-height:1.42;font-size:12.5px">Ink on Paper, Paper on Ink, or Paper on Signal. On a busy photograph, put the mark on an Ink or Paper panel; never drop the wordmark straight onto the image.</div>
        </div>
      </div>
      <div>
        <div style="background:#191917;border:1px solid #2B2B28;border-radius:18px;padding:12px">{img(ROOT/'social'/'social-card.png','width:100%;display:block;border-radius:10px')}</div>
        <div style="display:flex;justify-content:space-between;margin-top:7px"><div class="tiny" style="letter-spacing:.10em">Social / Open Graph card</div><div class="tiny dim" style="letter-spacing:.08em">1200 × 630</div></div>
        <div style="display:flex;gap:14px;margin-top:14px">
          <div style="flex:1;border:1px solid #2B2B28;border-radius:18px;padding:12px;background:#191917"><div style="border-radius:10px;overflow:hidden;line-height:0">{img(ROOT/'system'/'pattern-dark.svg','width:100%;display:block')}</div><div class="tiny" style="margin-top:9px;letter-spacing:.10em">Pattern tile · 320 × 320</div></div>
          <div style="width:158px;border:1px solid #2B2B28;border-radius:18px;padding:14px;background:#191917;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:9px">{img(ROOT/'web'/'favicon-48.png','width:52px;display:block')}{img(ROOT/'web'/'favicon-32.png','width:32px;display:block')}{img(ROOT/'web'/'favicon-16.png','width:16px;display:block')}<div class="tiny dim" style="font-size:9px">16 / 32 / 48 px</div></div>
        </div>
      </div>
    </div>
  </div>
  {footer(5, True)}
</div>
"""

# ---------------------------------------------------------------- guardrails & handover
def dont(title, inner, note):
    return f"""<div style="background:#fff;border:1px solid #E9E8E1;border-radius:16px;padding:12px 14px;height:166px;display:flex;flex-direction:column">
      <div style="flex:1;display:flex;align-items:center;justify-content:center;overflow:hidden">{inner}</div>
      <div style="font-size:12.5px;font-weight:700;line-height:1.2;margin-top:7px"><span class="orange">✕</span> {title}</div>
      <div class="tag" style="text-transform:none;letter-spacing:.02em;font-size:9.5px;margin-top:3px;line-height:1.3">{note}</div></div>"""

guard = f"""
<div class="page">
  <div class="pad">
    <div style="display:flex;justify-content:space-between;align-items:flex-end">
      <div><div class="kicker">05 · Guardrails &amp; handover</div><h1>Keep the corners. Let the paw out.</h1></div>
      <div class="lead" style="width:360px;margin-bottom:2px;font-size:16px">Five rules protect the mark; everything else is yours to build with. Use the supplied files — never re-draw or re-type them.</div>
    </div>
    <div style="display:grid;grid-template-columns:repeat(4,1fr);gap:13px;margin-top:20px">
      {dont("Don't stretch or squash", img(ROOT/'logo'/'phone-as-webcam-horizontal-color.svg','width:214px;height:68px;display:block'), 'Lock aspect ratio. Scale from a corner.')}
      {dont("Don't rotate or mirror", img(ROOT/'logo'/'phone-as-webcam-symbol-color.svg','width:92px;display:block;transform:rotate(24deg)'), 'The frame stays level. Always.')}
      {dont("Don't re-colour parts", img(ROOT/'logo'/'phone-as-webcam-symbol-color.svg','width:104px;display:block;filter:hue-rotate(190deg) saturate(1.6)'), 'Approved colourways only.')}
      {dont("Don't put Signal text on Paper", '<div style="text-align:center"><div style="font-family:JetBrains Mono,monospace;font-size:15px;font-weight:600;color:#FF4F1F;letter-spacing:.04em">Signal on Paper</div><div style="font-size:11px;color:#FF4F1F;margin-top:4px">reads at 3.1 : 1 — too soft for small text</div></div>', 'Use Ink for text; keep Signal for graphics.')}
    </div>
    <div style="display:grid;grid-template-columns:1.25fr 1fr;gap:18px;margin-top:18px">
      <div class="card" style="padding:18px 20px">
        <div class="tag orange">What is in the folder</div>
        <div style="display:grid;grid-template-columns:1fr 1fr;gap:7px 18px;margin-top:9px" class="small">
          <div><b>logo/</b> symbol, wordmark, horizontal, stacked — colour, dark, ink, signal, black, white</div>
          <div><b>icon/</b> Signal, Ink, Paper and maskable app tiles; paw-simple favicon source</div>
          <div><b>web/</b> favicon.ico + SVG + PNGs, apple-touch, manifest, head snippet</div>
          <div><b>social/</b> avatars 1024 px, social card 1200 × 630 (SVG + PNG)</div>
          <div><b>applications/</b> README banner, round stickers (SVG + PNG)</div>
          <div><b>system/</b> seamless pattern tile, light + dark; <b>fonts/</b> OFL licences</div>
        </div>
      </div>
      <div class="card" style="padding:18px 20px">
        <div class="tag orange">Open items before launch</div>
        <div class="small" style="margin-top:8px;line-height:1.48">
          <b>1 · Clearance.</b> Run a trademark search and reverse-image search for the paw-in-viewfinder mark; this kit is not legal clearance.<br>
          <b>2 · Proof.</b> Check Signal against a physical Pantone guide before print production.<br>
          <b>3 · Ship.</b> Wire the app tile into the Android launcher and Windows packaging; the files here are ready.
        </div>
      </div>
    </div>
    <div style="display:flex;gap:10px;flex-wrap:wrap;margin-top:15px">
      <span class="chip">Space Grotesk · SIL OFL 1.1</span><span class="chip">JetBrains Mono · SIL OFL 1.1</span><span class="chip">Wordmark outlined</span><span class="chip">Brackets filled · no live strokes</span><span class="chip">Paw: owner-supplied reference, vectorised</span>
    </div>
  </div>
  {footer(6)}
</div>
"""

# ---------------------------------------------------------------- assemble
pages = [cover, mark, colour, type_page, inuse, guard]
TITLE = "<title>phone-as-webcam — brand guidelines</title>"
# portable file (relative paths) for the repo
portable = f"<!doctype html><html lang='en'><head><meta charset='utf-8'>{TITLE}<style>{CSS}</style></head><body>{''.join(pages)}</body></html>"
(ROOT / "guidelines.html").write_text(portable, encoding="utf-8")
# rendering copy: <base> makes relative paths resolve from brand/ even when the file sits in a temp folder
render_doc = f"<!doctype html><html lang='en'><head><meta charset='utf-8'>{BASE_TAG}{TITLE}<style>{CSS}</style></head><body>{''.join(pages)}</body></html>"
render_html = ROOT / "work" / "_guidelines-render.html"
render_html.write_text(render_doc, encoding="utf-8")

# per-page PNGs
for i, page in enumerate(pages, 1):
    solo = f"<!doctype html><html lang='en'><head><meta charset='utf-8'>{BASE_TAG}<style>{CSS} body{{background:transparent}} .page{{margin:0}}</style></head><body>{page}</body></html>"
    tmp = PAGES / f"_page-{i:02d}.html"
    tmp.write_text(solo, encoding="utf-8")
    out = PAGES / f"page-{i:02d}.png"
    render_png.screenshot_html(str(tmp), str(out), 1280, 800)
    tmp.unlink(missing_ok=True)
    print("wrote", out)

# PDF via Chrome headless print
chrome = render_png.find_chrome()
if chrome:
    pdf = BOARD / "phone-as-webcam-guidelines.pdf"
    with tempfile.TemporaryDirectory() as prof:
        cmd = [chrome, "--headless=new", "--disable-gpu", "--no-pdf-header-footer", f"--user-data-dir={prof}",
               f"--print-to-pdf={pdf}", render_html.resolve().as_uri()]
        r = subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=120)
        print("pdf:", pdf, "ok" if pdf.exists() else "FAILED", r.returncode)
        render_html.unlink(missing_ok=True)
