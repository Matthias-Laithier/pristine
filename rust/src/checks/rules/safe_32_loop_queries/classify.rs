use crate::syntax::parsing::subtree_nodes;

use super::refs::{expr_refs_targets, is_var_ref, target_names};
use super::scan::{FETCH_METHODS, REDIS_METHODS, SA_METHODS, ScanCtx, is_pipeline_with};
use super::scripts::script_loop_findings;
use crate::checks::boundaries::backend::common::{
    CALL, Finding, FxHashMap, LOOPS_CHECK_ID, Language, LazyLock, Names, Node, ParsedFile, Targets, callee, children,
    error, import_bindings, line_of, sorted, tail, text, token_set,
};

static LOOP_STOP: LazyLock<Targets> =
    LazyLock::new(|| token_set("function_definition lambda class_definition for_statement while_statement"));

pub fn check_loop_queries(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language.is_script() {
        return script_loop_findings(parsed);
    }
    if parsed.language == Language::Rust {
        return super::rust::check_rust_loops(parsed);
    }
    if parsed.language != Language::Python || parsed.is_test {
        return Vec::new();
    }
    let active = super::scan::active_methods(parsed);
    if active.is_empty() || !parsed.text.contains("for") || !parsed.has_kind("for_statement") {
        return Vec::new();
    }
    let bindings = import_bindings(parsed);
    let mut ctx = ScanCtx::new(parsed, &bindings, active);
    let mut findings = Vec::new();
    for loop_node in parsed.nodes_of(&["for_statement"]) {
        findings.extend(loop_findings(&mut ctx, loop_node));
    }
    sorted(findings)
}

fn loop_findings<'a>(ctx: &mut ScanCtx<'a>, loop_node: Node<'a>) -> Vec<Finding> {
    let (Some(body), Some(left)) = (
        loop_node.child_by_field_name("body"),
        loop_node.child_by_field_name("left"),
    ) else {
        return Vec::new();
    };
    if ctx.skips(loop_node, body) {
        return Vec::new();
    }
    let targets = target_names(ctx.parsed, Some(left));
    if targets.is_empty() {
        return Vec::new();
    }
    let nodes = loop_owned_nodes(ctx.parsed, body, ctx.has_pipe);
    let mut select_vars = FxHashMap::default();
    let mut findings = Vec::new();
    for node in nodes {
        if ctx.can_sa && node.kind() == "assignment" {
            update_select_vars(ctx.parsed, node, &mut select_vars, &targets);
            continue;
        }
        if node.kind() == CALL {
            findings.extend(call_finding(ctx, loop_node, node, &select_vars, &targets));
        }
    }
    findings
}

fn update_select_vars<'a>(
    parsed: &'a ParsedFile,
    node: Node<'a>,
    select_vars: &mut FxHashMap<&'a str, bool>,
    targets: &Names<'a>,
) {
    let left = node
        .child_by_field_name("left")
        .filter(|left| left.kind() == "identifier");
    let Some(left) = left else {
        return;
    };
    let name = parsed.node_text(left);
    let select = node
        .child_by_field_name("right")
        .filter(|right| contains_select(parsed, *right));
    match select {
        Some(right) => select_vars.insert(name, expr_refs_targets(parsed, right, targets)),
        None => select_vars.remove(name),
    };
}

fn call_finding<'a>(
    ctx: &mut ScanCtx<'a>,
    loop_node: Node<'a>,
    call: Node<'a>,
    select_vars: &FxHashMap<&'a str, bool>,
    targets: &Names<'a>,
) -> Option<Finding> {
    let function = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "attribute")?;
    let method = text(ctx.parsed, function.child_by_field_name("attribute"));
    if !ctx.active.contains(method) {
        return None;
    }
    let args = call
        .child_by_field_name("arguments")
        .filter(|args| args.named_child_count() > 0)?;
    let receiver = ctx.parsed.compact_text(function.child_by_field_name("object"));
    let kind = query_kind(ctx, loop_node, &receiver, method, args, select_vars, targets)?;
    let message =
        format!("{kind} '{receiver}.{method}()' runs inside a for loop over loop item (N+1 query); batch the read");
    Some(error(ctx.parsed, line_of(call), LOOPS_CHECK_ID, message))
}

fn query_kind<'a>(
    ctx: &mut ScanCtx<'a>,
    loop_node: Node<'a>,
    receiver: &str,
    method: &str,
    args: Node<'a>,
    select_vars: &FxHashMap<&'a str, bool>,
    targets: &Names<'a>,
) -> Option<&'static str> {
    let refs = expr_refs_targets(ctx.parsed, args, targets);
    if SA_METHODS.contains(method) {
        return is_sa_select_exec(ctx.parsed, args, select_vars, refs).then_some("SQLAlchemy read query");
    }
    let fetch = FETCH_METHODS.contains(method);
    if !refs {
        return None;
    }
    if fetch && ctx.has_db {
        return Some("database fetch query");
    }
    let scopes = ctx.scopes.for_loop(loop_node);
    if method == "get" && scopes.sessions.contains(receiver) {
        return Some("SQLAlchemy session.get() query");
    }
    if fetch && scopes.dbs.contains(receiver) {
        return Some("database fetch query");
    }
    (REDIS_METHODS.contains(method) && scopes.redises.contains(receiver)).then_some("Redis single-key read")
}

fn is_sa_select_exec<'a>(
    parsed: &'a ParsedFile,
    args: Node<'a>,
    select_vars: &FxHashMap<&'a str, bool>,
    refs_args: bool,
) -> bool {
    if refs_args && contains_select(parsed, args) {
        return true;
    }
    if select_vars.is_empty() {
        return false;
    }
    let refs = subtree_nodes(args).into_iter().filter(|node| is_var_ref(*node));
    refs.filter_map(|node| select_vars.get(parsed.node_text(node)))
        .any(|refs| refs_args || *refs)
}

fn contains_select(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if !parsed.node_text(node).contains("select") {
        return false;
    }
    let calls = subtree_nodes(node).into_iter().filter(|node| node.kind() == CALL);
    calls.into_iter().any(|node| tail(&callee(parsed, node)) == "select")
}

fn loop_owned_nodes<'tree>(parsed: &ParsedFile, body: Node<'tree>, check_pipeline: bool) -> Vec<Node<'tree>> {
    let mut pending = children(body);
    pending.reverse();
    let mut output = Vec::new();
    while let Some(node) = pending.pop() {
        let kind = node.kind();
        let pipeline = check_pipeline && kind == "with_statement" && is_pipeline_with(parsed, node);
        if LOOP_STOP.contains(kind) || pipeline {
            continue;
        }
        if matches!(kind, "assignment" | CALL) {
            output.push(node);
        }
        let mut children = children(node);
        children.reverse();
        pending.extend(children);
    }
    output
}
