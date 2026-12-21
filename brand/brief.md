# Design brief — phone-as-webcam

## Short version

**Summary:** A clean-room, local-first tool that turns an Android phone into a webcam and microphone for a Windows desktop. For developers, remote workers and privacy-minded tinkerers who want a direct device-to-device tool instead of a cloud account, a driver bundle or an ad-supported app.

**Audience:** Primary — developers and technical early adopters who live in GitHub, terminals and the Windows tray. Secondary — remote workers, streamers and creators who want a second camera without buying one. They meet the mark in the GitHub README, the desktop GUI, the Android launcher, the browser tab and the taskbar.

**Brand adjectives:** direct · exact · independent · local · quietly clever
**Avoid feeling:** gimmicky · surveillance-y · glossy gadget · corporate SaaS

**Promise / big idea:** Your phone, already good enough. Nothing in the middle — no account, no cloud, no vendor.

**Competitive landscape:** Category apps (Iriun, DroidCam, Camo, EpocCam, iVCam) lean on blue/cyan, camera-lens icons, phone-plus-screen drawings and Wi-Fi arcs. Open territory: an identity about *transformation and directness* rather than cameras; a warm signal colour outside the blue/cyan norm; a typographic voice with engineering clarity and a little wit.

**Mark type hypothesis:** Combination mark. A compact symbol for the Android icon, taskbar and favicon, paired with a customised lowercase wordmark for the long hyphenated name. The symbol must work alone.

**Must work on:** 16 px favicon, Android adaptive/launcher icon, Windows taskbar/tray, dark and light UI, GitHub README, one-colour print, terminal/banner ASCII, merchandise.

**Constraints:** Keep the name exactly `phone-as-webcam` in lowercase. No vendor/competitor names or marks. Avoid camera/lens/aperture and Wi-Fi clichés as the primary form. Must remain legible in one colour. Independent, open-source-friendly type and palettes preferred.

**Success criteria:** Reads as "a phone becoming a frame" or "direct link" at a glance; survives 16 px; clearly unlike the blue camera-icon category; feels at home next to well-made developer tools; flexible enough to seed an app icon, social card and README banner.

**Decision-maker:** Project owner (user).
**Deliverables:** Concepts first (3 directions); after selection — master SVGs, colour palette, typography, lockups, icon set, usage guide, presentation sheet.

## Assumptions I made (correct me and I will revise)

1. The project name stays `phone-as-webcam`, lowercase and hyphenated, with no separate marketing name.
2. The identity should speak to developers and technical users first, without alienating non-technical remote workers.
3. Clean-room, local, no-cloud and no-ads positioning is part of the story, not just a legal footnote.
4. English-only lockup; the name is not translated.
5. Primary platform is Windows desktop + Android phone, with GitHub as the main discovery surface.
6. Visual colour is decided only after a direction is chosen; concepts are presented in greyscale.

## Word map (selected branches)

```
phone        → pocket, single hand, portrait, glass slab, personal, mobile
as           → equals, bridge, hyphen, switch, role, transformation
webcam       → frame, viewfinder, window, live, lens, stream, presence
direct       → line, point-to-point, loop, no middleman, handshake, tether
local        → home, room, LAN, private, off-grid, closed loop
exact        → grid, alignment, crop marks, brackets, hyphen, monospaced
independent  → unboxed, own corner, counter-current, clean room
```

Intersections worth building:
- The hyphen is the hinge: a bridge/switch between two identities.
- Frame + phone: the camera frame is made *from* a phone-shaped part.
- Direct link: two devices joined with nothing in between (no cloud in the middle).
- "as" as a role swap: the same object seen two ways, positive and negative.

## Addendum after round 1 — the cat paw

The project owner asked to bring a cat paw into the mix. Two useful facts make that more than decoration:
- **The initials spell PAW:** **P**hone **A**s **W**ebcam → P.A.W. A paw print is therefore a legitimate monogram, not a generic mascot.
- **A paw print can sit where a "recording/live" dot would.** It adds warmth and memorability without adding another object to the frame.

Tone guardrail: the paw is a wink, not a cartoon. No cat faces, whiskers, ears or mascot poses; the paw is drawn with the same geometric economy as the frame and must survive one colour and 16 px (or have a small-size cut).

## Outcome — v1.0 (2026-12-20)

- **Chosen direction:** **C · P.A.W.** — three viewfinder corners in place, the fourth released as the owner-supplied paw print.
- **Paw:** the owner rejected the geometric heart-pad sketch and supplied a reference paw image; it was traced with potrace, cleaned to 5 subpaths / 39 segments, and is stored at `work/paw/paw-meta.json`.
- **Colour:** Signal `#FF4F1F` + Ink `#111111` + Paper `#F7F7F4` (warm, non-blue, category-breaking; Signal reserved for the paw and live moments).
- **Type:** Space Grotesk Bold wordmark (outlined) + Space Grotesk Medium body + JetBrains Mono for labels/code; both SIL OFL 1.1.
- **Verbal:** tagline “Nothing in between.”; P.A.W. (Phone As Webcam) kept as an eyebrow/sticker wink.
- **Kit:** see `README.md`, `guidelines.md`, `guidelines.html` and `board/phone-as-webcam-guidelines.pdf`.
