#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(raw) = std::str::from_utf8(data) {
        if let Ok(normalized) = urlet::services::guest_allowlist::normalize(raw) {
            assert_eq!(
                urlet::services::guest_allowlist::normalize(&normalized).expect("idempotent"),
                normalized
            );
        }
        if let Ok(validated) = urlet::services::target::validate(raw) {
            assert!(!urlet::services::guest_allowlist::allows("", &validated));
            let _ = urlet::services::guest_allowlist::allows(
                urlet::services::guest_allowlist::DEFAULT_RULES,
                &validated,
            );
        }
    }
});
