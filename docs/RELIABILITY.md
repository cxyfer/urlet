**English** | [繁體中文](zh-TW/RELIABILITY.md)

# urlet — Agent Reliability Framework

> Baseline: `urlet` v1.4.6 (Rust 2021, MSRV 1.88, SQLite + PostgreSQL single binary)

This document defines urlet's seven-layer engineering reliability framework for both human contributors and AI coding agents. Its guiding rule is **push guarantees down the stack**: any invariant that can be enforced by the type system (Layer 1) should not rely on static analysis (Layer 2); anything that static analysis, tests, formal models, runtime invariants or CI (Layers 2–6) can catch mechanically should not sit in prose rules (Layer 7).

## Constraints

Every addition under this framework must honour urlet's core design constraints:

- **Zero new runtime dependencies**: release binary size (~15–16 MB) and container image size (≤ 40 MB, `docs/SPEC.md` §3.3) must not grow for developer-only verification tooling.
- **MSRV 1.88 compatibility**: any `dev-dependencies` or `[lints]` configuration must pass `cargo +1.88 check --locked --all-targets`.
- **Fast pull-request CI**: the six required jobs in `.github/workflows/ci.yml` stay lean; millisecond static checks join `Lints and tests`, while heavy suites (mutation testing, fuzzing, extended property runs, dependency audits, TLA+ model checking) run on a separate nightly or pre-release schedule.
- **Native zero-dependency style first**: following `tests/contract.rs`, `tests/ci_workflow.rs`, `tests/postgres.rs` and `src/i18n/mod.rs`, structural invariants are written as plain Rust integration tests before introducing external tools.
- **Bilingual documentation**: prose docs stay mirrored between `docs/` and `docs/zh-TW/`, with one source line per paragraph checked by `scripts/prose-lint.sh`.

## Rules Push-Down Matrix

| Existing invariant | Prior defence | Target layer and mechanism |
|--------------------|---------------|----------------------------|
| `url_cleaning::clean` requires input already checked by `target::validate` | Comment in `src/services/url_cleaning.rs` (L7) | **L1**: `target::validate` returns `ValidatedTargetUrl`; `clean` accepts only `&ValidatedTargetUrl` |
| Write transactions must use `db::begin_write`, never `pool.begin()` | Comment in `src/db/mod.rs` (L7) | **L1 + L2**: `clippy.toml` disallows `sqlx::Pool::begin`; Phase 2 adds a dedicated `WriteTx` type |
| Portable SQL rules across SQLite and PostgreSQL (`docs/SPEC.md` §6.6) | PostgreSQL CI job only (L3/L6) | **L2**: `tests/architecture.rs` statically rejects SQLite-only constructs (`?`/`?N`, `IFNULL`, `INSERT OR IGNORE`, `last_insert_rowid`) in < 1 s |
| All SQL lives in `src/db/`; `routes` go through `services` | Prose rule in `docs/SPEC.md` NFR-MAINT-3 (L7) | **L1 + L2**: `tests/architecture.rs` forbids `sqlx::query*` outside `src/db/` and locks `routes -> db` and `db -> services` behind shrinking ratchets |
| Bilingual mirrors for `docs/`, `README`, `RELEASING` and `SECURITY` | Reminder in `AGENTS.md` (L7) | **L2**: `tests/architecture.rs` enforces file-for-file parity between English and `docs/zh-TW/` |
| Released migrations are immutable and registered on both backends | Startup checksum check on upgrade (L5) | **L2**: `tests/architecture.rs` embeds SHA-256 digests of released SQL files and verifies every disk file is registered in `src/db/migrate.rs` |
| No `.unwrap()` or `panic!()` in production code | Convention (L7) | **L2**: `[lints]` + `#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::panic))]` |
| OpenAPI contract agrees with live API responses | `(METHOD, path)` set equality in `tests/contract.rs` (L3) | **L3**: runtime JSON payload schema verification against embedded `openapi/dist/urlet.en.json` |
| Password-protected links never leak `target_url` before unlock | Example integration tests (L3) | **L1 + L4 + L5**: pure redirect decision state machine, TLA+ exhaustive check, and `debug_assert!` guard |

## The Seven Layers

### Layer 1 — Codebase Shape (the right thing is the easy thing)

Make illegal states unrepresentable so an agent cannot accidentally copy an unsafe pattern or omit a validation step.

- **Refinement types and newtypes**: introduce validated wrappers in two waves so diffs stay reviewable. Wave 1 covers security and transaction boundaries (`ValidatedTargetUrl`, `ValidSlug`, `RedirectType`, `SplashDelay`, `LinkStatus`, `WriteTx`); Wave 2 covers opaque database identifiers (`UserId`, `UrlId`, `DomainId`, `GroupId`).
- **Deep modules and acyclic boundaries**: extract shared pure types (timestamps, `ThemeAppearance`, `RedirectMode`, built-in rule constants) into a side-effect-free model module so imports form a strict DAG (`routes -> services -> db -> model`). Consolidate duplicated `sqlx::Error` classification into `src/db/mod.rs`. Gradually decompose oversized modules (`src/db/migrate.rs`, `src/routes/api_admin.rs`, `src/services/settings.rs`, `src/services/urls.rs`) along sub-domain lines.
- **AST-based codemods**: keep reusable `ast-grep` rules under `scripts/codemods/` for repository-wide refactors instead of brittle regex find-and-replace.
- **Dead code and visibility hygiene**: tighten internal helpers from `pub` to `pub(crate)` or private, eliminate unused paths, and replace bare `#[allow(...)]` attributes with justified `#[expect(..., reason = "...")]` (available since Rust 1.81, within MSRV 1.88).
- **Explicit non-goals**: do not replace `sqlx` with a heavy ORM, and do not add boilerplate repository traits where plain `src/db/*` functions are clearer.

### Layer 2 — Static Analysis (catches problems before anything runs)

Catch structural, portability and hygiene mistakes in seconds before executing integration suites.

- **Compiler and Clippy policy**: configure `[lints.rust]` and `[lints.clippy]` in `Cargo.toml` (`unsafe_code = "forbid"`, `todo`/`unimplemented`/`dbg_macro` denied, non-test `unwrap_used`/`panic` denied) and `clippy.toml` (`disallowed-methods` banning direct `sqlx::Pool::begin`, and later direct wall-clock/RNG bypasses once `Clock`/`Rng` injection lands).
- **Zero-dependency architecture test suite (`tests/architecture.rs`)**: enforces no `sqlx::query*` outside `src/db/`, shrinking ratchets for `routes -> db` and `db -> services`, static `docs/SPEC.md` §6.6 portable SQL scanning, bilingual documentation parity, and released migration SHA-256 immutability plus disk-to-registry completeness.
- **Ratchet discipline**: existing boundary exceptions are listed explicitly in `tests/architecture.rs` and may only shrink. Removing an exception without updating the ratchet fails the test so the baseline tightens permanently.
- **Dependency governance**: run `cargo-deny` (RustSec advisories, licence allowlist, banning OpenSSL to preserve static musl builds) and `cargo-machete` (unused dependencies) on the nightly/release workflow.

### Layer 3 — Testing (checks behaviour on examples, properties, models and mutations)

Preserve urlet's high-signal integration-heavy suite (~760 tests across SQLite and PostgreSQL, plus real-binary HTTP checks in `scripts/smoke.sh` and `scripts/merge-check.sh`) and extend it where example tests leave blind spots.

- **Contract payload verification**: extend `tests/contract.rs` beyond `(METHOD, path)` matching so integration tests verify live JSON responses against the embedded OpenAPI schemas.
- **Property-based testing (`proptest`, dev-dependency only)**: target pure security and parsing boundaries with MSRV-1.88-compatible `proptest` suites covering `target::validate` (scheme allowlist, no backslash confusion, host agreement with `url::Url`), `url_cleaning::clean` (idempotence and untouched query byte preservation), `guest_allowlist` (wildcard boundaries, dot-segment and encoded-separator rejection, empty-list deny-all), `public_quota::window` (invariant `start <= now < end` across IANA DST transitions), `slug::validate` (round-trip and reserved-word rejection), `custom_theme` CSS checks (blocking external resources under obfuscation), `export` CSV formula neutralisation, and `url_preview` bounded image validation.
- **Fuzzing**: host `cargo-fuzz` harnesses in a standalone `fuzz/` directory isolated from the root `Cargo.lock`, focusing on `url_preview::webp`, `custom_theme` CSS parsing, `target::validate`, `guest_allowlist` and `url_cleaning`. Discovered crashes become permanent fixtures under `tests/fixtures/`.
- **Golden / snapshot tests**: add a tiny zero-dependency golden helper (`URLET_UPDATE_GOLDEN=1`) for Prometheus `/metrics` exposition, CSV/JSON export output and structural invariants across the six themes.
- **Stateful model-based and differential testing**: drive `TestApp` alongside an in-memory reference model (`RefModel`) with random sequences of create/edit/disable/admin-lock/redirect/unlock/group-policy/delete operations; running the same suite under both SQLite and PostgreSQL automatically yields cross-backend differential testing.
- **Mutation testing**: run `cargo-mutants` on nightly/pre-release schedules scoped to security and policy modules (`target`, `guest_allowlist`, `url_cleaning`, `limits`, `domain_policy`, `redirect_mode`, `public_quota`, `middleware/csrf`, `middleware/auth`) rather than the entire 32k LOC crate.

### Layer 4 — Formal Methods (proves critical protocols on all inputs)

Apply formal verification selectively where state combinations or concurrency interleavings are hardest to exhaust by testing, and skip heavy theorem provers (Coq/Lean) whose maintenance cost outweighs their return on a single-binary web application.

- **TLA+ specifications (`docs/formal/`, checked by TLC in nightly CI)**:
  - `WriteSerializationAndQuota.tla`: models SQLite `BEGIN IMMEDIATE` and PostgreSQL `pg_advisory_xact_lock` write serialisation alongside user/guest quota checks, default-group/default-domain uniqueness transfers and asynchronous click-count updates. Verifies no quota overrun, no lost update and no deadlock.
  - `RedirectStateMachine.tla`: models `GET /{slug}` and `POST /{slug}/unlock` over the cross-product of `UrlState`, `admin_disabled_at`, `has_password`, unlock cookies, `RedirectMode`, social crawlers and custom previews. Verifies `NoTargetLeakWhileLocked`, `AdminLockDominatesOwner` and `TerminalStatesNeverRedirect`.
- **Optional Kani bounded harnesses**: targeted experiments on pure, IO-free routines (`metrics.rs` bucket monotonicity and overflow freedom, `url_preview/webp.rs` panic/OOB freedom).
- **Design by contract**: express preconditions via Layer 1 refinement types and postconditions via Layer 5 `debug_assert!` checks rather than a separate contract language.

### Layer 5 — Runtime (production observability, invariants and deterministic simulation)

- **Runtime invariants**: add `debug_assert!` guards in development and test builds at key boundaries (redirect never emits `Location` for a locked link, metrics buckets remain monotonic, theme/domain registries always hold one active default after reload, quota windows satisfy `start < end`). Production release builds stay fail-closed and log errors via `tracing` without panicking.
- **Deterministic simulation and replay**: inject thin zero-dependency `Clock` and `Rng` traits into `AppState` (`SystemClock` in production, `ManualClock` and seeded RNG in `TestApp`). Expiry, session TTLs, unlock cookies, rate-limit token refills, DST quota rollovers and maintenance pruning become millisecond, flake-free deterministic tests, and any stateful test failure can be replayed from its seed.
- **Observability, feature flags and safe rollouts**: extend the lock-free Prometheus `/metrics` registry with HTTP 5xx counts, write-lock wait latency, `ClickRecorder` queue depth/drops and maintenance job heartbeats; attach structured `tracing` spans (`request_id`, `actor_id`, `domain_id`, `db_dialect`); treat `settings` switches as secure-by-default runtime feature flags; pair `-rc.N` pre-releases with previous-version SQLite upgrade smoke tests as a self-hosted canary equivalent.

### Layer 6 — The Feedback Loop (making all layers usable by agents)

- **Tiered local check runner (`scripts/check.sh`)**:
  - `bash scripts/check.sh --fast` (target 5–15 s): `cargo fmt --check`, `scripts/prose-lint.sh`, `tests/architecture`, `tests/contract`, `tests/ci_workflow` and `python3 scripts/build-openapi.py --check` when PyYAML is available. Run after every focused edit.
  - `bash scripts/check.sh --pr` (target 1–3 min): Tier 1 plus `cargo clippy --locked --all-targets -- -D warnings`, full `cargo test --locked` (auto-using `cargo-nextest` if installed), `scripts/smoke.sh` and `scripts/merge-check.sh`. Mirrors `.github/workflows/ci.yml`.
  - Nightly / pre-release workflow (`.github/workflows/nightly.yml`): `cargo-deny`, `cargo-machete`, high-iteration `proptest`, scoped `cargo-mutants`, short `fuzz/` smoke runs and TLA+ TLC verification.
- **Hermetic and reproducible execution**: `--locked` across all Cargo invocations, `.cargo/config.toml` MSRV-aware dependency resolution, and isolated per-test SQLite directories / PostgreSQL databases.
- **Agent-readable diagnostics**: every custom guard emits the violated rule, exact file/location, rationale and remediation command so an agent can fix failures in one turn.
- **Agent evals**: maintain a compact set of representative benchmark tasks (adding an API route, adding a dual-backend migration, modifying redirect policy, updating bilingual docs) to measure whether framework improvements raise first-pass CI rates and catch regressions earlier.

### Layer 7 — Agent Judgment (only what tools cannot decide)

Once mechanical rules move into Layers 1–6, `AGENTS.md` stays concise and points agents to `scripts/check.sh` instead of repeating checklists. Human reviewers and AI agents reserve their judgement for product simplicity, API ergonomics and backwards compatibility, natural trilingual copy across six themes, threat modelling and semantic security review (alongside `docs/aegis/` records and independent PR review).

## Phased Delivery Plan

Each phase ships as an independent, green pull request recorded under P23 in `docs/PLAN.md`:

| Phase | Scope | New dependencies | Impact on PR CI |
|-------|-------|------------------|-----------------|
| **P23.0** | Add bilingual `docs/RELIABILITY.md` + `docs/zh-TW/RELIABILITY.md` and record P23 in `docs/PLAN.md` | None | None |
| **P23.1** | Configure `[lints]` + `clippy.toml`, add `tests/architecture.rs` (ratchets, §6.6 SQL, bilingual docs, migration SHA-256 immutability), add `scripts/check.sh` and trim `AGENTS.md` | None | < +1 s inside `Lints and tests` |
| **P23.2** | Introduce Wave 1 refinement types (`ValidatedTargetUrl`, `ValidSlug`, `RedirectType`, `SplashDelay`, `WriteTx`), break `db -> services` reverse imports via shared model types, unify DB error classification and add `scripts/codemods/` | None | None |
| **P23.3** | Inject `Clock`/`Rng` into `AppState`, add MSRV-safe `proptest` suites for 7 security/parsing modules, add OpenAPI response payload validation, golden tests and SQLite/PostgreSQL/`RefModel` stateful differential tests | Dev-only: `proptest` | ~+5–15 s |
| **P23.4** | Add nightly workflow (`cargo-deny`, `cargo-machete`, scoped `cargo-mutants`, `fuzz/`, high-case `proptest`), add two TLA+ specs under `docs/formal/`, expand `/metrics` and add `debug_assert!` invariants | Standalone `fuzz/` only | Zero on PR CI |
| **P23.5** | Add Agent Evals benchmark tasks, burn down `routes -> db` ratchets and split oversized (> 1,000 LOC) hotspot files | None | None |
