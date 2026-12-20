mod backpressure;

use crate::checks::boundaries::backend::test_support::{NON_LIBRARY_PATHS_EXEMPT, Severity, lines, run_at};
use crate::checks::rules::safe_29_cache_and_queues::caches::check_cache_and_queues as run;
use crate::reports::findings::Finding;
use crate::syntax::Language;

const UNBOUNDED_CHANNELS: &str = r#"fn channels() {
    let _ = tokio::sync::mpsc::unbounded_channel();
    let _ = mpsc::unbounded_channel();
    let _ = crossbeam::channel::unbounded();
    let _ = crossbeam_channel::unbounded();
    let _ = flume::unbounded();
    let _ = futures::channel::mpsc::unbounded();
    let _ = futures_channel::mpsc::unbounded();
    let _ = async_channel::unbounded();
}
"#;

const BOUNDED_CHANNELS: &str = r#"fn channels() {
    let _ = tokio::sync::mpsc::channel(64);
    let _ = crossbeam::channel::bounded(16);
    let _ = crossbeam_channel::bounded(16);
    let _ = flume::bounded(16);
    let _ = futures::channel::mpsc::channel(16);
    let _ = async_channel::bounded(8);
    let _ = std::sync::mpsc::channel();
}
"#;

const CACHED_ATTRIBUTES: &str = r#"#[cached]
fn unbounded() {}
#[cached::proc_macro::cached]
fn qualified() {}
#[cached(name = "users")]
fn named() {}
#[cached()]
fn empty() {}
#[cached(size = 128)]
fn sized() {}
#[cached(time = 60)]
fn expiring() {}
#[cached(size = 128, time = 60)]
fn bounded() {}
"#;

const REDIS_SCANS: &str = r#"use redis::Commands;
fn scan(mut conn: redis::Connection) {
    let _ = redis::cmd("KEYS").query(&mut conn);
    let _ = redis::cmd("keys").query(&mut conn);
    let _ = redis::cmd("kEyS").query(&mut conn);
    let _ = conn.keys("*");
    let _ = redis::cmd("GET").query(&mut conn);
}
"#;

const NON_REDIS_KEYS: &str = r#"fn keys(map: &std::collections::HashMap<String, String>) {
    let _ = map.keys();
    let _ = map.keys("*");
}
"#;

const TEST_SCOPES: &str = r#"#[cfg(test)]
mod gated {
    fn helper() {
        let _ = flume::unbounded();
    }
    #[cached]
    fn cached() {}
}
#[test]
fn test_channels() {
    let _ = async_channel::unbounded();
}
mod tests {
    fn helper() {
        let _ = crossbeam::channel::unbounded();
    }
}
fn production() {
    let _ = flume::unbounded();
}
"#;

pub(super) fn rust(source: &str) -> Vec<Finding> {
    run_at(run, "src/lib.rs", source, Language::Rust)
}

fn rust_at(path: &str, source: &str) -> Vec<Finding> {
    run_at(run, path, source, Language::Rust)
}

pub(super) fn assert_errors(findings: &[Finding]) {
    assert!(findings.iter().all(|finding| finding.severity == Severity::Error));
}

#[test]
fn safe_29_rust_flags_all_unbounded_channel_families() {
    let findings = rust(UNBOUNDED_CHANNELS);
    assert_eq!(lines(&findings), [2, 3, 4, 5, 6, 7, 8, 9]);
    assert_errors(&findings);
    assert!(findings.iter().all(|finding| {
        finding.message == "unbounded channel without backpressure; use a bounded channel with an explicit capacity"
    }));
}

#[test]
fn safe_29_rust_allows_bounded_and_std_channels() {
    assert!(rust(BOUNDED_CHANNELS).is_empty());
    assert!(rust(NON_LIBRARY_PATHS_EXEMPT).is_empty());
}

#[test]
fn safe_29_rust_flags_only_unbounded_cached_attributes() {
    let findings = rust(CACHED_ATTRIBUTES);
    assert_eq!(lines(&findings), [1, 3, 5, 7]);
    assert_errors(&findings);
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("size") && finding.message.contains("time"))
    );
}

#[test]
fn safe_29_rust_flags_redis_keys_but_not_map_keys() {
    let findings = rust(REDIS_SCANS);
    assert_eq!(lines(&findings), [3, 4, 5, 6]);
    assert_errors(&findings);
    assert!(rust(NON_REDIS_KEYS).is_empty());
}

#[test]
fn safe_29_rust_exempts_test_scopes() {
    assert_eq!(lines(&rust(TEST_SCOPES)), [19]);
    let direct = "#[cfg(test)]\nfn helper() {\n    let _ = flume::unbounded();\n}\n";
    assert!(rust(direct).is_empty());
}

#[test]
fn safe_29_rust_exempts_cargo_targets_and_test_paths() {
    let paths = [
        "tests/channels.rs",
        "benches/channels.rs",
        "examples/channels.rs",
        "build.rs",
        "src/test_helpers/channels.rs",
        "src/testutil.rs",
        "src/test_util.rs",
        "src/test_utils.rs",
        "src/testing.rs",
    ];
    for path in paths {
        assert!(rust_at(path, UNBOUNDED_CHANNELS).is_empty(), "{path}");
    }
}
