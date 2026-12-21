# Rule: fix lint root causes, do not bypass compiler warnings

- Treat every Rust compiler and Clippy `warn`/`deny` as a real signal and **fix the root cause** instead of suppressing it with `#[allow(...)]` or `#![allow(...)]`.
- Do **not** add `allow(...)` attributes, relax `[workspace.lints]` in `Cargo.toml`, or pass `-A ...` flags to make `cargo clippy --workspace --all-targets -- -D warnings` pass.
- An `allow(...)` is permitted **only** when the lint is a genuinely unavoidable or known trade-off (for example: range-checked/clamped numeric casts required by wire or audio formats, FFI pointer-alignment casts, domain-standard abbreviations, or integration test files under `tests/*.rs` where `clippy.toml`'s `allow-*-in-tests` does not cover non-`#[test]` helpers).
- Every permitted `allow(...)` must be **narrowly scoped** (prefer item/expression level over file/crate level) and carry a **short adjacent comment** explaining why it is required or why the trade-off is acceptable.
- Remove stale `allow(...)` attributes as soon as they are no longer needed. Prefer `#[expect(...)]` where supported so stale suppressions are caught automatically.
