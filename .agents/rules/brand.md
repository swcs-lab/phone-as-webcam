# Rule: brand discipline

The project's visual identity is **Outpaw** — a viewfinder with its fourth corner set free as a cat paw (P.A.W. = Phone As Webcam), tagline *Nothing in between.* Assets live in [`brand/`](../../brand/) and the rules in [`brand/guidelines.md`](../../brand/guidelines.md).

## Do

- Use the existing assets and wording in `brand/` (`logo/`, `icon/`, `web/`, `social/`, `applications/`, `system/`).
- Follow `brand/guidelines.md` before creating a logo, icon, banner or deck.
- Keep brand colours Signal `#FF4F1F` · Ink `#111111` · Paper `#F7F7F4` and the type choices Space Grotesk + JetBrains Mono (SIL OFL 1.1; keep licence texts in `brand/fonts/` alongside the fonts).
- Keep masters outlined and filter-free; keep the kit regenerable from `brand/work/` and in sync with `brand/README.md` and the generator scripts.
- Keep UI text lowercase-brand-consistent where it already is (`phone-as-webcam`).

## Do not

- Recolour the paw separately, stretch lockups, or replace the owner-supplied paw with stock clip-art.
- Use vendor names or marks as branding, or add third-party clip-art/icons/logo components without clear compatible licensing.
- Use vendor marks in marketing; third-party wire identifiers (for example `_iriunwebcam._tcp.`) exist only for factual interoperability.
- Rename masters without updating `brand/README.md`, the guidelines and the generator script that emits them.

`brand/work/` is internal exploration/generator material with local-path assumptions (Python + fontTools/potracer + headless Chrome); deliverable assets are the files outside `work/`. For brand checks, see [`workflows/verify.md`](../workflows/verify.md) and [`skills/docs-brand/SKILL.md`](../skills/docs-brand/SKILL.md).
