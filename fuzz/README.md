# Fuzz Targets (`cargo-fuzz`)

This directory is an isolated Cargo workspace targeting untrusted string and byte parsers under Layer 3 of [`docs/RELIABILITY.md`](../docs/RELIABILITY.md). It is kept separate from the root `Cargo.lock` so stable builds, MSRV 1.88 checks and Docker images remain unaffected.

## Running locally

Install `cargo-fuzz` and a nightly Rust toolchain, then run any target from the repository root:

```bash
cargo +nightly fuzz run target_validate -- -max_total_time=30
cargo +nightly fuzz run url_cleaning -- -max_total_time=30
cargo +nightly fuzz run guest_allowlist -- -max_total_time=30
cargo +nightly fuzz run custom_theme_css -- -max_total_time=30
```

Any crash input discovered by libFuzzer should be minimised and committed as a regression test under `tests/`.
