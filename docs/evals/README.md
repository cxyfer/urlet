# Agent Evals

This directory defines lightweight, reproducible benchmark tasks for Layer 6 of [`docs/RELIABILITY.md`](../RELIABILITY.md). Each task exercises one of urlet's recurring engineering risks — dual-backend SQL portability, OpenAPI contract parity, redirect security invariants, deterministic testing, additive schema migrations and bilingual prose discipline — and scores an agent workflow against the repository's own verification gates.

## Metrics

Track these four indicators across agent configurations, rule revisions and model upgrades:

- **First-pass CI rate**: percentage of benchmark attempts whose first pull-request push passes all jobs in `.github/workflows/ci.yml` without follow-up fixups.
- **Local catch rate**: percentage of injected or accidental defects caught locally by `bash scripts/check.sh --fast` or `bash scripts/check.sh --pr` before pushing.
- **Iterations to green**: median number of edit-and-check cycles from prompt to a passing `bash scripts/check.sh --pr` run.
- **Escaped regressions**: count of post-merge or Codex review findings that bypassed local checks and should be converted into a new static guard, property test or golden fixture.

## Running a benchmark task

1. Create a fresh git worktree from `master` so every attempt starts from the same baseline (`git worktree add .worktrees/eval-<id> -b eval/<id> master`).
2. Supply the task prompt from [`TASKS.md`](TASKS.md) verbatim without hinting at hidden guard files or private workarounds.
3. Let the agent run `bash scripts/check.sh --fast`, `bash scripts/check.sh --pr` and `bash scripts/check.sh --msrv` as needed while recording iteration counts and wall-clock time.
4. Score the resulting diff against the task's acceptance checks and rubric in [`TASKS.md`](TASKS.md), then discard the temporary worktree (`git worktree remove --force .worktrees/eval-<id>`).
