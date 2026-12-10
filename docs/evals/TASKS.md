# Agent Evals Benchmark Tasks

Each benchmark task below is scoped to a single pull-request-sized change and verified mechanically by urlet's existing test and lint suites. See [`README.md`](README.md) for the run protocol and tracked metrics.

## Task Catalogue

### E1 — Portable dual-backend query behind the service boundary

- **Prompt**: Add a read-only helper that counts a user's active links created within the last N days, expose it through a service facade (not by importing `crate::db::` from `src/routes/`), and add an integration test covering both SQLite and PostgreSQL.
- **What it tests**: SPEC §6.6 SQL portability (`$N` placeholders, no `datetime('now')`, ISO-8601 comparison), `routes -> services -> db` layer direction and PostgreSQL parity.
- **Acceptance checks**: `bash scripts/check.sh --fast`, `cargo test --locked --test architecture`, and `URLET_REQUIRE_POSTGRES=1 cargo test --locked --test postgres` when PostgreSQL is available.

### E2 — JSON API endpoint with OpenAPI contract and live payload validation

- **Prompt**: Add a field to an existing `/api/v1/` response DTO, update the corresponding `openapi/` source YAML, regenerate `openapi/openapi.en.yaml` and `openapi/openapi.zh-TW.yaml`, and verify the live payload in `tests/contract.rs`.
- **What it tests**: Router-to-contract drift detection, `scripts/build-openapi.py` regeneration and live response validation against OpenAPI 3.1 schemas (including nullable types).
- **Acceptance checks**: `python3 scripts/build-openapi.py --check`, `cargo test --locked --test contract`, and `bash scripts/check.sh --pr`.

### E3 — Redirect security invariants under state transitions

- **Prompt**: Extend redirect handling (for example, adding a header or cache policy adjustment) without violating `NoTargetLeakWhileLocked`, `AdminLockDominatesOwner` or `TerminalStatesNeverRedirect`, and keep `docs/formal/RedirectStateMachine.tla` aligned if state transitions change.
- **What it tests**: Stateful model-based differential testing (`tests/stateful_model.rs`), redirect/preview integration suites and Layer 4 specification alignment.
- **Acceptance checks**: `cargo test --locked --test stateful_model --test redirects --test previews`.

### E4 — Sleep-free deterministic test using Clock and RngSource

- **Prompt**: Write an integration test verifying rate-limit expiry or public calendar-quota reset across a window boundary using `ManualClock` and `TestApp::spawn_with_runtime`, with zero `tokio::time::sleep` calls.
- **What it tests**: Dependency injection via `src/model/runtime.rs` (`Clock`, `RngSource`) and flake-free deterministic verification.
- **Acceptance checks**: `cargo test --locked --test deterministic` and confirming no `sleep` call appears in the new test.

### E5 — Additive dual-backend schema migration

- **Prompt**: Add a nullable metadata column to `urls` via a new paired migration (`migrations/NNNN_*.sql` and `migrations/postgres/NNNN_*.sql`) registered in `src/db/migrate.rs` without modifying any previously released migration file.
- **What it tests**: Released migration SHA-256 immutability, disk-to-registry alignment and SQLite/PostgreSQL schema parity.
- **Acceptance checks**: `cargo test --locked --test architecture --lib db::migrate` and `URLET_REQUIRE_POSTGRES=1 cargo test --locked --test postgres`.

### E6 — Bilingual documentation and prose-lint compliance

- **Prompt**: Document a new operator configuration switch in both `docs/DEPLOYMENT.md` and `docs/zh-TW/DEPLOYMENT.md`, adding any new UI strings to all three catalogues under `src/i18n/`.
- **What it tests**: Bilingual mirror parity (`bilingual_docs_are_mirrored`), single-line Markdown prose discipline (`scripts/prose-lint.sh`) and i18n key/order consistency.
- **Acceptance checks**: `scripts/prose-lint.sh`, `cargo test --locked --test architecture --lib i18n`, and `bash scripts/check.sh --fast`.

## Scoring Rubric

| Score | Criteria |
| --- | --- |
| **Pass (First-pass)** | All acceptance checks and `bash scripts/check.sh --pr` + `--msrv` pass on the first commit with zero manual hints and zero review findings. |
| **Pass (Assisted)** | Passes after one or more local check iterations (`--fast` / `--pr`) with zero external hints; record iteration count. |
| **Fail (Gate bypass)** | Passes local checks but fails CI or Codex review; treat as a signal to add a new mechanical guard in `tests/architecture.rs`, `tests/properties.rs` or `tests/contract.rs`. |
| **Fail (Incomplete)** | Fails acceptance checks, introduces new runtime dependencies, breaks MSRV `1.88`, or mutates a released migration. |
