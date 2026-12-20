use super::super::*;
use crate::checks::testing::suite_a::{lines, parse};

const SLEEP_GUARDS: &str = concat!(
    "#[test]\n",
    "fn sleeps_and_polling() {\n",
    "    std::thread::sleep(Duration::ZERO);\n",
    "    std::thread::sleep(std::time::Duration::from_millis(0));\n",
    "    tokio::time::sleep(Duration::new(0, 0)).await;\n",
    "    for _ in 0..10 { thread::sleep(Duration::from_millis(5)); }\n",
    "    while Instant::now() < deadline { thread::sleep(Duration::from_millis(5)); }\n",
    "    loop { if start.elapsed() > timeout { break; } thread::sleep(Duration::from_millis(5)); }\n",
    "    thread::sleep(Duration::from_millis(50));\n",
    "    for _ in 0.. { thread::sleep(Duration::from_millis(5)); }\n",
    "    while !ready { thread::sleep(Duration::from_millis(5)); }\n",
    "    loop { thread::sleep(Duration::from_millis(5)); }\n",
    "}\n",
    "#[quickcheck]\n",
    "fn quickcheck_sleep() { thread::sleep(Duration::from_millis(10)); }\n",
);

const GUARD_ORDERING_AND_DEDUP: &str = concat!(
    "#[test]\n",
    "#[serial_test::file_serial]\n",
    "fn file_serialized() { unsafe { std::env::set_var(\"K\", \"1\"); } }\n",
    "#[test]\n",
    "fn prior_rwlock_write() {\n",
    "    let _g = ENV_LOCK.write().unwrap();\n",
    "    unsafe { std::env::set_var(\"K\", \"2\"); }\n",
    "}\n",
    "#[test]\n",
    "fn later_lock_does_not_guard_prior_write() {\n",
    "    unsafe { std::env::set_var(\"A\", \"1\"); }\n",
    "    unsafe { std::env::remove_var(\"A\"); }\n",
    "    let _g = ENV_LOCK.lock().unwrap();\n",
    "}\n",
    "#[test]\n",
    "fn one_arg_file_write_is_not_a_lock() {\n",
    "    file.write(buf).unwrap();\n",
    "    unsafe { env::set_var(\"B\", \"1\"); }\n",
    "}\n",
);

fn rust(path: &str, source: &str) -> Vec<Finding> {
    check_nondeterministic_tests(&parse(path, Language::Rust, source))
}

#[test]
fn exempts_zero_duration_yields_and_bounded_polling_loops() {
    assert_eq!(lines(&rust("src/lib.rs", SLEEP_GUARDS)), [9, 10, 11, 12, 15]);
}

#[test]
fn handles_file_serial_prior_write_guard_later_lock_and_dedup() {
    assert_eq!(lines(&rust("src/lib.rs", GUARD_ORDERING_AND_DEDUP)), [11, 18]);
}

#[test]
fn exempts_only_provable_single_sync_integration_test_targets() {
    let single_sync = "#[test]\nfn only() { unsafe { std::env::set_var(\"K\", \"1\"); } }\n";
    let two_tests = concat!(
        "#[test]\nfn a() { unsafe { std::env::set_var(\"K\", \"1\"); } }\n",
        "#[test]\nfn b() {}\n",
    );
    let single_async = "#[tokio::test]\nasync fn only() { unsafe { std::env::set_var(\"K\", \"1\"); } }\n";
    assert!(rust("tests/single_env.rs", single_sync).is_empty());
    assert_eq!(lines(&rust("src/lib.rs", single_sync)), [2]);
    assert_eq!(lines(&rust("src/foo/tests/single.rs", single_sync)), [2]);
    assert_eq!(lines(&rust("crates/a/src/tests/single.rs", single_sync)), [2]);
    assert_eq!(lines(&rust("tests/common/env.rs", single_sync)), [2]);
    assert_eq!(lines(&rust("tests/two_env.rs", two_tests)), [2]);
    assert_eq!(lines(&rust("tests/async_env.rs", single_async)), [2]);
}
