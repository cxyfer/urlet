#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(raw) = std::str::from_utf8(data) {
        if let Ok(validated) = urlet::services::target::validate(raw) {
            let canonical = validated.as_str();
            assert!(canonical.starts_with("http://") || canonical.starts_with("https://"));
            assert!(!canonical.contains('\\'));
            assert_eq!(
                urlet::services::target::validate(canonical).expect("idempotent"),
                validated
            );
        }
    }
});
