use super::*;
use crate::checks::testing::suite_a::{lines, parse};
mod rust_cases;
mod script;
const SOURCE: &str = "import random\nimport time\n\n\ndef test_welcome_email_is_sent(smtp_server):\n    register_user(email=\"marc@example.com\")\n    time.sleep(2)\n    assert random.choice([\"marc\", \"lea\"]) in smtp_server.recipients\n    time.sleep(0)\n\n\ndef test_welcome_email_is_retried(smtp_server):\n    \
for _ in range(3):\n        time.sleep(0.1)\n\n\ndef wait_until_sent(smtp_server, timeout):\n    deadline = time.time() + timeout\n    while not smtp_server.sent and time.time() < deadline:\n        time.sleep(0.05)\n\n\ndef slow_send(message):\n    time.sleep(0.1)\n";
const RUST_GLOBAL_STATE_FIXTURE: &str = concat!(
    "fn production() {\n",
    "    unsafe { std::env::set_var(\"PROD\", \"1\"); }\n",
    "    std::env::set_current_dir(\"/tmp\").unwrap();\n",
    "}\n",
    "#[test]\n",
    "fn mutates_env_and_cwd() {\n",
    "    unsafe { std::env::set_var(\"KEY\", \"1\"); }\n",
    "    unsafe { env::remove_var(\"KEY\"); }\n",
    "    std::env::set_current_dir(\"/tmp\").unwrap();\n",
    "    let _ = std::env::var(\"KEY\");\n",
    "}\n",
    "#[test]\n",
    "#[serial_test::serial]\n",
    "fn serialized_attribute() {\n",
    "    unsafe { std::env::set_var(\"KEY\", \"2\"); }\n",
    "}\n",
    "#[cfg(test)]\n",
    "mod tests {\n",
    "    fn with_cwd() {\n",
    "        let _guard = LOCK.lock().unwrap();\n",
    "        env::set_current_dir(\"/tmp\").unwrap();\n",
    "    }\n",
    "    struct Restore(std::path::PathBuf);\n",
    "    impl Drop for Restore {\n",
    "        fn drop(&mut self) {\n",
    "            let _ = std::env::set_current_dir(&self.0);\n",
    "        }\n",
    "    }\n",
    "    fn unguarded_helper() {\n",
    "        unsafe { env::set_var(\"A\", \"B\"); }\n",
    "    }\n",
    "}\n",
);
fn python(path: &str, source: &str) -> Vec<Finding> {
    check_nondeterministic_tests(&parse(path, Language::Python, source))
}
fn script(path: &str, source: &str) -> Vec<Finding> {
    check_nondeterministic_tests(&parse(path, Language::TypeScript, source))
}
fn rust(path: &str, source: &str) -> Vec<Finding> {
    check_nondeterministic_tests(&parse(path, Language::Rust, source))
}
#[test]
fn reports_unbounded_sleeps_and_random_reads() {
    let found = python("tests/test_welcome.py", SOURCE);
    assert_eq!(lines(&found), [7, 8]);
    assert_eq!(
        found[0].message,
        "test reads the outside world through 'time.sleep()'; wait on an explicit signal from a fake, or poll for the condition with a deadline, instead of guessing a delay"
    );
}
#[test]
fn files_without_tests_are_exempt_unless_they_are_conftest() {
    let load_script = "import random\n\n\ndef send_requests():\n    return random.random()\n";
    assert!(python("benchmark/load_test.py", load_script).is_empty());
    assert_eq!(lines(&python("tests/conftest.py", SOURCE)), [7, 8]);
}
#[test]
fn implicit_modules_are_resolved_unless_shadowed() {
    let unimported = "def test_welcome_email_is_sent(smtp_server):\n    time.sleep(2)\n\n\ndef test_timer_is_a_parameter(time):\n    time.sleep(2)\n";
    assert!(python("tests/test_welcome.py", unimported).is_empty());
    let mixed = "def test_welcome_email_is_sent(time):\n    time.sleep(2)\n    assert random.choice([\"marc\", \"lea\"]) == \"marc\"\n\n\ndef test_shipping_method_is_random():\n    assert random.choice([\"standard\", \"express\"]) in {\"standard\", \"express\"}\n";
    assert_eq!(lines(&python("tests/test_mixed.py", mixed)), [3, 7]);
    let unshadowed = "def test_retry_backs_off():\n    time.sleep(2)\n";
    assert_eq!(lines(&python("tests/test_retry.py", unshadowed)), [2]);
}
#[test]
fn seeds_and_patched_sleeps_are_exempt() {
    let seeded = "import random\n\nrandom.seed(7)\n\n\ndef test_shuffled_invoices_are_sorted():\n    assert sort_invoices(random.sample(INVOICES, 3)) == sorted(INVOICES)\n";
    let patched = "import time\n\n\ndef test_retry_backs_off(monkeypatch):\n    monkeypatch.setattr(time, \"sleep\", lambda seconds: None)\n    time.sleep(5)\n";
    assert!(python("tests/test_seeded.py", seeded).is_empty());
    assert!(python("tests/test_patched.py", patched).is_empty());
    assert!(python("app/welcome.py", SOURCE).is_empty());
}
#[test]
fn wall_clock_reads_need_freezing_or_patching() {
    let unfrozen = "import datetime as dt\nimport time\nfrom datetime import date, datetime\ndef test_clock() -> None:\n    assert datetime.now() and datetime.today() and date.today() and dt.datetime.now()\n    assert time.monotonic() >= 0 and time.perf_counter() >= 0\n";
    let frozen = "from datetime import datetime\nfrom freezegun import freeze_time\n@freeze_time('2025-01-01')\ndef test_ok() -> None:\n    assert datetime.now().year == 2025\n";
    let patched = "from datetime import date\nfrom unittest.mock import patch\ndef test_ok() -> None:\n    with patch('app.date'):\n        assert date.today()\n";
    assert_eq!(lines(&python("tests/test_clk.py", unfrozen)), [5, 5, 5, 5]);
    assert!(python("tests/test_frz.py", frozen).is_empty());
    assert!(python("tests/test_pat.py", patched).is_empty());
}
#[test]
fn reports_rust_sleeps_in_all_test_contexts() {
    let source = "fn production() { std::thread::sleep(delay); }\n#[test]\nfn direct() { thread::sleep(delay); }\n#[cfg(test)]\nmod tests {\n    fn helper() {\n        \
std::thread::sleep(delay);\n        thread::sleep(delay);\n        tokio::time::sleep(delay).await;\n        async_std::task::sleep(delay).await;\n    }\n}\n";
    let found = rust("src/lib.rs", source);
    assert_eq!(lines(&found), [3, 7, 8, 9, 10]);
    assert!(found.iter().all(|finding| finding.severity == Severity::Warning));
}
#[test]
fn rust_standalone_test_files_include_helpers() {
    let source = "fn helper() {\n    thread::sleep(delay);\n}\n";
    assert_eq!(lines(&rust("tests/sleep.rs", source)), [2]);
    assert_eq!(lines(&rust("src/sleep_test.rs", source)), [2]);
    assert!(rust("src/sleep.rs", source).is_empty());
}
#[test]
fn reports_unguarded_rust_global_state_writes_and_exempts_serialized_restores() {
    let found = rust("src/lib.rs", RUST_GLOBAL_STATE_FIXTURE);
    assert_eq!(lines(&found), [7, 9, 30]);
    assert!(found.iter().all(|finding| finding.severity == Severity::Warning));
    assert!(found[0].message.contains("process-global state"));
}
