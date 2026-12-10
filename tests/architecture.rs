//! Architectural, portability and documentation invariants (docs/RELIABILITY.md, Layer 2).
//!
//! These checks push mechanical rules out of prose (`AGENTS.md`, `docs/SPEC.md`)
//! into fast, zero-dependency Rust tests that run in milliseconds as part of
//! `cargo test` and `scripts/check.sh --fast`:
//!
//! 1. All `sqlx::query*` calls live strictly under `src/db/` (SPEC NFR-MAINT-3).
//! 2. `src/db/` never imports `crate::routes::`, and existing reverse imports of
//!    `crate::services::` sit behind a shrinking ratchet.
//! 3. Existing direct `crate::db::` imports in `src/routes/` sit behind a
//!    shrinking ratchet so new handlers go through `crate::services::`.
//! 4. SQL literals in `src/db/` obey the portable SQLite/PostgreSQL rules of
//!    `docs/SPEC.md` §6.6, and write paths never call `.begin()` directly.
//! 5. Bilingual documentation stays mirrored file-for-file between English and
//!    `docs/zh-TW/`.
//! 6. Released SQL migrations are immutable (SHA-256 pinned), every disk file
//!    is registered in `src/db/migrate.rs`, and post-baseline SQLite/PostgreSQL
//!    migrations keep matching version names.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use urlet::db::migrate::{MIGRATIONS, PG_MIGRATIONS};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Recursively collect files with `extension` under `dir`, returning paths
/// relative to the repository root with `/` separators.
fn collect_files(dir: &Path, extension: &str) -> Vec<String> {
    let root = repo_root();
    let mut found = Vec::new();
    let mut stack = vec![root.join(dir)];
    while let Some(current) = stack.pop() {
        let entries = fs::read_dir(&current)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", current.display()));
        for entry in entries {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some(extension) {
                let rel = path
                    .strip_prefix(&root)
                    .expect("relative to repo root")
                    .to_string_lossy()
                    .replace('\\', "/");
                found.push(rel);
            }
        }
    }
    found.sort();
    found
}

/// Strip `#[cfg(test)]` items (both helper functions and `mod tests { ... }`)
/// and whole-line `//` comments, returning `(1-based line number, text)` pairs
/// of production code.
fn production_lines(source: &str) -> Vec<(usize, String)> {
    let mut kept = Vec::new();
    let mut pending_cfg_test = false;
    let mut skipping_depth: usize = 0;
    let mut in_block_comment = false;

    for (idx, raw_line) in source.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_comments(raw_line, &mut in_block_comment);
        let trimmed = line.trim();

        if skipping_depth > 0 {
            let (opens, closes) = count_braces_outside_strings(trimmed);
            skipping_depth = skipping_depth.saturating_add(opens).saturating_sub(closes);
            continue;
        }

        if trimmed == "#[cfg(test)]" {
            pending_cfg_test = true;
            continue;
        }

        if pending_cfg_test {
            // Skip sibling attributes (`#[allow(...)]`, doc comments already stripped).
            if trimmed.is_empty() || trimmed.starts_with("#[") {
                continue;
            }
            let (opens, closes) = count_braces_outside_strings(trimmed);
            if opens > 0 {
                pending_cfg_test = false;
                skipping_depth = opens.saturating_sub(closes);
                continue;
            }
            if trimmed.ends_with(';') {
                // Single-line `#[cfg(test)] use ...;` or `mod tests;`
                pending_cfg_test = false;
                continue;
            }
            // Multi-line function signature before its opening `{` — stay pending.
            continue;
        }

        if !trimmed.is_empty() {
            kept.push((line_no, line));
        }
    }

    kept
}

/// Remove `//` line comments and `/* ... */` block comments outside string literals.
fn strip_comments(line: &str, in_block: &mut bool) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    let mut in_string = false;

    while i < bytes.len() {
        if *in_block {
            if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                *in_block = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }

        if in_string {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                out.push(bytes[i] as char);
                out.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_string = false;
            }
            let ch = line[i..].chars().next().expect("char");
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            break;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            *in_block = true;
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            in_string = true;
        }
        let ch = line[i..].chars().next().expect("char");
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

/// Count `{` and `}` characters outside string and char literals.
fn count_braces_outside_strings(line: &str) -> (usize, usize) {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut opens = 0;
    let mut closes = 0;
    let mut in_string = false;

    while i < bytes.len() {
        if in_string {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'"' => in_string = true,
            b'\'' if i + 2 < bytes.len() && bytes[i + 2] == b'\'' => {
                i += 3;
                continue;
            }
            b'\'' if i + 3 < bytes.len() && bytes[i + 1] == b'\\' && bytes[i + 3] == b'\'' => {
                i += 4;
                continue;
            }
            b'{' => opens += 1,
            b'}' => closes += 1,
            _ => {}
        }
        i += 1;
    }

    (opens, closes)
}

/// Extract Rust string literals (`"..."` and `r#"..."#`) from production code
/// along with their starting 1-based line number.
fn extract_string_literals(source: &str) -> Vec<(usize, String)> {
    let lines = production_lines(source);
    // Reconstruct a single buffer while recording each byte offset's line number.
    let mut joined = String::new();
    let mut line_starts: Vec<(usize, usize)> = Vec::new();
    for (line_no, text) in &lines {
        line_starts.push((joined.len(), *line_no));
        joined.push_str(text);
        joined.push('\n');
    }

    let line_of = |offset: usize| -> usize {
        match line_starts.binary_search_by_key(&offset, |(start, _)| *start) {
            Ok(idx) => line_starts[idx].1,
            Err(idx) => line_starts[idx.saturating_sub(1)].1,
        }
    };

    let bytes = joined.as_bytes();
    let mut literals = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        // Raw string literal `r"..."` or `r#"..."#`.
        if bytes[i] == b'r'
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let mut hashes = 0usize;
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'"' {
                let start_line = line_of(i);
                let content_start = j + 1;
                let mut k = content_start;
                let mut end = None;
                while k < bytes.len() {
                    if bytes[k] == b'"' {
                        let mut matched = 0;
                        while matched < hashes
                            && k + 1 + matched < bytes.len()
                            && bytes[k + 1 + matched] == b'#'
                        {
                            matched += 1;
                        }
                        if matched == hashes {
                            end = Some((k, k + 1 + hashes));
                            break;
                        }
                    }
                    k += 1;
                }
                if let Some((content_end, next_i)) = end {
                    literals.push((start_line, joined[content_start..content_end].to_string()));
                    i = next_i;
                    continue;
                }
            }
        }

        // Ordinary `"..."` string literal.
        if bytes[i] == b'"' {
            let start_line = line_of(i);
            let mut value = String::new();
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    match bytes[i + 1] {
                        b'n' => value.push('\n'),
                        b't' => value.push('\t'),
                        b'"' => value.push('"'),
                        b'\\' => value.push('\\'),
                        other => {
                            value.push('\\');
                            value.push(other as char);
                        }
                    }
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                let ch = joined[i..].chars().next().expect("char");
                value.push(ch);
                i += ch.len_utf8();
            }
            literals.push((start_line, value));
            continue;
        }

        i += 1;
    }

    literals
}

// -----------------------------------------------------------------------------
// 1. SQL confinement (SPEC NFR-MAINT-3)
// -----------------------------------------------------------------------------

#[test]
fn no_sqlx_queries_outside_src_db() {
    const FORBIDDEN: &[&str] = &[
        "sqlx::query(",
        "sqlx::query_as(",
        "sqlx::query_as::<",
        "sqlx::query_scalar(",
        "sqlx::query_scalar::<",
        "sqlx::raw_sql(",
        "sqlx::QueryBuilder",
    ];

    let mut violations = Vec::new();
    let mut db_queries = 0usize;

    for rel in collect_files(Path::new("src"), "rs") {
        let source = fs::read_to_string(repo_root().join(&rel)).expect("read source");
        for (line_no, line) in production_lines(&source) {
            for pattern in FORBIDDEN {
                if line.contains(pattern) {
                    if rel.starts_with("src/db/") {
                        db_queries += 1;
                    } else {
                        violations.push(format!("{rel}:{line_no}: `{pattern}`"));
                    }
                }
            }
        }
    }

    assert!(
        db_queries >= 50,
        "[ARCH-SQL-CONFINEMENT] expected at least 50 sqlx::query calls in src/db/, saw {db_queries}; scanner may be broken"
    );
    assert!(
        violations.is_empty(),
        "[ARCH-SQL-CONFINEMENT] SQL queries must live strictly in src/db/ (SPEC NFR-MAINT-3).\nViolations:\n  {}\nMove these queries into a module under src/db/ and expose typed helpers instead.",
        violations.join("\n  ")
    );
}

// -----------------------------------------------------------------------------
// 2 & 3. Module import boundary ratchets
// -----------------------------------------------------------------------------

/// Verify that `observed` matches the shrinking ratchet `baseline`:
/// - no new file may introduce the disallowed import,
/// - no listed file may exceed its recorded count,
/// - any listed file whose count decreased must update `baseline` so the ratchet
///   tightens permanently.
fn assert_ratchet(
    rule_id: &str,
    description: &str,
    remediation: &str,
    observed: &BTreeMap<String, usize>,
    baseline: &[(&str, usize)],
) {
    let expected: BTreeMap<String, usize> = baseline
        .iter()
        .map(|(file, count)| ((*file).to_string(), *count))
        .collect();

    let mut failures = Vec::new();

    for (file, &count) in observed {
        match expected.get(file) {
            None => failures.push(format!(
                "NEW violation in `{file}` ({count} occurrences) — not in ratchet baseline"
            )),
            Some(&limit) if count > limit => failures.push(format!(
                "GREW in `{file}`: {count} occurrences exceeds ratchet limit {limit}"
            )),
            Some(&limit) if count < limit => failures.push(format!(
                "SHRUNK in `{file}`: {count} < {limit} — tighten the ratchet baseline in tests/architecture.rs!"
            )),
            _ => {}
        }
    }

    for (file, &limit) in &expected {
        if !observed.contains_key(file) {
            failures.push(format!(
                "CLEARED in `{file}` (was {limit}) — remove it from the ratchet baseline in tests/architecture.rs!"
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "[{rule_id}] {description}\n  {}\n{remediation}",
        failures.join("\n  ")
    );
}

/// Existing reverse imports `src/db/* -> crate::services::*`.
/// Eliminated in P23.2; kept as an empty ratchet so reverse imports can never creep back.
const ALLOWED_DB_SERVICE_IMPORTS: &[(&str, usize)] = &[];

#[test]
fn model_is_bottom_layer_without_upward_imports() {
    const FORBIDDEN_PREFIXES: &[&str] = &[
        "crate::db::",
        "crate::services::",
        "crate::routes::",
        "crate::middleware::",
        "crate::state::",
    ];
    let files = collect_files(Path::new("src/model"), "rs");
    assert!(
        files.len() >= 4,
        "[ARCH-BOUNDARY-MODEL] expected at least 4 files under src/model/, found {}",
        files.len()
    );
    let mut violations = Vec::new();
    for rel in files {
        let source = fs::read_to_string(repo_root().join(&rel)).expect("read model source");
        for (line_no, line) in production_lines(&source) {
            for prefix in FORBIDDEN_PREFIXES {
                if line.contains(prefix) {
                    violations.push(format!("{rel}:{line_no}: `{}`", line.trim()));
                }
            }
        }
    }
    assert!(
        violations.is_empty(),
        "[ARCH-BOUNDARY-MODEL] src/model/ sits at the bottom of the dependency DAG and must never import db/services/routes/middleware/state:\n  {}",
        violations.join("\n  ")
    );
}

#[test]
fn db_does_not_import_routes_and_obeys_services_ratchet() {
    let mut route_violations = Vec::new();
    let mut service_imports = BTreeMap::new();

    for rel in collect_files(Path::new("src/db"), "rs") {
        let source = fs::read_to_string(repo_root().join(&rel)).expect("read db source");
        let mut count = 0usize;
        for (line_no, line) in production_lines(&source) {
            if line.contains("crate::routes::") {
                route_violations.push(format!("{rel}:{line_no}: `{}`", line.trim()));
            }
            if line.contains("crate::services::") {
                count += 1;
            }
        }
        if count > 0 {
            service_imports.insert(rel, count);
        }
    }

    assert!(
        route_violations.is_empty(),
        "[ARCH-BOUNDARY-DB] src/db/ must never depend on src/routes/:\n  {}",
        route_violations.join("\n  ")
    );

    assert_ratchet(
        "ARCH-BOUNDARY-DB",
        "src/db/ must not add new dependencies on crate::services:: (Layer 1 DAG).",
        "Move shared pure types/constants into a lower layer instead of importing services from db.",
        &service_imports,
        ALLOWED_DB_SERVICE_IMPORTS,
    );
}

/// Existing direct `crate::db::` references in `src/routes/`.
/// This list may only shrink as handlers move behind `crate::services::` facades.
const ALLOWED_ROUTES_DB_IMPORTS: &[(&str, usize)] = &[
    ("src/routes/api_admin.rs", 15),
    ("src/routes/api_auth.rs", 2),
    ("src/routes/api_export.rs", 1),
    ("src/routes/api_invites.rs", 4),
    ("src/routes/api_public.rs", 2),
    ("src/routes/api_stats.rs", 2),
    ("src/routes/api_tags.rs", 1),
    ("src/routes/api_tokens.rs", 1),
    ("src/routes/api_urls.rs", 3),
    ("src/routes/assets.rs", 1),
    ("src/routes/dto.rs", 4),
    ("src/routes/health.rs", 1),
    ("src/routes/pages/account.rs", 4),
    ("src/routes/pages/admin.rs", 11),
    ("src/routes/pages/dashboard.rs", 3),
    ("src/routes/pages/home.rs", 2),
    ("src/routes/pages/invites.rs", 4),
    ("src/routes/pages/link_form.rs", 1),
    ("src/routes/pages/mod.rs", 1),
    ("src/routes/pages/urls.rs", 7),
    ("src/routes/previews.rs", 1),
    ("src/routes/redirect.rs", 2),
];

#[test]
fn routes_obey_direct_db_import_ratchet() {
    let mut db_imports = BTreeMap::new();

    for rel in collect_files(Path::new("src/routes"), "rs") {
        let source = fs::read_to_string(repo_root().join(&rel)).expect("read route source");
        let mut count = 0usize;
        for (_, line) in production_lines(&source) {
            count += line.matches("crate::db::").count();
        }
        if count > 0 {
            db_imports.insert(rel, count);
        }
    }

    assert_ratchet(
        "ARCH-BOUNDARY-ROUTES",
        "src/routes/ must not add new direct crate::db:: calls (route handlers should call crate::services::).",
        "Route new business logic and queries through crate::services:: rather than touching crate::db:: directly.",
        &db_imports,
        ALLOWED_ROUTES_DB_IMPORTS,
    );
}

// -----------------------------------------------------------------------------
// 4. Portable SQL static checks (docs/SPEC.md §6.6)
// -----------------------------------------------------------------------------

fn looks_like_sql(literal: &str) -> bool {
    let upper = literal.to_ascii_uppercase();
    // Exclude URL templates like `sqlite://...` or `postgres://...`.
    if upper.starts_with("SQLITE:") || upper.starts_with("POSTGRES:") {
        return false;
    }
    let trimmed = upper.trim_start();
    [
        "SELECT ",
        "INSERT ",
        "UPDATE ",
        "DELETE ",
        "WITH ",
        "WHERE ",
        "AND ",
        "SET ",
        "ON CONFLICT",
    ]
    .iter()
    .any(|kw| trimmed.starts_with(kw))
}

fn check_portable_sql_literal(literal: &str) -> Vec<&'static str> {
    let mut issues = Vec::new();
    let upper = literal.to_ascii_uppercase();

    if upper.contains("IFNULL(") || upper.contains("IFNULL (") {
        issues.push("SPEC §6.6 rule 2: use COALESCE(...) instead of IFNULL(...)");
    }
    if upper.contains("INSERT OR IGNORE") || upper.contains("INSERT OR REPLACE") {
        issues.push("SPEC §6.6 rule 2: use INSERT ... ON CONFLICT ... DO NOTHING/UPDATE instead of INSERT OR ...");
    }
    if upper.contains("LAST_INSERT_ROWID") {
        issues.push("SPEC §6.6 rule 2: use RETURNING id instead of last_insert_rowid()");
    }
    if has_qmark_placeholder(&upper) {
        issues.push("SPEC §6.6 rule 1: use numbered $1..$N placeholders instead of ? or ?N");
    }
    if has_uncast_sum(&upper) {
        issues.push("SPEC §6.6 rule 3: wrap SUM(...) in CAST(... AS BIGINT) for PostgreSQL Any driver compatibility");
    }

    issues
}

/// Detect `?` or `?N` SQL bind placeholders outside single-quoted SQL string literals.
fn has_qmark_placeholder(sql_upper: &str) -> bool {
    let bytes = sql_upper.as_bytes();
    let mut in_single_quote = false;
    let mut i = 0;

    while i < bytes.len() {
        if in_single_quote {
            if bytes[i] == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single_quote = false;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'\'' {
            in_single_quote = true;
            i += 1;
            continue;
        }
        if bytes[i] == b'?' {
            // `?` followed by whitespace, punctuation, end-of-string or digits (`?1`) is a SQLite placeholder.
            let prev_ok = i == 0
                || bytes[i - 1].is_ascii_whitespace()
                || matches!(bytes[i - 1], b'=' | b'(' | b',' | b'<' | b'>' | b'+' | b'-');
            let next_ok = i + 1 == bytes.len()
                || bytes[i + 1].is_ascii_whitespace()
                || bytes[i + 1].is_ascii_digit()
                || matches!(bytes[i + 1], b',' | b')' | b';');
            if prev_ok && next_ok {
                return true;
            }
        }
        i += 1;
    }

    false
}

/// Detect `SUM(` that is not wrapped in `CAST(... AS BIGINT)`.
fn has_uncast_sum(sql_upper: &str) -> bool {
    let mut search_from = 0;
    while let Some(offset) = sql_upper[search_from..].find("SUM(") {
        let pos = search_from + offset;
        let boundary_ok = pos == 0
            || !(sql_upper.as_bytes()[pos - 1].is_ascii_alphanumeric()
                || sql_upper.as_bytes()[pos - 1] == b'_');
        if boundary_ok {
            let prefix = sql_upper[..pos].trim_end();
            // Valid forms are `CAST(SUM(...) AS BIGINT)` or `CAST(COALESCE(SUM(...), 0) AS BIGINT)`.
            let wrapped = prefix.ends_with("CAST(") || prefix.ends_with("CAST(COALESCE(");
            if !wrapped {
                return true;
            }
        }
        search_from = pos + 4;
    }
    false
}

#[test]
fn portable_sql_rules_in_src_db() {
    let mut violations = Vec::new();
    let mut sql_literals_scanned = 0usize;

    for rel in collect_files(Path::new("src/db"), "rs") {
        // `migrate.rs` intentionally runs SQLite-native pragmas and rebuild migrations.
        if rel == "src/db/migrate.rs" {
            continue;
        }
        let source = fs::read_to_string(repo_root().join(&rel)).expect("read db file");

        for (line_no, literal) in extract_string_literals(&source) {
            if !looks_like_sql(&literal) {
                continue;
            }
            sql_literals_scanned += 1;
            for issue in check_portable_sql_literal(&literal) {
                violations.push(format!("{rel}:{line_no}: {issue}"));
            }
        }

        // Guard against bypassing `db::begin_write` via raw `.begin()` on a pool.
        for (line_no, line) in production_lines(&source) {
            if line.contains(".begin()") {
                violations.push(format!(
                    "{rel}:{line_no}: direct `.begin()` bypasses write serialisation (SPEC FR-DB-6); use `db::begin_write`"
                ));
            }
        }
    }

    assert!(
        sql_literals_scanned >= 50,
        "[ARCH-PORTABLE-SQL] scanned only {sql_literals_scanned} SQL literals in src/db/; scanner may be broken"
    );
    assert!(
        violations.is_empty(),
        "[ARCH-PORTABLE-SQL] Non-portable SQL detected in src/db/:\n  {}",
        violations.join("\n  ")
    );
}

#[test]
fn portable_sql_scanner_catches_non_portable_constructs() {
    assert!(!check_portable_sql_literal("SELECT IFNULL(title, '') FROM urls").is_empty());
    assert!(
        !check_portable_sql_literal("INSERT OR IGNORE INTO tags (name) VALUES ($1)").is_empty()
    );
    assert!(!check_portable_sql_literal("SELECT last_insert_rowid()").is_empty());
    assert!(!check_portable_sql_literal("SELECT id FROM urls WHERE slug = ?").is_empty());
    assert!(!check_portable_sql_literal("SELECT id FROM urls WHERE slug = ?1").is_empty());
    assert!(!check_portable_sql_literal("SELECT SUM(clicks) FROM url_daily_stats").is_empty());
    // Portable forms must pass cleanly.
    assert!(
        check_portable_sql_literal(
            "SELECT COALESCE(title, '?'), CAST(COALESCE(SUM(click_count), 0) AS BIGINT) FROM urls WHERE id = $1"
        )
        .is_empty()
    );
}

// -----------------------------------------------------------------------------
// 5. Bilingual documentation mirror parity
// -----------------------------------------------------------------------------

fn collect_markdown_relpaths(dir: &Path, skip_top_dirs: &[&str]) -> BTreeSet<String> {
    fn walk(
        base: &Path,
        current: &Path,
        is_top: bool,
        skip_top_dirs: &[&str],
        out: &mut BTreeSet<String>,
    ) {
        let Ok(entries) = fs::read_dir(current) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if path.is_dir() {
                if is_top && skip_top_dirs.iter().any(|skip| *skip == name_str) {
                    continue;
                }
                walk(base, &path, false, skip_top_dirs, out);
            } else if path.extension().and_then(|s| s.to_str()) == Some("md") {
                let rel = path
                    .strip_prefix(base)
                    .expect("strip base")
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel);
            }
        }
    }

    let mut out = BTreeSet::new();
    walk(dir, dir, true, skip_top_dirs, &mut out);
    out
}

#[test]
fn bilingual_docs_are_mirrored() {
    let root = repo_root();
    // Skip `zh-TW` (the mirror root itself) and `aegis` (historical work logs).
    let en_docs = collect_markdown_relpaths(&root.join("docs"), &["zh-TW", "aegis"]);
    let zh_docs = collect_markdown_relpaths(&root.join("docs/zh-TW"), &["aegis"]);

    // Root-level documents that mirror into `docs/zh-TW/`.
    let root_mirrored: BTreeSet<String> = ["RELEASING.md", "SECURITY.md"]
        .into_iter()
        .map(String::from)
        .collect();

    assert!(
        en_docs.len() >= 6,
        "[ARCH-BILINGUAL-DOCS] expected at least 6 docs/*.md files, found {}",
        en_docs.len()
    );

    let expected_zh: BTreeSet<String> = en_docs.union(&root_mirrored).cloned().collect();
    let missing_zh: Vec<_> = expected_zh.difference(&zh_docs).cloned().collect();
    let orphan_zh: Vec<_> = zh_docs.difference(&expected_zh).cloned().collect();

    assert!(
        missing_zh.is_empty() && orphan_zh.is_empty(),
        "[ARCH-BILINGUAL-DOCS] docs/ and docs/zh-TW/ are out of sync.\n  missing in docs/zh-TW/: {missing_zh:?}\n  extra in docs/zh-TW/ without English counterpart: {orphan_zh:?}\nUpdate both languages together (see AGENTS.md)."
    );

    for root_file in &root_mirrored {
        assert!(
            root.join(root_file).is_file(),
            "[ARCH-BILINGUAL-DOCS] expected root file `{root_file}` to exist"
        );
    }
    assert!(
        root.join("README.md").is_file() && root.join("README.zh-TW.md").is_file(),
        "[ARCH-BILINGUAL-DOCS] README.md and README.zh-TW.md must both exist"
    );
}

// -----------------------------------------------------------------------------
// 6. Released migration immutability & dual-backend registration
// -----------------------------------------------------------------------------

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// SHA-256 digests of already-released SQLite migrations (`0001`–`0018`).
/// Never edit a released migration file; append a new migration instead.
const RELEASED_SQLITE_MIGRATIONS: &[(&str, &str)] = &[
    (
        "0001_init",
        "be0a1a2a62b5615c352e53540ac912d84488c08893558c6ad98f28d3cdfa3460",
    ),
    (
        "0002_clicks_indexes",
        "3585ba7bf78910a371697954ac8d0d70cefdcf50f6e9873e56efd302c22ad5c8",
    ),
    (
        "0003_multi_domain",
        "a65874b56bc7e2fe7b68a0a8a52d2eaca866406c1ea7abb7fae4a1dcf5527b80",
    ),
    (
        "0004_user_groups",
        "e4cf1ce5f1d5a2f05e5e0dcdf86e9950f3309ffbb75ebe0f06a2642e76140cf3",
    ),
    (
        "0005_group_domains",
        "55c7f373955a02ff138e92e9bccee787ff1d6f00ba80ff5adef196f2ff12d6d6",
    ),
    (
        "0006_group_invite_quotas",
        "bc6f750ecce83f1c84715ac96ad9c5d03b5297fc0febda10dd9caea3e65e7227",
    ),
    (
        "0007_member_invites",
        "888ca44f5ea68275a38e1d77a21c6b1af405a6a0fa673b889a472390b2ec315f",
    ),
    (
        "0008_invite_creator_index",
        "af51ed6f3b1cb02a666ff3ae675e68fb83c1e1b931a53909d3981d9271a62312",
    ),
    (
        "0009_invite_code_sealed",
        "9ae7877cb4d42e8226c190e6b7f0727282ea6d0964943485a29703f42b8716a9",
    ),
    (
        "0010_themes",
        "a43bc8cb00439d13986be26937871b0e2138b256d49e4e82938df6eb7824c313",
    ),
    (
        "0011_splash_pages",
        "a074343b159f0758869931149f5c8ccb3e10d1bc9961739bf924dbf7e7081d89",
    ),
    (
        "0012_custom_themes",
        "83bae504c454eeebcccb7468606417d10925f2eb7ca26a02477273bbb11bab4b",
    ),
    (
        "0013_custom_theme_appearance",
        "d4888f24d37bd807d247862d402d87cd3659f2b017b7e0faafc6ebd63e6a6583",
    ),
    (
        "0014_invite_issuance_released",
        "ec5eb72f5631161bc6f145a1156e6726b47c4fcc3a24433bb128afad5c1f2178",
    ),
    (
        "0015_public_shorten",
        "6901fd5e484913f03d57339b19b3714ad2697bc9ca5cf7a06cd5c2e6a8276753",
    ),
    (
        "0016_url_previews",
        "c6064f5da9f54466a8dc92ce7606a2a9da2cd60d49444de50b11202d128d7fef",
    ),
    (
        "0017_public_creation_quota",
        "79c074cb43b7c0e502683094b81279b62d4ef93b5a9438f49ebc17faaa86b57b",
    ),
    (
        "0018_admin_url_lock",
        "56bee012b3d576b03dc890e1768a87b29fab0d6aee6d9e92bf996a4ba5dcd280",
    ),
];

/// SHA-256 digests of already-released PostgreSQL migrations (`0001_baseline`).
const RELEASED_PG_MIGRATIONS: &[(&str, &str)] = &[(
    "0001_baseline",
    "77bcc0fb6d398f2254121530bcf20872ac51f5d5b2ce8d1127e259cf0485c43a",
)];

#[test]
fn released_migrations_are_immutable_and_registered() {
    let root = repo_root();

    // 1. Every SQLite file on disk matches `MIGRATIONS` in exact order.
    let mut sqlite_files: Vec<String> = fs::read_dir(root.join("migrations"))
        .expect("read migrations/")
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.path().is_file() && e.path().extension().and_then(|s| s.to_str()) == Some("sql")
        })
        .map(|e| {
            e.path()
                .file_stem()
                .expect("file stem")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    sqlite_files.sort();
    let sqlite_registered: Vec<String> = MIGRATIONS.iter().map(|m| m.version.to_string()).collect();
    assert_eq!(
        sqlite_files, sqlite_registered,
        "[ARCH-MIGRATION-REG] migrations/*.sql on disk disagrees with MIGRATIONS in src/db/migrate.rs"
    );

    // 2. Every PostgreSQL file on disk matches `PG_MIGRATIONS` in exact order.
    let mut pg_files: Vec<String> = fs::read_dir(root.join("migrations/postgres"))
        .expect("read migrations/postgres/")
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.path().is_file() && e.path().extension().and_then(|s| s.to_str()) == Some("sql")
        })
        .map(|e| {
            e.path()
                .file_stem()
                .expect("file stem")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    pg_files.sort();
    let pg_registered: Vec<String> = PG_MIGRATIONS
        .iter()
        .map(|m| m.version.to_string())
        .collect();
    assert_eq!(
        pg_files, pg_registered,
        "[ARCH-MIGRATION-REG] migrations/postgres/*.sql on disk disagrees with PG_MIGRATIONS in src/db/migrate.rs"
    );

    // 3. Released migrations must never be modified in place.
    for (idx, (version, expected_sha)) in RELEASED_SQLITE_MIGRATIONS.iter().enumerate() {
        let actual = &MIGRATIONS[idx];
        assert_eq!(
            actual.version, *version,
            "[ARCH-MIGRATION-IMMUTABLE] SQLite migration #{idx} version changed from `{version}` to `{}`",
            actual.version
        );
        let actual_sha = sha256_hex(actual.sql.as_bytes());
        assert_eq!(
            actual_sha, *expected_sha,
            "[ARCH-MIGRATION-IMMUTABLE] released SQLite migration `migrations/{version}.sql` was modified! Migrations are append-only; revert it and add a new numbered migration instead."
        );
    }

    for (idx, (version, expected_sha)) in RELEASED_PG_MIGRATIONS.iter().enumerate() {
        let actual = &PG_MIGRATIONS[idx];
        assert_eq!(
            actual.version, *version,
            "[ARCH-MIGRATION-IMMUTABLE] PostgreSQL migration #{idx} version changed from `{version}` to `{}`",
            actual.version
        );
        let actual_sha = sha256_hex(actual.sql.as_bytes());
        assert_eq!(
            actual_sha, *expected_sha,
            "[ARCH-MIGRATION-IMMUTABLE] released PostgreSQL migration `migrations/postgres/{version}.sql` was modified! Migrations are append-only; revert it and add a new numbered migration instead."
        );
    }

    // 4. Every new migration after the PostgreSQL baseline (`0018` / `0001_baseline`)
    // must appear with the exact same version name on both sides.
    let sqlite_post_baseline: Vec<&str> = MIGRATIONS
        .iter()
        .skip(RELEASED_SQLITE_MIGRATIONS.len())
        .map(|m| m.version)
        .collect();
    let pg_post_baseline: Vec<&str> = PG_MIGRATIONS
        .iter()
        .skip(RELEASED_PG_MIGRATIONS.len())
        .map(|m| m.version)
        .collect();
    assert_eq!(
        sqlite_post_baseline, pg_post_baseline,
        "[ARCH-MIGRATION-PARITY] every schema change after 0018 needs matching SQLite and PostgreSQL migrations with the same version name"
    );
}
