use super::super::check_manual_retries;
use crate::checks::boundaries::execution_a::common;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::Language;

const ASYNC_RETRY: &str = r#"async fn fetch(client: Client, url: &str) -> Result<Response, Error> {
    for attempt in 0..3 {
        match client.get(url).send().await {
            Ok(response) => return Ok(response),
            Err(error) => {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        }
    }
    Err(Error)
}
"#;
const SYNC_RETRY: &str = r#"fn fetch(client: Client) -> Result<Response, Error> {
    let mut attempt = 0;
    while attempt < 3 {
        if let Err(error) = client.send() {
            std::thread::sleep(Duration::from_millis(100));
            attempt += 1;
            continue;
        }
        return Ok(Response);
    }
    Err(Error)
}
"#;
const COUNTER_RETRY: &str = r#"fn fetch(result: Result<Response, Error>) -> Result<Response, Error> {
    loop {
        if result.is_err() {
            retry_count += 1;
            continue;
        }
        return Ok(Response);
    }
}
"#;
const ASYNC_STD_RETRY: &str = r#"async fn fetch(client: Client) -> Result<Response, Error> {
    for _ in 0..3 {
        match client.send().await {
            Ok(response) => return Ok(response),
            Err(_) => {
                async_std::task::sleep(Duration::from_millis(100)).await;
                continue;
            }
        }
    }
    Err(Error)
}
"#;
const PROCESS_POLLING: &str = r#"fn wait(child: &mut Child) -> Result<ExitStatus, Error> {
    for attempt in 0..3 {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {
                thread::sleep(Duration::from_millis(1));
                continue;
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(1));
                continue;
            }
        }
    }
    Err(Error)
}
"#;
const NORMAL_LOOP: &str = r#"fn wait_for_work(items: &[Item]) {
    for attempt in 0..3 {
        thread::sleep(Duration::from_millis(1));
        if items.is_empty() {
            continue;
        }
        return;
    }
}
"#;
const ERROR_WITHOUT_CONTINUE: &str = r#"fn retry_errors(results: Vec<Result<Response, Error>>) {
    for result in results {
        if result.is_err() {
            log(result);
        }
    }
}
"#;
const SLEEP_WITHOUT_CONTINUE: &str = r#"fn retry_once(result: Result<Response, Error>) {
    loop {
        if result.is_err() {
            thread::sleep(Duration::from_millis(100));
        }
        break;
    }
}
"#;
const NESTED_SCOPES: &str = r#"fn register(result: Result<Response, Error>, callback: impl Fn()) {
    loop {
        if result.is_err() {
            register(result, || thread::sleep(Duration::from_millis(1)));
            continue;
        }
        break;
    }
}
"#;
const NO_HINTS: &str = r#"fn drain(results: &mut Iterator<Item = Result<Response, Error>>) -> Response {
    loop {
        match results.next() {
            Some(Ok(response)) => return response,
            Some(Err(_)) => continue,
            None => panic!("empty"),
        }
    }
}
"#;
const PROCESS_SOURCE: &str = include_str!("../../../../files/git/process.rs");
const CAPTURE_SOURCE: &str = include_str!("../../../../services/native_tools/capture.rs");

fn run(path: &str, source: &str) -> Vec<Finding> {
    let parsed = common::parse(path, Language::Rust, source);
    check_manual_retries(&parsed)
}

#[test]
fn flags_supported_retry_loops() {
    for (source, line) in [
        (ASYNC_RETRY, 2),
        (SYNC_RETRY, 3),
        (COUNTER_RETRY, 2),
        (ASYNC_STD_RETRY, 2),
    ] {
        let found = run("src/client.rs", source);
        common::assert_lines(&found, [line], Severity::Error);
        assert!(found[0].message.contains("bounded retry utility"));
    }
}

#[test]
fn allows_error_handling_without_retry() {
    for source in [
        NORMAL_LOOP,
        ERROR_WITHOUT_CONTINUE,
        SLEEP_WITHOUT_CONTINUE,
        NESTED_SCOPES,
        NO_HINTS,
    ] {
        assert!(run("src/client.rs", source).is_empty());
    }
}

#[test]
fn allows_process_polling_and_repository_pollers() {
    for (path, source) in [
        ("src/poller.rs", PROCESS_POLLING),
        ("src/files/git/process.rs", PROCESS_SOURCE),
        ("src/services/native_tools/capture.rs", CAPTURE_SOURCE),
    ] {
        assert!(run(path, source).is_empty(), "{path}");
    }
}

#[test]
fn allows_test_files_attributes_and_tests_modules() {
    assert!(run("tests/retry.rs", ASYNC_RETRY).is_empty());
    let sources = [
        format!("#[cfg(test)]\nmod tests {{\n{ASYNC_RETRY}\n}}"),
        format!("#[tokio::test]\n{ASYNC_RETRY}"),
        format!("mod tests {{\n{ASYNC_RETRY}\n}}"),
    ];
    for source in sources {
        assert!(run("src/lib.rs", &source).is_empty());
    }
}
