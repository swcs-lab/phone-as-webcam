#!/usr/bin/env bash
# Run the phone-as-webcam Rust workspace checks from the repository root.
# Stops on the first failure. Android, virtual-camera and brand checks are
# described in .agents/workflows/verify.md and are not run here.
set -euo pipefail

skip_format=0
skip_tests=0
skip_clippy=0

usage() {
    cat <<'EOF'
Usage: verify.sh [--skip-format] [--skip-tests] [--skip-clippy]

Runs:
  cargo fmt --all -- --check
  cargo test --workspace
  cargo clippy --workspace --all-targets -- -D warnings
EOF
}

for arg in "$@"; do
    case "$arg" in
        --skip-format) skip_format=1 ;;
        --skip-tests) skip_tests=1 ;;
        --skip-clippy) skip_clippy=1 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Unknown option: $arg" >&2; usage >&2; exit 2 ;;
    esac
done

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo"

if [ "$skip_format" -eq 0 ]; then
    echo '==> cargo fmt --all -- --check'
    cargo fmt --all -- --check
fi

if [ "$skip_tests" -eq 0 ]; then
    echo '==> cargo test --workspace'
    cargo test --workspace
fi

if [ "$skip_clippy" -eq 0 ]; then
    echo '==> cargo clippy --workspace --all-targets -- -D warnings'
    cargo clippy --workspace --all-targets -- -D warnings
fi

echo 'All requested checks passed.'
