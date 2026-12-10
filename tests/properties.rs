//! Property-based security and parsing tests across the seven high-risk pure
//! boundaries (docs/RELIABILITY.md, Layer 3).
//!
//! Runs with fast defaults on pull requests; override with `PROPTEST_CASES=2000`
//! in nightly or deep verification runs.

use jiff::{tz::TimeZone, Timestamp};
use proptest::prelude::*;

use urlet::model::{ValidSlug, ValidatedTargetUrl};
use urlet::services::{
    custom_theme, export, guest_allowlist, public_quota::PublicRatePeriod, slug, target,
    url_cleaning, url_preview,
};

// -----------------------------------------------------------------------------
// 1. target::validate (ValidatedTargetUrl)
// -----------------------------------------------------------------------------

proptest! {
    #[test]
    fn target_validate_never_panics_and_output_is_idempotent(raw in "\\PC{0,128}") {
        if let Ok(validated) = target::validate(&raw) {
            let s = validated.as_str();
            prop_assert!(s.starts_with("http://") || s.starts_with("https://"));
            prop_assert!(s.chars().count() <= target::MAX_LEN);
            prop_assert!(!s.contains('\\'));
            prop_assert!(!s.chars().any(char::is_control));
            // Canonical output must always re-validate idempotently.
            prop_assert_eq!(target::validate(s).expect("idempotent"), validated);
        }
    }

    #[test]
    fn target_validate_host_agrees_with_browser_url_parser(
        scheme in prop_oneof![Just("http"), Just("https"), Just("HTTP"), Just("HTTPS")],
        label1 in "[a-zA-Z0-9]{1,10}",
        label2 in "[a-zA-Z]{2,6}",
        path in "[a-zA-Z0-9/_-]{0,20}",
        query in "[a-zA-Z0-9=&_-]{0,20}",
    ) {
        let raw = format!("{scheme}://{label1}.{label2}/{path}?{query}");
        let validated = target::validate(&raw).expect("valid synthetic http(s) URL");
        let parsed = url::Url::parse(validated.as_str()).expect("url crate parses");
        let host = validated.host();
        prop_assert_eq!(host.as_deref(), parsed.host_str());
    }
}

// -----------------------------------------------------------------------------
// 2. url_cleaning::clean
// -----------------------------------------------------------------------------

proptest! {
    #[test]
    fn url_cleaning_is_idempotent_and_preserves_untouched_params_and_fragment(
        host in prop_oneof![
            Just("www.youtube.com"),
            Just("youtu.be"),
            Just("x.com"),
            Just("example.org"),
        ],
        keep_key in "[a-z]{3,8}".prop_filter("non-tracking key", |k| {
            !matches!(k.as_str(), "si" | "utm" | "ref" | "feature" | "fbclid" | "igsh" | "s" | "t")
                && !k.starts_with("utm_")
                && !k.starts_with("ref_")
        }),
        keep_val in "[a-zA-Z0-9._~-]{1,12}",
        track_val in "[a-zA-Z0-9]{1,8}",
        frag in "[a-zA-Z0-9_-]{0,10}",
    ) {
        let raw = format!("https://{host}/watch?{keep_key}={keep_val}&utm_source={track_val}&si={track_val}#{frag}");
        let validated = ValidatedTargetUrl::parse(&raw).expect("valid");
        let cleaned = url_cleaning::clean(&validated, &[]);
        // Idempotent: cleaning twice changes nothing.
        prop_assert_eq!(url_cleaning::clean(&cleaned, &[]), cleaned.clone());
        // Non-tracking parameter and fragment stay byte-for-byte intact.
        let expected_pair = format!("{keep_key}={keep_val}");
        let expected_frag = format!("#{frag}");
        prop_assert!(cleaned.as_str().contains(&expected_pair));
        prop_assert!(cleaned.as_str().ends_with(&expected_frag));
        // Result stays a valid target URL.
        prop_assert!(ValidatedTargetUrl::parse(cleaned.as_str()).is_ok());
    }
}

// -----------------------------------------------------------------------------
// 3. guest_allowlist
// -----------------------------------------------------------------------------

proptest! {
    #[test]
    fn guest_allowlist_empty_denies_all_and_wildcards_never_match_root_or_suffix_spoofs(
        sub in "[a-z]{1,8}",
        root in "[a-z]{2,8}",
        tld in "[a-z]{2,4}",
        spoof in "[a-z]{1,6}",
    ) {
        let domain = format!("{root}.{tld}");
        let wildcard = format!("*.{domain}");

        let sub_url = ValidatedTargetUrl::parse(&format!("https://{sub}.{domain}/ok")).expect("valid");
        let root_url = ValidatedTargetUrl::parse(&format!("https://{domain}/ok")).expect("valid");
        let spoof_url = ValidatedTargetUrl::parse(&format!("https://{spoof}{domain}/ok")).expect("valid");
        let suffix_spoof = ValidatedTargetUrl::parse(&format!("https://{sub}.{domain}.evil.test/ok")).expect("valid");

        // Empty list denies everything.
        prop_assert!(!guest_allowlist::allows("", &sub_url));
        // Wildcard allows subdomains, refuses root and suffix spoofs.
        prop_assert!(guest_allowlist::allows(&wildcard, &sub_url));
        prop_assert!(!guest_allowlist::allows(&wildcard, &root_url));
        prop_assert!(!guest_allowlist::allows(&wildcard, &spoof_url));
        prop_assert!(!guest_allowlist::allows(&wildcard, &suffix_spoof));

        // normalize is idempotent on valid rules.
        let normalized = guest_allowlist::normalize(&format!("  {wildcard} \n{domain}\n{wildcard}  ")).expect("valid");
        prop_assert_eq!(guest_allowlist::normalize(&normalized).expect("idempotent"), normalized);
    }

    #[test]
    fn guest_allowlist_scoped_paths_reject_encoded_separators_and_prefix_escapes(
        bad_encoded in prop_oneof![
            Just("%2f"),
            Just("%2F"),
            Just("%5c"),
            Just("%5C"),
            Just("%25"),
            Just("//"),
        ],
        tail in "[a-z]{1,6}",
        outside in "[a-z]{1,6}".prop_filter("escapes /docs prefix", |seg| seg != "docs"),
    ) {
        // Encoded separators and double slashes are always rejected inside scoped paths.
        let encoded_target =
            ValidatedTargetUrl::parse(&format!("https://example.com/docs/{bad_encoded}/{tail}"))
                .expect("valid http url");
        prop_assert!(!guest_allowlist::allows("example.com/docs", &encoded_target));

        // Dot-segment traversal that normalizes outside `/docs` is always rejected.
        let escape_target =
            ValidatedTargetUrl::parse(&format!("https://example.com/docs/../{outside}"))
                .expect("valid http url");
        prop_assert!(!guest_allowlist::allows("example.com/docs", &escape_target));

        // Safe dot-segment normalization that stays inside `/docs` remains allowed.
        let safe_normalized = ValidatedTargetUrl::parse("https://example.com/docs/../docs")
            .expect("valid http url");
        prop_assert!(guest_allowlist::allows("example.com/docs", &safe_normalized));
    }
}

// -----------------------------------------------------------------------------
// 4. public_quota::PublicRatePeriod::window across DST zones
// -----------------------------------------------------------------------------

const TEST_ZONES: &[&str] = &[
    "UTC",
    "Asia/Taipei",
    "America/New_York",
    "America/Havana",
    "Europe/London",
    "Australia/Lord_Howe",
];

const ALL_PERIODS: &[PublicRatePeriod] = &[
    PublicRatePeriod::Minute,
    PublicRatePeriod::Hour,
    PublicRatePeriod::Day,
    PublicRatePeriod::Week,
    PublicRatePeriod::Month,
];

proptest! {
    #[test]
    fn public_quota_windows_partition_time_continuously_across_dst(
        // Span 2020-01-01 to 2035-01-01 (covers spring-forward and fall-back transitions).
        secs in 1_577_836_800i64..2_051_222_400i64,
        zone_idx in 0..TEST_ZONES.len(),
        period_idx in 0..ALL_PERIODS.len(),
    ) {
        let zone = TimeZone::get(TEST_ZONES[zone_idx]).expect("IANA zone");
        let period = ALL_PERIODS[period_idx];
        let now = Timestamp::from_second(secs).expect("timestamp");

        let w = period.window(now, &zone).expect("window");
        prop_assert!(w.start < w.end, "non-empty window: {w:?}");
        prop_assert!(
            w.start <= secs && secs < w.end,
            "instant {secs} must fall inside [{}, {}) for {:?} in {}",
            w.start,
            w.end,
            period,
            TEST_ZONES[zone_idx]
        );

        // Adjacent window starting at `w.end` must begin right at `w.end` (no gap or overlap).
        let next_instant = Timestamp::from_second(w.end).expect("next timestamp");
        let next_w = period.window(next_instant, &zone).expect("next window");
        prop_assert_eq!(next_w.start, w.end);
    }
}

// -----------------------------------------------------------------------------
// 5. slug::validate & slug::generate
// -----------------------------------------------------------------------------

proptest! {
    #[test]
    fn slug_generation_always_valid_and_reserved_always_rejected(
        len in 1usize..=64usize,
        reserved_idx in 0..slug::RESERVED.len(),
        flip_mask in any::<u32>(),
        pad_left in 0usize..4usize,
        pad_right in 0usize..4usize,
    ) {
        let generated = slug::generate(len);
        prop_assert_eq!(generated.len(), len);
        prop_assert!(ValidSlug::parse(generated.as_str()).is_ok());

        // Case-mutated reserved path with surrounding whitespace is always rejected.
        let base = slug::RESERVED[reserved_idx];
        let mutated: String = base
            .chars()
            .enumerate()
            .map(|(i, c)| {
                if ((flip_mask >> (i % 32)) & 1) == 1 {
                    c.to_ascii_uppercase()
                } else {
                    c.to_ascii_lowercase()
                }
            })
            .collect();
        let padded = format!("{}{mutated}{}", " ".repeat(pad_left), " ".repeat(pad_right));
        prop_assert!(slug::validate(&padded).is_err(), "reserved `{padded}` must fail");
    }
}

// -----------------------------------------------------------------------------
// 6. custom_theme::validate_css
// -----------------------------------------------------------------------------

proptest! {
    #[test]
    fn custom_theme_css_rejects_external_constructs_and_never_panics(
        raw in proptest::collection::vec(any::<u8>(), 0..256),
        host in "[a-z]{3,10}\\.[a-z]{2,4}",
        construct in prop_oneof![
            Just("url"),
            Just("URL"),
            Just("u\\72l"),
            Just("@import"),
            Just("@IMPORT"),
            Just("expression"),
            Just("EXPRESSION"),
        ],
    ) {
        // Arbitrary bytes never panic.
        let _ = custom_theme::validate_css(&raw);

        // Dangerous or external-resource CSS constructs are always rejected.
        let css = if construct.starts_with('@') {
            format!("{construct} \"https://{host}/x.css\"; body {{ color: red; }}")
        } else {
            format!("body {{ background: {construct}(https://{host}/a.png); }}")
        };
        prop_assert!(
            custom_theme::validate_css(css.as_bytes()).is_err(),
            "CSS `{css}` must be rejected"
        );
    }
}

// -----------------------------------------------------------------------------
// 7. export CSV formula neutralization & url_preview bounded image parsing
// -----------------------------------------------------------------------------

proptest! {
    #[test]
    fn csv_formula_neutralization_blocks_all_spreadsheet_triggers(
        prefix in prop_oneof![
            Just("="),
            Just("+"),
            Just("-"),
            Just("@"),
            Just("\t"),
            Just("\r"),
            Just("  ="),
            Just("  +"),
            Just("  -"),
            Just("  @"),
        ],
        rest in "\\PC{0,32}",
    ) {
        let cell = format!("{prefix}{rest}");
        let safe = export::neutralize_formula(&cell);
        prop_assert!(safe.starts_with('\''), "expected quote prefix for {cell:?}, got {safe:?}");

        let mut buf = Vec::new();
        export::write_csv_field(&mut buf, &cell, true);
        let encoded = String::from_utf8(buf).expect("valid utf-8");
        let unquoted = encoded.strip_prefix('"').unwrap_or(&encoded);
        prop_assert!(
            unquoted.starts_with('\''),
            "encoded CSV field `{encoded}` did not neutralize `{cell:?}`"
        );
    }
}

#[tokio::test]
async fn url_preview_upload_never_panics_on_corrupt_image_headers() {
    // Exercise WebP, GIF, PNG and JPEG magic prefixes paired with truncated/malformed tails.
    let cases: Vec<Vec<u8>> = vec![
        vec![],
        b"RIFF\x10\x00\x00\x00WEBPVP8X\x00\x00\x00\x00".to_vec(),
        b"RIFF\xff\xff\xff\xffWEBPVP8 \xff\xff\xff\xff".to_vec(),
        b"GIF89a\x01\x00\x01\x00\x80\x00\x00\xff\xff\xff\x00\x00\x00".to_vec(),
        b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\xff\xff\xff\xff".to_vec(),
        b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00".to_vec(),
        vec![0x00; 64],
        vec![0xFF; 64],
    ];
    for bytes in cases {
        assert!(url_preview::upload(bytes).await.is_err());
    }
}
