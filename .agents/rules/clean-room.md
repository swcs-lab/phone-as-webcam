# Rule: clean-room only

Everything in this repository — code, tests, fixtures, documentation snippets and brand assets — must be derived from:

- the behavioral specifications in [`docs/`](../../docs/) (`ANDROID_PROTOCOL_SPEC.md`, `DESKTOP_PROTOCOL_SPEC.md`, the implementation plans and feature requests);
- public operating-system and platform API documentation (Android SDK, Windows Media Foundation, DirectShow, COM, OpenH264, libopus, etc.);
- public standards and published protocol descriptions;
- work authored for this project (including the owner-supplied Outpaw paw reference described in `CONTRIBUTING.md`).

Never derive anything from:

- decompiled binaries, disassembly or leaked sources of the reference app or any vendor product;
- packet captures, screen recordings, extracted resources or assets from a vendor app;
- copied code or clip-art from third-party projects without a compatible licence;
- the vendor's names or marks used as branding (third-party wire identifiers such as `_iriunwebcam._tcp.` exist only for interoperability).

## Applying the rule

- When a spec is ambiguous, test against the documented behavior, add a test, and propose a spec clarification in the same PR — do not guess from vendor internals.
- Do not paste decompiled code, disassembly, vendor captures or extracted resources into issues, PRs, tests, docs or fixtures.
- Fixtures under `tools/fixtures/` must be sanitized, synthetic or generated from dummy inputs; raw and personal captures stay in the gitignored `raw/` and `personal/` directories.
- If you are unsure whether a source is allowed, stop and ask in an issue or draft PR before writing the patch.

By contributing you confirm you have the right to submit the work and that it was not copied from the original application, its binaries or other proprietary material. See [`CONTRIBUTING.md`](../../CONTRIBUTING.md) for licensing details.
