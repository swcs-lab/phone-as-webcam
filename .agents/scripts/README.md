# `.agents/scripts/` — verification helpers

These scripts run the three Rust workspace checks from the repository root and stop on the first failure. They do not replace the wider area checks in [`workflows/verify.md`](../workflows/verify.md) (Android build/on-device, virtual cameras, brand audit, GUI/manual checks).

## `verify.ps1` (PowerShell)

```powershell
pwsh .agents\scripts\verify.ps1
# or with Windows PowerShell:
powershell -ExecutionPolicy Bypass -File .agents\scripts\verify.ps1
```

Options: `-SkipFormat`, `-SkipTests`, `-SkipClippy`.

Steps:

1. `cargo fmt --all -- --check`
2. `cargo test --workspace`
3. `cargo clippy --workspace --all-targets -- -D warnings`

## `verify.sh` (bash)

```bash
bash .agents/scripts/verify.sh
```

Options: `--skip-format`, `--skip-tests`, `--skip-clippy`, `-h`/`--help`.

Steps: the same three cargo commands in the same order.

## Notes

- Both scripts resolve the repo root from their own location, so they can be run from any directory.
- On Windows, `verify.ps1` is the native path; `verify.sh` works under Git Bash/WSL when a bash + Rust toolchain is available.
- There is no CI pipeline yet — paste the output (or the commands you ran and their result) into the PR description.
