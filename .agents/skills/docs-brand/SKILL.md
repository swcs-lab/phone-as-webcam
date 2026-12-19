---
name: docs-brand
description: Update phone-as-webcam documentation, specs, feature requests or Outpaw brand assets under docs/ and brand/. Use for docs-only fixes, READMEs, protocol spec clarifications, FR proposals and brand kit changes that follow brand/guidelines.md.
---

# Skill: docs and brand

## Use when

- You are editing Markdown in `docs/`, component READMEs, `CONTRIBUTING.md`, `.agents/` or `SECURITY.md`; or
- You are touching Outpaw assets under `brand/` (logo, icon, web, social, applications, system).

## Read first

- [`CONTRIBUTING.md`](../../../CONTRIBUTING.md) (process, reporting, licensing) and [`.agents/AGENTS.md`](../../AGENTS.md).
- Protocol specs for semantic changes: [`docs/ANDROID_PROTOCOL_SPEC.md`](../../../docs/ANDROID_PROTOCOL_SPEC.md), [`docs/DESKTOP_PROTOCOL_SPEC.md`](../../../docs/DESKTOP_PROTOCOL_SPEC.md).
- [`docs/FEATURE_REQUESTS.md`](../../../docs/FEATURE_REQUESTS.md) for the FR format (summary, current behavior, goals/non-goals, requirements, acceptance criteria, technical notes, risks).
- [`brand/README.md`](../../../brand/README.md) and [`brand/guidelines.md`](../../../brand/guidelines.md); [`rules/brand.md`](../../rules/brand.md).

## Docs rules

- Keep links relative and check that referenced files exist; commands must match reality (no checked-in Gradle wrapper, no CI).
- Update docs with the behavior/CLI/UI/limitation they describe; one concern per PR, Conventional Commits with scopes (`docs(agent):`, `docs(brand):`).
- Never paste vendor captures, decompiled material, real passcodes, UIDs, LAN IPs or personal captures; use dummy values.
- Security-related text links [`SECURITY.md`](../../../SECURITY.md); privacy/local-first rules stay consistent with [`rules/privacy-local-first.md`](../../rules/privacy-local-first.md).

## Brand rules

- Use existing assets/wording in `brand/`; follow `brand/guidelines.md`.
- Never recolour the paw separately, stretch lockups, replace the owner-supplied paw with stock art, or use vendor names/marks as branding. Third-party wire identifiers (e.g. `_iriunwebcam._tcp.`) are compatibility only.
- Keep masters outlined/filter-free and the kit regenerable from `brand/work/` (internal exploration; local-path assumptions). Deliverables are the files outside `work/`.
- Fonts in `brand/fonts/` are SIL OFL 1.1 — keep licence texts alongside.

## Verify

- Check relative links resolve; run `cargo run -p phone-as-webcam-host -- --help` if you touched documented commands.
- Brand assets: `python <logo-design skill>/scripts/svg_audit.py brand/logo/*.svg` (or inspect changed SVG/PNG at small and large sizes); confirm generator scripts/docs stay in sync.
- For docs-only changes, no build is required unless you changed code or commands; report what you checked.
