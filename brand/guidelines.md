# phone-as-webcam — brand guidelines v1.0

> **Nothing in between.**
> Your Android phone as a webcam and microphone for Windows. Local, direct, clean-room.

The visual guidelines also exist as a designed six-page PDF: [`board/phone-as-webcam-guidelines.pdf`](board/phone-as-webcam-guidelines.pdf).

---

## 1. The idea — P.A.W.

Three corners of a viewfinder hold their place. The fourth slips out as a paw print.

- Your phone doesn't have to become new hardware; it just steps out of its frame and into the camera's.
- **P.A.W.** was hiding in the name all along: **P**hone **A**s **W**ebcam. The paw is the wink; the open corner is the promise.
- The paw is the **exact reference image supplied by the project owner**, vectorised into a single smooth shape. Do not replace it with a stock paw, emoji, or an earlier sketch.

### Construction

| Part | Rule |
|---|---|
| Canvas | 256 × 256; painted bounds 186 × 182, optically centred |
| Brackets | Three filled corners; 26-unit monoline, 24-unit corner radius, 13-unit round caps, 37-unit outer / 11-unit inner radii |
| Open corner | Bottom-right; 34-unit gaps from the bracket ends to the paw |
| Paw | Reference paw, 62 units wide, centred at (182, 179) |
| Wordmark | Space Grotesk Bold, `phone-as-webcam`, lowercase, −0.01em tracking, outlined paths |
| Masters | Filled shapes only — no live strokes, no live text, no filters, no raster |

### Clear space

`x` = one bracket arm thickness = **26 units** on the 256 grid (≈ 14 % of the symbol width). Keep at least `x` on every side of any symbol or lockup. For lockups, `x` is measured from the outer edge of the whole lockup, not per element.

### Minimum sizes

| Version | Digital | Print | Notes |
|---|---|---|---|
| Symbol | 24 px high | 8 mm high | Below 24 px use the app tile / paw-simple icon |
| Horizontal lockup | 180 px wide | 42 mm wide | Default for README, website headers, letterhead |
| Stacked lockup | 110 px wide | 28 mm wide | Square or narrow spaces, stickers, badges |
| App tile | 16 px | 6 mm | Signal tile with Ink symbol |

Tested: the symbol survives 16 px as a recognisable three-corner + paw silhouette; the horizontal wordmark is only legible from roughly 180 px wide.

---

## 2. Logo files — what to use where

All files live in [`logo/`](logo/). Everything is on a transparent background.

| Surface | Symbol | Horizontal (default) | Stacked |
|---|---|---|---|
| Paper / white | `phone-as-webcam-symbol-color.svg` | `phone-as-webcam-horizontal-color.svg` | `phone-as-webcam-stacked-color.svg` |
| Ink / near-black | `phone-as-webcam-symbol-dark.svg` | `phone-as-webcam-horizontal-dark.svg` | `phone-as-webcam-stacked-dark.svg` |
| Signal orange | `phone-as-webcam-symbol-ink.svg` | `phone-as-webcam-horizontal-ink.svg` | `phone-as-webcam-stacked-ink.svg` |
| One colour | `-ink` / `-signal` / `-black` | `-ink` / `-signal` / `-black` | `-ink` / `-signal` / `-black` |
| Reversed mono | `-white` / `-paper` | `-white` / `-paper` | `-white` / `-paper` |

- `*-color.svg` = Ink brackets + Signal paw (wordmark Ink; `*-dark` uses Paper brackets + Signal paw + Paper wordmark).
- Wordmark-only: [`logo/phone-as-webcam-wordmark-ink.svg`](logo/phone-as-webcam-wordmark-ink.svg) (also `-paper`, `-white`, `-black`, `-signal`).
- **Never** place the light-surface colour logo on a dark or photographic background — use the `-dark`, `-white` or `-paper` version.
- On a busy photograph, put the mark on an Ink or Paper panel first.
- Full-colour master set: 28 SVGs (7 colourways × symbol / horizontal / stacked / 7 wordmark variants).

### App icons

| File | Use |
|---|---|
| [`icon/app-icon-signal.svg`](icon/app-icon-signal.svg) | Primary app tile: Signal squircle, Ink symbol |
| [`icon/app-icon-dark.svg`](icon/app-icon-dark.svg) | Alternate dark tile: Ink squircle, Paper brackets, Signal paw |
| [`icon/app-icon-paw.svg`](icon/app-icon-paw.svg) | Paw-simple tile for small sizes / favicon source |
| [`icon/app-icon-full-signal.svg`](icon/app-icon-full-signal.svg) · `-full-dark.svg` | Full-bleed square masters for manifests, iOS, store listings |
| [`icon/app-icon-maskable-signal.svg`](icon/app-icon-maskable-signal.svg) · `-maskable-dark.svg` | Safe-zone maskable PWA icons |

Ready-made web files are in [`web/`](web/): `favicon.ico`, `favicon.svg`, `favicon-16/32/48.png`, `apple-touch-icon.png`, `icon-192.png`, `icon-512.png`, `maskable-512.png`, `site.webmanifest`, and `head-snippet.html`.

---

## 3. Colour

The category lives in blue and cyan. This system does not.

| Swatch | HEX | RGB | CMYK | Pantone (approx.) | Role |
|---|---|---|---|---|---|
| **Signal** | `#FF4F1F` | 255 79 31 | 0 69 88 0 | 1655 C | Paw, app tile, live states, one accent |
| **Ink** | `#111111` | 17 17 17 | 0 0 0 93 | Black 6 C | Wordmark, brackets, body text |
| **Paper** | `#F7F7F4` | 247 247 244 | 0 0 1 3 | Warm Gray 1 C | Warm background, reversed type |
| Graphite | `#454540` | 69 69 64 | 0 0 7 73 | Cool Gray 11 C | Secondary text on Paper |
| Mist | `#E4E3DC` | 228 227 220 | 0 0 4 11 | Warm Gray 1 C | Rules, dividers, quiet UI fills |
| Night | `#1B1B19` | 27 27 25 | 0 0 7 89 | Black 2 C | Dark panels and cards on Ink |
| Muted on dark | `#9C9C94` | 156 156 148 | — | — | Captions and mono labels on Ink |

Machine-readable tokens: [`colors.json`](colors.json) · [`colors.css`](colors.css).

**Ratio:** Ink ≈ 62 %, Paper ≈ 30 %, Signal ≈ 8 %. Signal is an event, not a wallpaper.

**Approved pairs**

1. Paper surface · Ink brackets + Signal paw · Ink wordmark (default light)
2. Ink surface · Paper brackets + Signal paw · Paper wordmark (default dark)
3. Signal surface · Ink everything (tile, sticker, loud moment)

**Contrast (WCAG):** Ink on Paper 17.6:1 · Ink on Signal 5.7:1 · Signal on Ink 5.7:1 · Signal on Paper 3.1:1 — paw, marks and large graphics only, never small text.

**Print notes:** Pantone references are starting approximations — proof Signal on the actual stock before a large run. CMYK values are naive process builds; for one-colour print use Ink, or Paper on dark, and let the form carry the mark.

---

## 4. Typography

| Role | Family | Weights | Licence |
|---|---|---|---|
| Display, headlines, body, wordmark source | **Space Grotesk** | Medium 500, Bold 700 | SIL OFL 1.1 |
| Code, labels, telemetry, eyebrows | **JetBrains Mono** | Medium 500, SemiBold 600 | SIL OFL 1.1 |

- **Wordmark** — always use the supplied SVG. It is Space Grotesk Bold at −0.01em tracking, outlined. The font licence is OFL; the drawing is ours. Never re-type or re-space it.
- **Tagline** — “Nothing in between.” in Space Grotesk Medium, sentence case, always with the Signal full stop.
- **Labels** — JetBrains Mono 500, uppercase, +0.12–0.16em tracking, 10.5–14 px. Use the real arrow `→` in copy; ASCII in commands.
- **Scale** — Display 46–64 / 1.02, Heading 25–36 / 1.08, Body 17–19 / 1.4, Small 13.5 / 1.45, Mono label 10.5–13 / 1.5, +0.12em.
- Font files and licences: [`fonts/`](fonts/). Web fallbacks: `Space Grotesk, "Segoe UI", system-ui, sans-serif` and `JetBrains Mono, "Cascadia Code", Consolas, monospace`.

### Voice

**Direct. Exact. Independent. Local. Quietly clever.** Write like a good README: say what it does, cut the adjectives, let the engineering be the flex. The paw earns one wink — not a joke in every sentence.

| Say | Instead of |
|---|---|
| Your phone. Already a camera. | Unlock the power of seamless visual collaboration. |
| No account. No cloud. No vendor in the middle. | Cloud-native, enterprise-grade streaming. |
| Built from the spec, not from someone else's binary. | Next-generation, AI-powered video. |

Name rules: always `phone-as-webcam`, lowercase and hyphenated. **P.A.W.** is an eyebrow / sticker / footer wink — never a replacement name. Never use competitor names or marks except for factual compatibility statements.

---

## 5. System & applications

- **Pattern** — [`system/pattern-dark.svg`](system/pattern-dark.svg) and [`system/pattern-light.svg`](system/pattern-light.svg): a seamless 320 × 320 tile built from the bracket in a pinwheel rhythm, with two Signal paws per repeat. Use as a low-contrast background only; never behind running text without dimming.
- **README banner** — [`applications/readme-banner.svg`](applications/readme-banner.svg) / `.png` (1600 × 420).
- **Social card / Open Graph** — [`social/social-card.svg`](social/social-card.svg) / `.png` (1200 × 630).
- **Avatars** — [`social/avatar-1024.png`](social/avatar-1024.png) (Signal), `avatar-dark-1024.png` (Ink), `avatar-paw-1024.png` (paw-simple).
- **Stickers** — [`applications/sticker-round-paw.svg`](applications/sticker-round-paw.svg) and `sticker-paw.svg` (512 vector; die-cut circles).
- **Icons** — see `icon/` and `web/`.

---

## 6. Guardrails

| Don't | Do |
|---|---|
| Stretch or squash the lockup | Lock aspect ratio; scale from a corner |
| Rotate, mirror or tilt the symbol | Keep the frame level |
| Re-colour the paw separately or switch to blue/cyan | Use an approved colourway from the table above |
| Put Signal text on Paper (3.1:1) | Ink for text; Signal for graphics and large marks only |
| Replace the paw, add whiskers, cat ears or a cat face | The paw is a wink, not a mascot |
| Add glows, gradients, shadows, outlines to the mark | Flat, one-colour-capable, no effects |
| Put the light colourway on a dark/busy background | Use `-dark` / `-white` / `-paper`, or an Ink/Paper panel |
| Retype the wordmark in Space Grotesk | Use the supplied outlined SVG |

---

## 7. Handover & open items

**Included in this kit**

- `logo/` — 28 SVG masters · `icon/` — 8 app tile masters · `web/` — favicon set, manifest, `<head>` snippet · `social/` — avatars + social card · `applications/` — README banner + stickers · `system/` — pattern · `fonts/` — TTF + OFL licence texts · `board/` — guidelines PDF, page PNGs, overview sheet · `work/` — explorations, reference trace and generator scripts (internal; safe to ignore in releases).
- Quality checks run: `svg_audit.py` on every logo master (no FAIL, no live text/strokes, 2 colours max, margins balanced); XML validation of all SVGs; visual checks at 16 / 32 / 64 px, on light/dark/Signal, greyscale, squint, mirror and 180° rotation.

**Still to do before launch**

1. **Clearance** — run a trademark search and reverse-image search for the paw-in-viewfinder mark. This kit is not legal clearance.
2. **Proof** — check Signal against a physical Pantone guide before committing to print.
3. **Ship** — wire the app tile into the Android launcher (`android/app/src/main/res/mipmap-*`) and the Windows packaging / README; the asset files are ready (see [`web/head-snippet.html`](web/head-snippet.html) for the site tags).
4. **Optional** — if a favicon reads soft at 16 px on low-DPI screens, switch the 16/32 px icons to `icon/app-icon-paw.svg` (paw-only tile).

**Licences**

- Space Grotesk — SIL Open Font License 1.1 (`fonts/OFL-SpaceGrotesk.txt`). Wordmark is an outlined derivative; keep the licence with the font files.
- JetBrains Mono — SIL Open Font License 1.1 (`fonts/OFL-JetBrainsMono.txt`).
- Paw shape — vectorised from the reference image supplied by the project owner; no third-party stock asset is used.
- Master files in this kit are original work for the phone-as-webcam project.
