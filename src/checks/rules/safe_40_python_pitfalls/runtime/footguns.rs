use tree_sitter::Node;

use super::super::common::{
    Bindings, call_arguments, callee_of, error, keyword_values, positional_arguments, qualified_call, tail, warning,
};
use super::subprocess::subprocess_findings;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::parsing::{line_of, owned_nodes};
use crate::syntax::python_scopes::ancestors;

const CHECK_ID: &str = "SAFE-40";
const ALEMBIC_NULLABLE_MSG: &str = "op.add_column(..., nullable=False) without server_default= fails on non-empty tables; add server_default= or migrate in two steps";
const RETURN_MSG: &str =
    "'return' inside a finally block silently swallows active exceptions; move control flow outside finally";
const ASYNCIO_SYNC_PRIMITIVES: &[&str] = &[
    "asyncio.Lock",
    "asyncio.Semaphore",
    "asyncio.BoundedSemaphore",
    "asyncio.Event",
    "asyncio.Condition",
];
const FINALLY_SCOPE_BREAK: &[&str] = &[
    "function_definition",
    "class_definition",
    "lambda",
    "for_statement",
    "while_statement",
];
const FINALLY_RETURN_BREAK: &[&str] = &["function_definition", "class_definition", "lambda"];

pub(in super::super) fn runtime_footgun_findings(
    parsed: &ParsedFile,
    bindings: &Bindings,
    calls: &[Node<'_>],
) -> Vec<Finding> {
    if parsed.is_test {
        return Vec::new();
    }
    let mut findings = subprocess_findings(parsed, bindings, calls);
    let has_jump = parsed.text.contains("return") || parsed.text.contains("break") || parsed.text.contains("continue");
    if has_jump && parsed.text.contains("finally") {
        for clause in parsed.nodes_of(&["finally_clause"]) {
            findings.extend(clause_findings(parsed, clause));
        }
    }
    findings.extend(module_level_asyncio_findings(parsed, bindings, calls));
    findings.extend(alembic_add_column_findings(parsed, calls));
    findings
}

fn clause_findings(parsed: &ParsedFile, clause: Node<'_>) -> Vec<Finding> {
    let mut findings: Vec<Finding> = owned_nodes(clause, FINALLY_RETURN_BREAK)
        .into_iter()
        .filter(|node| node.kind() == "return_statement")
        .map(|node| error(parsed, CHECK_ID, line_of(node), RETURN_MSG))
        .collect();
    for node in owned_nodes(clause, FINALLY_SCOPE_BREAK)
        .into_iter()
        .filter(|node| matches!(node.kind(), "break_statement" | "continue_statement"))
    {
        let keyword = node.kind().strip_suffix("_statement").unwrap_or(node.kind());
        let message = format!(
            "'{keyword}' inside a finally block silently swallows active exceptions; move control flow outside finally"
        );
        findings.push(error(parsed, CHECK_ID, line_of(node), message));
    }
    findings
}

fn module_level_asyncio_findings(parsed: &ParsedFile, bindings: &Bindings, calls: &[Node<'_>]) -> Vec<Finding> {
    let mentions = ["Lock", "Semaphore", "Event", "Condition"]
        .iter()
        .any(|name| parsed.text.contains(name));
    if !mentions || (!parsed.text.contains("asyncio") && !bindings.values().any(|value| value.starts_with("asyncio.")))
    {
        return Vec::new();
    }
    calls
        .iter()
        .copied()
        .filter_map(|call| {
            let qualified = qualified_call(parsed, call, bindings)?;
            if !ASYNCIO_SYNC_PRIMITIVES.contains(&qualified.as_str()) {
                return None;
            }
            let nested = ancestors(call)
                .into_iter()
                .any(|ancestor| matches!(ancestor.kind(), "function_definition" | "lambda"));
            (!nested).then(|| {
                let message = format!("module/class-level '{qualified}()' is created outside an active event loop; construct it inside an async function or lifespan");
                error(parsed, CHECK_ID, line_of(call), message)
            })
        })
        .collect()
}

fn added_column<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> Option<Node<'tree>> {
    let arguments = call_arguments(call);
    let positional = positional_arguments(&arguments);
    let column = if positional.len() >= 2 {
        positional.get(1).copied()
    } else {
        keyword_values(parsed, &arguments).get("column").copied()
    }?;
    (column.kind() == "call" && tail(callee_of(parsed, column).as_ref()) == "Column").then_some(column)
}

fn alembic_add_column_findings(parsed: &ParsedFile, calls: &[Node<'_>]) -> Vec<Finding> {
    if !parsed.text.contains("add_column") || !parsed.text.contains("nullable") {
        return Vec::new();
    }
    calls
        .iter()
        .copied()
        .filter(|call| callee_of(parsed, *call) == "op.add_column")
        .filter_map(|call| added_column(parsed, call).map(|column| (call, column)))
        .filter(|(_, column)| {
            let keywords = keyword_values(parsed, &call_arguments(*column));
            keywords.get("nullable").is_some_and(|value| value.kind() == "false")
                && !keywords.contains_key("server_default")
        })
        .map(|(call, _)| warning(parsed, CHECK_ID, line_of(call), ALEMBIC_NULLABLE_MSG))
        .collect()
}
