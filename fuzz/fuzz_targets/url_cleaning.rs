#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(raw) = std::str::from_utf8(data) {
        let _ = urlet::services::url_cleaning::parse_rules(raw);
        if let Ok(validated) = urlet::services::target::validate(raw) {
            let cleaned = urlet::services::url_cleaning::clean(&validated, &[]);
            assert_eq!(
                urlet::services::url_cleaning::clean(&cleaned, &[]),
                cleaned
            );
        }
    }
});
