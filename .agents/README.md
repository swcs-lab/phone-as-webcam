# `.agents/` — the agent and contributor kit

This directory is the detailed companion to [`AGENTS.md`](AGENTS.md), the onboarding map for contributors and coding agents. Start with `AGENTS.md` if you are new; come back here when a task needs the long form of a rule, a step-by-step procedure, or a task-specific skill.

> Where this kit and the protocol specs in [`docs/`](../docs/) disagree, the spec wins — and please open a PR to fix the kit.

## What lives here

| Folder | Purpose |
|---|---|
| [`rules/`](rules/) | Hard rules with the reasoning and boundaries you must not cross: [clean-room](rules/clean-room.md), [wire compatibility](rules/wire-compatibility.md), [memory safety](rules/memory-safety.md), [privacy and local-first](rules/privacy-local-first.md), [brand](rules/brand.md), [auto-commit](rules/auto-commit.md). |
| [`workflows/`](workflows/) | Repeatable procedures: [verify](workflows/verify.md), [finish session and auto-commit](workflows/finish-session.md), [protocol change](workflows/protocol-change.md), [desktop change](workflows/desktop-change.md), [Android change](workflows/android-change.md), [virtual camera change](workflows/virtual-camera-change.md). |
| [`skills/`](skills/) | Task-oriented `SKILL.md` files for focused areas: [wire codecs](skills/wire-codec/SKILL.md), [host session](skills/host-session/SKILL.md), [desktop GUI](skills/desktop-gui/SKILL.md), [Android sender](skills/android-sender/SKILL.md), [audio/SHM/virtual cameras](skills/audio-shm-vcam/SKILL.md), [docs and brand](skills/docs-brand/SKILL.md). |
| [`scripts/`](scripts/) | Verification helpers ([`verify.ps1`](scripts/verify.ps1), [`verify.sh`](scripts/verify.sh)) and their [README](scripts/README.md). |

## Related root documents

- [`AGENTS.md`](AGENTS.md) — master onboarding map (architecture, protocol crib sheet, traps, definition of done).
- [`SECURITY.md`](../SECURITY.md) — supported versions, threat model, private reporting and safe harbor.
- [`CONTRIBUTING.md`](../CONTRIBUTING.md) — human process: setup, commits, PRs, licensing.
- [`docs/`](../docs/) — wire and behavior truth: `ANDROID_PROTOCOL_SPEC.md`, `DESKTOP_PROTOCOL_SPEC.md`, implementation plans, feature requests.

## House rules for this folder

- Keep files focused and short. A rule belongs in `rules/`, a procedure in `workflows/`, a task area in `skills/`.
- Every workflow file includes a Mermaid diagram of its procedure.
- Update the kit with the behavior it describes; stale instructions are worse than none.
- Never paste vendor captures, decompiled material, real passcodes, UIDs, LAN IPs or personal captures into the kit.
- Links are relative and resolve from the file you are editing.
