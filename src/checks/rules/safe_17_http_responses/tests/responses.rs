use super::super::check_http_responses;
use crate::checks::boundaries::execution_a::common;
use crate::reports::findings::Severity::Error;

const FETCH: &str = include_str!("../fixtures/fetch.txt");
const HTTP_PYTHON: &str = include_str!("../fixtures/python.txt");
const ASYNC_PYTHON: &str = include_str!("../fixtures/async_python.txt");
const ASYNC_SCRIPT: &str = include_str!("../fixtures/async_script.txt");
const CLIENTS: &str = include_str!("../fixtures/clients.txt");
const EXEMPT_HTTP: &str = include_str!("../fixtures/exempt.txt");

#[test]
fn unchecked_http_responses_are_reported_without_duplicates() {
    let found = common::run_script(check_http_responses, "services/client", "ts", FETCH);
    common::assert_lines(&found, [3, 6], Error);
    assert_eq!(
        found[0].message,
        "reads 'res.json()' without checking 'res.ok' or 'res.status'; check 'response.ok' or 'response.status' before reading the response body"
    );
    common::assert_lines(
        &common::run_python(check_http_responses, "services/client.py", HTTP_PYTHON),
        [4, 6],
        Error,
    );
    let mut found = common::run_python(check_http_responses, "services/async_http.py", ASYNC_PYTHON);
    found.extend(common::run_script(
        check_http_responses,
        "services/query",
        "ts",
        ASYNC_SCRIPT,
    ));
    let mut lines = common::line_numbers(&found);
    lines.sort_unstable();
    assert_eq!(lines, [2, 5, 7, 9]);
    assert_eq!(found.len(), 4);
    assert_eq!(
        common::line_numbers(&common::run_python(check_http_responses, "services/aio.py", CLIENTS)),
        [7, 10, 13]
    );
    assert!(common::run_python(check_http_responses, "tests/test_client.py", EXEMPT_HTTP).is_empty());
}
