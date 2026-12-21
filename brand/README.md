# phone-as-webcam — brand identity kit · v1.0

![phone-as-webcam — Nothing in between.](applications/readme-banner.png)

**P.A.W.** — three corners of a viewfinder hold their place; the fourth slips out as a paw print. Your phone doesn't have to become new hardware; it just steps out of its frame and into the camera's. The initials were hiding in the name all along: **P**hone **A**s **W**ebcam → **P.A.W.**

- **Tagline:** Nothing in between.
- **Colours:** Signal `#FF4F1F` · Ink `#111111` · Paper `#F7F7F4` (+ Graphite, Mist, Night neutrals)
- **Type:** Space Grotesk (display/body) + JetBrains Mono (code/labels), both SIL OFL 1.1
- **Deliverables:** 28 logo masters, 8 app-tile masters, web/favicon set, social assets, README banner, stickers, pattern, 6-page guidelines PDF and editable HTML.

![Brand guidelines overview](board/overview.png)

## Applied in the apps

| Surface | What carries the brand | Screenshot |
|---|---|---|
| **Windows GUI** (`crates/ui`) | P.A.W. header lockup + “Nothing in between.” tagline, brand theme tokens (Paper/Ink/Signal), Space Grotesk + JetBrains Mono, mono uppercase section labels, Signal-primary buttons, P.A.W. window/taskbar icon (`assets/app.ico`), embedded PE icon + version info via `crates/ui/build.rs`, Inno Setup icon/shortcut icon (`brand/icon/app.ico`) and paw tray icon | [`applications/windows-ui.png`](applications/windows-ui.png) |
| **Android sender** (`android/`) | Adaptive Signal launcher tile with Ink P.A.W. symbol + monochrome layer, legacy + round launcher PNGs, Android 12 splash on Signal, branded native screen (Paper/Ink/Signal, Space Grotesk + JetBrains Mono, app badge, tagline, cards), paw notification icon and Signal notification accent | [`applications/android-ui.png`](applications/android-ui.png) |

Runtime assets are generated from this kit by `work/build_app_assets.py` (GUI RGBA/ICO assets, legacy launcher PNGs) and `work/build_android_brand.py` (adaptive icon vectors, notification icon, fonts, colours, themes). Regenerate both after changing brand masters.

## Start here

| I want to… | Open |
|---|---|
| Read the full rules in two minutes | [`guidelines.md`](guidelines.md) |
| See the designed guidelines | [`board/phone-as-webcam-guidelines.pdf`](board/phone-as-webcam-guidelines.pdf) · [`guidelines.html`](guidelines.html) · [`board/overview.png`](board/overview.png) |
| Put a logo on a light page | [`logo/phone-as-webcam-horizontal-color.svg`](logo/phone-as-webcam-horizontal-color.svg) (or `-stacked-color` / `-symbol-color`) |
| Put a logo on a dark page | [`logo/phone-as-webcam-horizontal-dark.svg`](logo/phone-as-webcam-horizontal-dark.svg) (or `-stacked-dark` / `-symbol-dark`) |
| Add the brand to a README | [`applications/readme-banner.png`](applications/readme-banner.png) |
| Set an app icon / favicon | [`icon/`](icon/) and [`web/`](web/) — copy [`web/head-snippet.html`](web/head-snippet.html) into the site `<head>` |
| Post a link preview | [`social/social-card.png`](social/social-card.png) (1200 × 630) |
| Print a sticker | [`applications/sticker-round-paw.svg`](applications/sticker-round-paw.svg) · [`sticker-paw.svg`](applications/sticker-paw.svg) |
| Use brand values in code | [`colors.json`](colors.json) · [`colors.css`](colors.css) |

## Folder map

```
brand/
├─ guidelines.md / guidelines.html      written + designed brand guidelines (v1.0)
├─ brief.md                             discovery brief and the paw addendum
├─ colors.json · colors.css             machine-readable palette + CSS variables
├─ logo/                                28 SVG masters:
│    symbol / horizontal / stacked × color, dark, ink, signal, paper, black, white
│    wordmark × ink, color, dark, paper, black, white, signal
├─ icon/                                app tiles: signal, dark, paper, paw-simple,
│                                       full-bleed and maskable masters (512)
├─ web/                                 favicon.ico/.svg/-16/-32/-48, apple-touch-icon,
│                                       icon-192/512, dark + maskable, manifest, head snippet
├─ social/                              avatar-1024 (Signal), avatar-dark-1024, avatar-paw-1024,
│                                       social-card.svg + .png (1200 × 630)
├─ applications/                        readme-banner.svg + .png (1600 × 420),
│                                       sticker-round-paw / sticker-paw (svg + png)
├─ system/                              pattern-dark / pattern-light seamless tiles (320 × 320)
├─ fonts/                               Space Grotesk Medium/Bold, JetBrains Mono Medium/SemiBold,
│                                       OFL licence texts
├─ board/                               6-page guidelines PDF, page PNGs, overview contact sheet
└─ work/                                explorations, reference-paw trace, generator scripts
                                        (internal process material — not needed in releases)
```

## The system in one screen

**Symbol** — 256 grid. Three filled brackets (26-unit arm, 24-unit corner radius, 13-unit caps), open bottom-right corner, reference paw 62 units wide centred in the gap with 34-unit clearances. Filled geometry, no live strokes.

**Lockups** — horizontal is the default (1162 × 290, symbol + wordmark); stacked for square/narrow spaces (722 × 399); wordmark-only and symbol-only are provided. Clear space `x` = one bracket arm (26 units on the 256 grid; ≈ 14 % of the symbol width). Minimum sizes: symbol 24 px / 8 mm, horizontal 180 px / 42 mm, stacked 110 px / 28 mm; below 24 px use the app tile.

**Colour** — Signal `#FF4F1F` is the only loud colour (paw, tile, live moments, roughly 8 % of a layout); Ink and Paper carry everything else. Approved pairs: Paper · Ink + Signal; Ink · Paper + Signal; Signal · Ink only. Signal on Paper is 3.1:1 — graphics and large marks only, never small text.

**Type** — Space Grotesk Bold for the outlined lowercase wordmark and headlines; Space Grotesk Medium for body and tagline; JetBrains Mono 500/600 uppercase, +0.12–0.16em for labels, code and telemetry. Full details and voice rules: [`guidelines.md`](guidelines.md).

## Checks run

- `svg_audit.py` on all logo masters: no FAILs; no live text, no raster, no gradients, no live strokes; 1–2 colours; horizontal/stacked/wordmark margins balanced. (The only warnings are the heuristic "complex" anchor counts from the outlined Space Grotesk wordmark — expected for text converted to paths.)
- All 148 SVGs parse as valid XML; every deliverable master contains no live text, raster or filters (only the internal review sheets under `work/` carry rendered review labels).
- Visual review: symbol at 16 / 32 / 64 px; lockups at scale; light, dark, Signal and one-colour backgrounds; greyscale; squint blur; mirror and 180° rotation; README, social, app-tile and browser-tab contexts; favicon zoomed 8× on light and dark tab bars.
- Guidelines PDF rendered from `guidelines.html` via headless Chrome; all six pages reviewed.

## Open items before launch

1. **Trademark + reverse-image search** for the paw-in-viewfinder mark — this kit is not legal clearance.
2. **Pantone proofing** for Signal on the intended print stock (Pantone values are approximations).
3. **Wire the assets in**: Android launcher icons (`android/app/src/main/res/mipmap-*`), Windows packaging / site `<head>` (use [`web/head-snippet.html`](web/head-snippet.html)). The root README already shows the banner.
4. Optional: if 16/32 px favicons read soft on low-DPI screens, switch those sizes to [`icon/app-icon-paw.svg`](icon/app-icon-paw.svg) (paw-only tile).

## Regenerating

The kit is deterministic from `work/` (Python 3.13 with Pillow, fontTools and potracer; Chrome/Chromium for rendering):

```powershell
python brand\work\paw_trace.py         # vectorise the owner-supplied paw reference
python brand\work\build_kit.py         # logo + icon masters
python brand\work\build_web.py         # favicons, PWA icons, manifests, avatars
python brand\work\build_collateral.py  # README banner, social card, stickers, pattern
python brand\work\build_guidelines.py  # guidelines HTML/PDF + page PNGs
python brand\work\mk_overview.py       # board contact sheet
python brand\work\build_app_assets.py  # Windows GUI + Android legacy launcher assets
python brand\work\build_android_brand.py  # Android adaptive icon, notification icon, fonts, colours, themes
```

`work/` also contains the discarded exploration rounds (`explore*`, `paw*`, `paw-final`, `type-study`, `concepts-v1`, `concepts-archive`) kept for provenance.

## Provenance

- Paw: vectorised from the reference image supplied by the project owner (`work/paw/paw-meta.json` holds the normalised path). No third-party paw clip-art is used.
- Type: Space Grotesk © The Space Grotesk Project Authors; JetBrains Mono © The JetBrains Mono Project Authors — both SIL Open Font License 1.1, copies in `fonts/`.
- Everything else in this folder was produced for phone-as-webcam. Competitor names are not used in any asset.
