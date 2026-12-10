//! Zero-dependency golden/snapshot helper (docs/RELIABILITY.md, Layer 3).
//!
//! Run with `URLET_UPDATE_GOLDEN=1` to refresh committed fixtures under
//! `tests/fixtures/golden/`.

use std::fs;
use std::path::PathBuf;

/// Compare `actual` against `tests/fixtures/golden/<name>`, normalizing CRLF to
/// LF for cross-platform stability.
pub fn assert_golden(name: &str, actual: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/golden")
        .join(name);
    let normalized = actual.replace("\r\n", "\n");

    if std::env::var("URLET_UPDATE_GOLDEN").as_deref() == Ok("1") {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create golden dir");
        }
        fs::write(&path, &normalized).expect("write golden file");
        return;
    }

    let expected = fs::read_to_string(&path)
        .unwrap_or_else(|err| {
            panic!(
                "missing golden fixture `{}` ({err}); run with URLET_UPDATE_GOLDEN=1 to generate",
                path.display()
            )
        })
        .replace("\r\n", "\n");

    if expected != normalized {
        let exp_lines: Vec<&str> = expected.lines().collect();
        let act_lines: Vec<&str> = normalized.lines().collect();
        let first_diff = exp_lines
            .iter()
            .zip(act_lines.iter())
            .position(|(a, b)| a != b)
            .unwrap_or_else(|| exp_lines.len().min(act_lines.len()));
        panic!(
            "golden mismatch for `{name}` (first diff at line {}):\n  expected: {:?}\n  actual:   {:?}\nRun `URLET_UPDATE_GOLDEN=1 cargo test --test golden` if this change is intentional.",
            first_diff + 1,
            exp_lines.get(first_diff),
            act_lines.get(first_diff),
        );
    }
}
