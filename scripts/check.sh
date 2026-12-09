#!/usr/bin/env bash
#
# Tiered local verification loop for urlet (see docs/RELIABILITY.md, Layer 6).
#
#   bash scripts/check.sh --fast   # 5-15 s: formatting, prose, static guards, contracts
#   bash scripts/check.sh --pr     # full pre-PR gate: --fast + clippy + cargo test + smoke + merge-check
#   bash scripts/check.sh --msrv   # MSRV check against rust-version in Cargo.toml
#
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

usage() {
    cat <<'EOF'
Usage: bash scripts/check.sh [--fast | --pr | --msrv]

  --fast   Seconds-level feedback loop: rustfmt, prose-lint, architecture/contract/ci_workflow guards, and OpenAPI check.
  --pr     Full pre-PR gate matching CI + post-merge flows: --fast, clippy, cargo test (or cargo-nextest), smoke.sh, merge-check.sh.
  --msrv   Run `cargo +<rust-version> check --locked --all-targets` for the MSRV declared in Cargo.toml.
EOF
}

step() {
    printf '\n==> %s\n' "$1"
}

run_fast() {
    step "cargo fmt --check"
    cargo fmt --check

    step "scripts/prose-lint.sh"
    git ls-files -z --cached --others --exclude-standard '*.md' | xargs -0 bash scripts/prose-lint.sh

    step "structural guards (architecture, contract, ci_workflow)"
    cargo test --locked --test architecture --test contract --test ci_workflow

    if python3 -c 'import yaml' >/dev/null 2>&1; then
        step "python3 scripts/build-openapi.py --check"
        python3 scripts/build-openapi.py --check
    else
        printf '\n==> skipping scripts/build-openapi.py --check (PyYAML not installed locally)\n'
    fi
}

run_pr() {
    run_fast

    step "cargo clippy --locked --all-targets -- -D warnings"
    cargo clippy --locked --all-targets -- -D warnings

    if command -v cargo-nextest >/dev/null 2>&1; then
        step "cargo nextest run --locked"
        cargo nextest run --locked
        step "cargo test --locked --doc"
        cargo test --locked --doc
    else
        step "cargo test --locked"
        cargo test --locked
    fi

    step "bash scripts/smoke.sh"
    bash scripts/smoke.sh

    step "bash scripts/merge-check.sh"
    bash scripts/merge-check.sh
}

run_msrv() {
    local version
    version=$(sed -n 's/^rust-version *= *"\([0-9][0-9.]*\)".*/\1/p' Cargo.toml | head -n 1)
    if [[ -z "$version" ]]; then
        echo "error: no rust-version in Cargo.toml" >&2
        exit 1
    fi
    step "cargo +${version} check --locked --all-targets"
    cargo "+${version}" check --locked --all-targets
}

case "${1:---fast}" in
    --fast) run_fast ;;
    --pr) run_pr ;;
    --msrv) run_msrv ;;
    -h|--help) usage ;;
    *)
        echo "error: unknown flag: $1" >&2
        usage >&2
        exit 2
        ;;
esac
