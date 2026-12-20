use super::super::check_task_ownership;
use crate::checks::boundaries::execution_a::common::{assert_lines, parse};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::Language;

fn run(path: &str, source: &str) -> Vec<Finding> {
    let parsed = parse(path, Language::Rust, source);
    check_task_ownership(&parsed)
}

#[test]
fn reports_ineffective_cancellation_and_allows_aborted_or_borrowed_handles() {
    let source = r#"
use tokio::time::timeout;
async fn bad() {
    let handle = tokio::spawn(async {});
    drop(handle);
    let _ = timeout(d, tokio::spawn(async {})).await;
    let moved = tokio::spawn(async {});
    let _ = timeout(d, moved).await;
}
async fn good() {
    let mut handle = tokio::spawn(async {});
    handle.abort();
    drop(handle);
    let mut borrowed = tokio::spawn(async {});
    if timeout(d, &mut borrowed).await.is_err() {
        borrowed.abort();
    }
}
"#;
    assert_lines(&run("src/tasks.rs", source), [5, 6, 8], Severity::Error);
}

#[test]
fn differentiates_spawn_kinds_respects_latest_let_shadow_and_exempts_build_rs() {
    let source = r#"
use tokio::time::timeout;
async fn cases() {
    let h = tokio::spawn(async {});
    let h = 42;
    drop(h);
    let smol_task = smol::spawn(async {});
    drop(smol_task);
    let _ = timeout(d, smol::spawn(async {})).await;
    let th = std::thread::spawn(|| {});
    drop(th);
    let blk = tokio::task::spawn_blocking(|| {});
    drop(blk);
    let _ = timeout(d, tokio::task::spawn_blocking(|| {})).await;
}
"#;
    let found = run("src/tasks.rs", source);
    assert_lines(&found, [11, 13, 14], Severity::Error);
    assert!(!found[0].message.contains(".abort()"));
    assert!(found[1].message.contains("abort cannot stop it once started"));
    assert!(found[2].message.contains("abort cannot stop it once started"));
    assert!(run("build.rs", "fn main() { tokio::spawn(async {}); }").is_empty());
}

#[test]
fn async_std_handles_avoid_tokio_abort_advice() {
    let source = r#"
use tokio::time::timeout;
async fn cases() {
    let h = async_std::task::spawn(async {});
    drop(h);
    let _ = timeout(d, async_std::task::spawn(async {})).await;
}
"#;
    let found = run("src/tasks.rs", source);
    assert_lines(&found, [5, 6], Severity::Error);
    assert!(!found[0].message.contains(".abort()"));
    assert!(found[0].message.contains("cancel"));
    assert!(!found[1].message.contains("abort"));
    assert!(found[1].message.contains("cancel"));
}

#[test]
fn handles_comments_and_parens_in_drop_and_timeout_arguments() {
    let source = r#"
use tokio::time::timeout;
async fn cases(dur: std::time::Duration) {
    let h = tokio::spawn(async {});
    drop(/*d*/ (/*inner*/ h));
    let m = tokio::spawn(async {});
    let _ = timeout(/*dur*/ dur, (/*m*/ m)).await;
}
"#;
    assert_lines(&run("src/tasks.rs", source), [5, 7], Severity::Error);
}

#[test]
fn ignores_spawn_handles_shadowed_by_patterns_and_control_flow() {
    let source = r#"
use tokio::time::timeout;
async fn cases(dur: std::time::Duration, opt: Option<()>, items: Vec<()>) {
    let h = tokio::spawn(async {});
    let (h, _) = other();
    drop(h);
    let s = tokio::spawn(async {});
    let S { mut s } = other();
    let _ = timeout(dur, s).await;
    let i = tokio::spawn(async {});
    if let Some(i) = opt { drop(i); }
    let m = tokio::spawn(async {});
    match opt { Some(m) => { let _ = timeout(dur, m).await; } None => {} }
    let w = tokio::spawn(async {});
    while let Some(w) = next_item() { drop(w); }
    let f = tokio::spawn(async {});
    for f in items { drop(f); }
}
"#;
    assert!(run("src/tasks.rs", source).is_empty());
}
