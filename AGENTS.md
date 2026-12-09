# Agent notes

Instructions for AI agents working in this repository. They complement [`RELEASING.md`](RELEASING.md), which is the release contract, and [`README.md`](README.md).

## What this is

urlet is a self-hosted, multi-user URL shortener: one Rust binary (Axum, SQLx, Askama) and one SQLite file. No JavaScript build step, no external database, no cache. Read [`docs/SPEC.md`](docs/SPEC.md) before changing behaviour, [`docs/PLAN.md`](docs/PLAN.md) for where the work is heading, and [`docs/RELIABILITY.md`](docs/RELIABILITY.md) for the seven-layer verification framework.

## Before you call a change done

Use [`scripts/check.sh`](scripts/check.sh) for tiered local feedback — `--fast` after each edit (formatting, prose lint, architecture/contract/CI guards and OpenAPI freshness) and `--pr` before opening a pull request:

```bash
bash scripts/check.sh --fast  # seconds-level loop after edits
bash scripts/check.sh --pr    # full pre-PR gate (fmt, prose-lint, clippy, tests, smoke, merge-check)
bash scripts/check.sh --msrv  # checks Cargo.toml's rust-version (1.88)
```

Mechanical invariants (SQL confinement to `src/db/`, shrinking import boundary ratchets, §6.6 portable SQL rules, bilingual doc mirrors, released migration immutability, non-test `unwrap`/`panic` bans and `sqlx::Pool::begin` disallowance) are enforced by [`tests/architecture.rs`](tests/architecture.rs), [`Cargo.toml`](Cargo.toml) `[lints]` and [`clippy.toml`](clippy.toml).

The underlying checks run on every pull request — see [`.github/workflows/ci.yml`](.github/workflows/ci.yml) — and on every push to `master` that a green pull request did not already cover. A push that merges a passing pull request is skipped; direct pushes, force pushes and merges of untested changes still run in full. `merge-check.sh` stays a post-merge check for the group and domain flows.

A separate job covers the OpenAPI contracts. Changing anything under `openapi/` means regenerating them with `python3 scripts/build-openapi.py` — it needs PyYAML — and committing the result; the job reruns the same script with `--check`, which fails when the committed documents are stale, and lints both with Redocly. The contract-to-router tests in `tests/contract.rs` run with `cargo test` like any other.

A further job, `MSRV`, runs `cargo check --locked --all-targets` on the Rust version declared as `rust-version` in `Cargo.toml` (1.88), read from the manifest so the two cannot drift apart; every other job runs on stable and would not notice a dependency or an API that needs something newer. Run it locally with `rustup toolchain install 1.88 --profile minimal` and `cargo +1.88 check --locked --all-targets`. When it fails after a dependency change, decide whether to pin the offending crate with `cargo update -p <crate> --precise <version>`, rewrite the call, or raise `rust-version`; raising the minimum is a compatibility change for anyone building from source, so state the reason in the pull request. `.cargo/config.toml` sets `resolver.incompatible-rust-versions = "fallback"`, so a Cargo of 1.84 or newer prefers compatible versions when it updates `Cargo.lock`.

A `PostgreSQL` job runs the integration suites again against a `postgres:17-alpine` service, with `URLET_TEST_DATABASE_URL` pointing at it and `URLET_REQUIRE_POSTGRES=1` so `tests/postgres.rs` fails instead of skipping when the server is missing. Every `TestApp` creates and drops a database of its own there. Run it locally against any server whose role may create databases: `URLET_TEST_DATABASE_URL=postgres://postgres:postgres@localhost:5432/postgres URLET_REQUIRE_POSTGRES=1 cargo test --tests`. SQL that only one backend accepts is the usual failure; [`docs/SPEC.md`](docs/SPEC.md) §6.6 lists the portable forms. A schema change needs a migration on both sides, `migrations/NNNN_name.sql` and `migrations/postgres/NNNN_name.sql` with the same version, registered in `src/db/migrate.rs`; the parity test in `tests/postgres.rs` fails when the two schemas drift.

Adding a job to `ci.yml` means adding its `name:` to the gate's `REQUIRED` list. `tests/ci_workflow.rs` checks that the two agree, so `cargo test` fails rather than letting a pull request drop a job and still look tested.

Schema changes go in `migrations/` and run at startup. Migrations are additive and checksum-protected: never edit one that has already been released, add a new file instead.

## Commit messages

Gitmoji subject, imperative, scoped — `✨ feat(groups): ...`, `🐛 fix(domains): ...`, `📝 docs: ...`, `👷 ci: ...`. Merged pull requests keep their `(#N)` suffix in the subject; [`scripts/release-notes.sh`](scripts/release-notes.sh) relies on it to find the pull request.

## Pull request reviews

A pull request counts as reviewed when an independent reviewer has signed it off, or when `chatgpt-codex-connector[bot]` has reacted 👍 to the pull request itself: that reaction is the Codex review finding nothing to flag. Check it with `gh api 'repos/{owner}/{repo}/issues/<N>/reactions' --jq '.[] | select(.user.login == "chatgpt-codex-connector[bot]") | "\(.content) \(.created_at)"'`.

The reaction covers only the commits Codex saw, so it must be newer than the last push to the branch; after a later push, wait for a fresh one. Review comments from the bot mean it did find something: resolve them before treating the pull request as reviewed.

Reviewed is not the same as cleared to merge. Merging still needs the maintainer's go-ahead.

## Documentation

Prose docs are bilingual: every file under `docs/` has a Traditional Chinese mirror under `docs/zh-TW/`, and `RELEASING.md` and `SECURITY.md` mirror to `docs/zh-TW/RELEASING.md` and `docs/zh-TW/SECURITY.md`. Update both sides. UI strings live in `src/i18n/{en,zh-Hant,zh-Hans}.json`.

Never hard-wrap Markdown prose: write each paragraph, list item and blockquote on one source line and let the editor soft-wrap. GitHub renders a newline inside a paragraph as a space, which leaves stray gaps in the Chinese mirrors, and inside a release body as a hard line break. Tables, code blocks and headings are unaffected. [`scripts/prose-lint.sh`](scripts/prose-lint.sh) enforces the rule for every tracked `.md` file, and the Formatting job in CI runs it.

## Releases — the notes format is mandatory

**Every GitHub Release uses the standard format.** Never hand-write a release body, and never ship GitHub's generated notes as the final body.

1. Read [`RELEASING.md`](RELEASING.md) before tagging anything.
2. Scaffold the notes with [`scripts/release-notes.sh`](scripts/release-notes.sh); it fills in `What's Changed`, `New Contributors` and `Full Changelog` from the commits and pull requests.
3. Shape the rest with [`.github/release-notes-template.md`](.github/release-notes-template.md): a `> [!IMPORTANT]` summary with the upgrade notes, a `## Highlights` list grouped by area, then `## What's Changed`, `## New Contributors` when it applies, and `**Full Changelog**`.
4. English only. The docs are bilingual; the release notes are not.
5. A `-rc.N` tag is published with `--prerelease` and never moves `latest`.
6. Image tags mirror the git tag and keep the `v` prefix (`v1.3.0`, `v1.3`, `v1`); `latest` is the only tag without it. The exact tag is generated with `pattern={{raw}}` because `metadata-action` ignores custom patterns for pre-releases.
7. Keep every prose paragraph and highlight bullet on one source line: GitHub renders a newline inside a release body as a hard break. Check the draft with [`scripts/release-notes-lint.sh`](scripts/release-notes-lint.sh) before publishing.

Never push a release tag until the version bump and a refreshed `Cargo.lock` are on `master`: the workflow validates the tag against `Cargo.toml`, and a published tag cannot be reused.
