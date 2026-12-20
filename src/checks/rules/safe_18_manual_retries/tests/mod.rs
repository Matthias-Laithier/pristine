use super::check_manual_retries;
use crate::checks::boundaries::execution_a::common;
use crate::reports::findings::Severity;

const RETRY_TS: &str = include_str!("../fixtures/flags_typescript_manual_retry_loops_source.txt");
const RETRY_OF: &str = include_str!("../fixtures/catches_for_of_retries_and_ignores_nested_callbacks_source.txt");
const RETRY_NESTED: &str = include_str!("../fixtures/python_retries_stop_at_nested_function_boundaries_source.txt");

#[test]
fn manual_retries_flag_python_and_script_loops() {
    let source = "import time\ndef fetch_with_retry(action) -> object:\n    for attempt in range(3):\n        try:\n            return action()\n        except RuntimeError:\n            time.sleep(attempt + 1)\n    raise RuntimeError('failed')\n";
    let found = common::run_python(check_manual_retries, "retry.py", source);
    common::assert_lines(&found, [3], Severity::Error);
    assert!(found[0].message.contains("tenacity"));
    for (stem, source) in [("retry", RETRY_TS), ("retry_of", RETRY_OF)] {
        common::assert_lines(
            &common::run_script(check_manual_retries, stem, "ts", source),
            [2],
            Severity::Error,
        );
    }
}

#[test]
fn manual_retries_allow_polling_nested_functions_and_tests() {
    let poll = "import time\ndef poll_until_ready(check) -> bool:\n    for _ in range(3):\n        if check():\n            return True\n        time.sleep(1)\n    return False\n";
    let worker = "import asyncio\nasync def worker_loop(shutdown, process_job, log_error) -> None:\n    while not shutdown.is_set():\n        try:\n            await process_job()\n        except RuntimeError as error:\n            log_error(error)\n        await asyncio.sleep(5)\n";
    for (path, source) in [("poll.py", poll), ("worker.py", worker), ("nested.py", RETRY_NESTED)] {
        assert!(
            common::run_python(check_manual_retries, path, source).is_empty(),
            "{path}"
        );
    }
    let test = "import time\ndef test_retry() -> object:\n    for attempt in range(3):\n        try:\n            return action()\n        except RuntimeError:\n            time.sleep(attempt)\n";
    assert!(common::run_python(check_manual_retries, "tests/test_retry.py", test).is_empty());
}
