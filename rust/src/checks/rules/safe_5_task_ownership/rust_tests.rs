use super::super::check_task_ownership;
use crate::checks::boundaries::execution_a::common::{assert_lines, parse};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::Language;

const DROPPED: &str = r#"fn production() {
    tokio::spawn(async {});
    tokio::task::spawn(async {});
    tokio::task::spawn_blocking(|| {});
    tokio::task::spawn_local(async {});
    async_std::task::spawn(async {});
    smol::spawn(async {});
    std::thread::spawn(|| {});
    thread::spawn(|| {});
    ::tokio::spawn(async {});
    let _ = tokio::spawn(async {});
    let _ = thread::spawn(|| {});
}"#;

const RETAINED: &str = r#"fn retained(tasks) {
    let handle = tokio::spawn(async {});
    tasks.push(tokio::spawn(async {}));
    tokio::spawn(async {}).await;
    tokio::spawn(async {}).abort();
    tokio::spawn(async {}).detach();
    let _ = tokio::spawn(async {}).await;
    let _ = tokio::spawn(async {}).abort();
}
fn returned() {
    tokio::spawn(async {})
}
fn unknown() {
    other::spawn(async {});
    spawn(async {});
}"#;

const TEST_SCOPES: &str = r#"#[cfg(test)]
mod tests {
    fn helper() { tokio::spawn(async {}); }
}
#[test]
fn direct() { let _ = thread::spawn(|| {}); }
#[tokio::test]
async fn async_direct() { async_std::task::spawn(async {}); }
fn production() { smol::spawn(async {}); }"#;

fn run(path: &str, source: &str) -> Vec<Finding> {
    let parsed = parse(path, Language::Rust, source);
    check_task_ownership(&parsed)
}

#[test]
fn reports_every_dropped_spawn_handle() {
    let found = run("src/tasks.rs", DROPPED);
    assert_lines(&found, 2..=12, Severity::Error);
    assert_eq!(
        found[0].message,
        "'tokio::spawn(...)' drops the spawned handle; retain and join/await or abort it, or detach it explicitly"
    );
}

#[test]
fn retains_awaited_returned_and_collected_handles() {
    assert!(run("src/tasks.rs", RETAINED).is_empty());
    assert!(run("src/tasks.rs", "fn production() { run(); }").is_empty());
}

#[test]
fn skips_test_files_and_test_scopes() {
    assert_lines(&run("src/tasks.rs", TEST_SCOPES), [9], Severity::Error);
    assert!(run("src/tasks.rs", "mod tests { fn helper() { tokio::spawn(async {}); } }").is_empty());
    assert!(run("tests/tasks.rs", "fn helper() { tokio::spawn(async {}); }").is_empty());
}

#[test]
fn reports_imported_spawns_dropped_via_drop_and_handle_current() {
    let source = r#"
use tokio::{spawn as bg, runtime::Handle};
fn production() {
    bg(async {});
    drop(bg(async {}));
    Handle::current().spawn(async {});
}
fn shadowed() {
    let bg = |_: ()| {};
    bg(());
}
"#;
    assert_lines(&run("src/tasks.rs", source), [4, 5, 6], Severity::Error);
}

#[test]
fn reports_discarded_known_futures_and_async_blocks() {
    let source = r#"
use tokio::time::sleep;
async fn bad(url: &str, path: &str) {
    async { work().await };
    let _ = async move { work().await };
    drop(async { work().await });
    sleep(d);
    let _ = tokio::fs::read(path);
    drop(reqwest::get(url));
}
async fn good(url: &str, path: &str) {
    async { work().await }.await;
    sleep(d).await;
    let fut = tokio::fs::read(path);
    let _ = fut.await;
    let _ = reqwest::get(url).await;
}
"#;
    assert_lines(&run("src/tasks.rs", source), [4, 5, 6, 7, 8, 9], Severity::Error);
}

#[test]
fn returned_tail_async_blocks_with_comments_are_exempt() {
    let returned = r#"
fn tail_fn() -> impl Future<Output = ()> {
    setup();
    async move { work().await }
}
fn tail_with_comments() -> impl Future<Output = ()> {
    async move { work().await }
    // trailing line comment
    /* trailing block comment */
}
fn closure_and_branch_tails(flag: bool) {
    let _f = || {
        setup();
        async move { work().await }
    };
    let _g = if flag {
        async move { a().await }
    } else {
        async move { b().await } // comment
    };
}
"#;
    assert!(run("src/tasks.rs", returned).is_empty());
}

#[test]
fn explicit_semicolon_and_non_tail_async_blocks_are_reported() {
    let discarded = r#"
fn explicit_discards() {
    async move { work().await };
    async { work().await }
    next_step();
    let _ = async move { work().await };
    drop(async move { work().await });
}
"#;
    assert_lines(&run("src/tasks.rs", discarded), [3, 4, 6, 7], Severity::Error);
}
