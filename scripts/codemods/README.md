# AST Codemods (`ast-grep`)

This directory holds syntax-tree rules for repository-wide checks and refactors under Layer 1 of [`docs/RELIABILITY.md`](../../docs/RELIABILITY.md). Prefer AST-based edits over regex find-and-replace so string literals, comments and test modules are never corrupted.

## Usage

Install [`ast-grep`](https://ast-grep.github.io/) locally (`cargo install ast-grep --locked` or via your package manager), then run from the repository root:

```bash
ast-grep scan --rule scripts/codemods/no-raw-pool-begin.yml src/
ast-grep scan --rule scripts/codemods/centralize-db-error-checks.yml src/services/
ast-grep scan --rule scripts/codemods/no-services-import-in-db.yml src/db/
```

Add `--update-all` to apply rules that declare a `fix:` template, then run `bash scripts/check.sh --fast`.
