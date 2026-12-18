use std::path::Path;

use crate::checks::core::values::naive_datetimes::run;
use crate::files::classification::roles::is_test_path;
use crate::reports::findings::Severity;
use crate::syntax::{Language, ParsedFile};

const NAIVE_CALLS: &str = r#"fn clock(date: NaiveDate, time: NaiveTime) {
    let local = chrono::Local::now();
    let local = Local::now();
    let naive = Utc::now().naive_utc();
    let naive = Utc::now().naive_local();
    let naive = NaiveDateTime::new(date, time);
    let naive = chrono::NaiveDateTime::new(date, time);
    let naive = DateTime::from_timestamp(0, 0).naive_utc();
    let naive = time::PrimitiveDateTime::new(date, time);
    let naive = PrimitiveDateTime::new(date, time);
    let naive = Local::now().naive_local();
}"#;
const AWARE_CALLS: &str = r#"fn clock(date: NaiveDate, time: NaiveTime) {
    let aware = Utc::now();
    let aware = OffsetDateTime::now_utc();
    let aware = DateTime::from_timestamp(0, 0);
    let date = NaiveDate::from_ymd_opt(2024, 1, 1);
    let aware = my::Local::now();
    let naive = from_settings(date, time);
}"#;
const TEST_SCOPES: &str = r#"#[cfg(test)]
mod tests { fn f() { let _ = Local::now(); } }
#[test]
fn test_f() { let _ = Utc::now().naive_utc(); }
mod tests { fn f() { let _ = NaiveDateTime::new(date, time); } }
fn production() {
    let _ = Local::now();
}"#;

fn parsed(path: &str, source: &str) -> ParsedFile {
    ParsedFile::parse(
        path.to_string(),
        Language::Rust,
        source.to_string(),
        is_test_path(Path::new(path)),
    )
    .expect("Rust source parses")
}

fn lines(path: &str, source: &str) -> Vec<usize> {
    run(&parsed(path, source))
        .into_iter()
        .map(|finding| finding.line)
        .collect()
}

#[test]
fn rust_naive_and_host_local_calls() {
    assert_eq!(lines("src/clock.rs", NAIVE_CALLS), [2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
}

#[test]
fn rust_aware_and_date_only_calls_are_allowed() {
    assert!(lines("src/clock.rs", AWARE_CALLS).is_empty());
}

#[test]
fn rust_test_files_and_scopes_are_exempt() {
    assert!(lines("tests/clock.rs", NAIVE_CALLS).is_empty());
    assert!(lines("src/clock_test.rs", NAIVE_CALLS).is_empty());
    assert_eq!(lines("src/clock.rs", TEST_SCOPES), [7]);
}

#[test]
fn rust_messages_match_the_existing_style() {
    let findings = run(&parsed("src/clock.rs", NAIVE_CALLS));
    assert!(findings.iter().all(|finding| finding.severity == Severity::Error));
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("creates a naive datetime for an instant"))
    );
    assert!(
        findings
            .iter()
            .any(|finding| finding.message.ends_with("use Utc::now()"))
    );
    assert!(
        findings
            .iter()
            .any(|finding| finding.message.ends_with("use OffsetDateTime::now_utc()"))
    );
}

#[test]
fn rust_prefilter_skips_unrelated_source() {
    assert!(lines("src/clock.rs", "fn f() { let _ = Utc::now(); }").is_empty());
}

#[test]
fn rust_self_scan_is_clean() {
    for source in [include_str!("../naive_datetimes.rs"), include_str!("rust.rs")] {
        assert!(lines("rust/src/checks/core/values/naive_datetimes.rs", source).is_empty());
    }
}

#[test]
fn rust_timezone_attachment_chains_are_exempt() {
    let source = concat!(
        "fn parse(d: Date, t: Time) {\n",
        "    let _ = PrimitiveDateTime::new(d, t).assume_utc();\n",
        "    let _ = chrono::Local::now().fixed_offset();\n",
        "}\n",
    );
    assert!(lines("src/time.rs", source).is_empty());
}
