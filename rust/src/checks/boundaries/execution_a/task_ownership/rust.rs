use tree_sitter::Node;

use super::super::common::{self, compact, text};
use super::CHECK_ID;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of};

const SPAWN_CALLS: &[&str] = &[
    "tokio::spawn",
    "tokio::task::spawn",
    "tokio::task::spawn_blocking",
    "tokio::task::spawn_local",
    "async_std::task::spawn",
    "smol::spawn",
    "std::thread::spawn",
    "thread::spawn",
];

fn in_test_scope(parsed: &ParsedFile, call: Node<'_>) -> bool {
    if common::rust_test_scope(parsed, call) {
        return true;
    }
    std::iter::successors(Some(call), |node| node.parent())
        .any(|node| node.kind() == "mod_item" && text(parsed, node.child_by_field_name("name")) == "tests")
}

fn drops_handle(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(parent) = call.parent() else {
        return false;
    };
    if parent.kind() == "expression_statement" {
        return true;
    }
    parent.kind() == "let_declaration"
        && parent.child_by_field_name("value") == Some(call)
        && text(parsed, parent.child_by_field_name("pattern")) == "_"
}

fn dropped_task(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    let callee = compact(parsed, call.child_by_field_name("function"));
    let normalized = callee.trim_start_matches("::");
    if !SPAWN_CALLS.contains(&normalized) || !drops_handle(parsed, call) {
        return None;
    }
    Some(common::check_finding!(
        parsed,
        line_of(call),
        Severity::Error,
        format!("'{callee}(...)' drops the spawned handle; retain and join/await or abort it, or detach it explicitly"),
    ))
}

pub fn dropped_tasks(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test || !parsed.text.contains("spawn") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter(|call| !in_test_scope(parsed, *call))
        .filter_map(|call| dropped_task(parsed, call))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::super::common::{assert_lines, parse};
    use super::super::check_task_ownership;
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
}
