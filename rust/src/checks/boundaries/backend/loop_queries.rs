use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{is_async, subtree_nodes};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{Language, ParsedFile, line_of};

use super::common::{Bindings, CALL, Names, callee, children, finding, head, qualified_callee, sorted, tail, text};
use super::loop_scopes::{ScopeCache, expr_refs_targets, is_var_ref, target_names};
use super::loop_scripts::script_loop_findings;

pub const CHECK_ID: &str = "SAFE-32";
const LOOP_STOP: &[&str] = &[
    "function_definition",
    "lambda",
    "class_definition",
    "for_statement",
    "while_statement",
];
const BATCH_CALLS: &[&str] = &[
    "range",
    "batched",
    "chunked",
    "itertools.batched",
    "more_itertools.chunked",
];
const SA_EXEC_METHODS: &[&str] = &["execute", "scalar", "scalars"];
const ASYNCPG_METHODS: &[&str] = &["fetch", "fetchrow", "fetchval"];
const REDIS_METHODS: &[&str] = &["get", "hget", "hgetall", "exists", "smembers"];
const DB_IMPORT_ROOTS: &[&str] = &["asyncpg", "psycopg", "psycopg2", "databases", "aiosqlite"];
const DB_TEXT_TOKENS: &[&str] = &[
    "asyncpg",
    "psycopg",
    "databases",
    "aiosqlite",
    "Connection",
    "Pool",
    "Database",
    "Cursor",
];
const REDIS_TEXT_TOKENS: &[&str] = &["Redis", "redis", "from_url"];
const REDIS_METHOD_TOKENS: &[&str] = &["get", "exists", "smembers"];

struct ScanCtx<'a> {
    parsed: &'a ParsedFile,
    bindings: &'a Bindings,
    scopes: ScopeCache<'a>,
    active: FxHashSet<&'static str>,
    can_sa: bool,
    has_db: bool,
    has_pipe: bool,
}

fn is_pipeline_with(parsed: &ParsedFile, with_node: Node<'_>) -> bool {
    children(with_node)
        .into_iter()
        .find(|child| child.kind() == "with_clause")
        .is_some_and(|clause| {
            subtree_nodes(clause)
                .into_iter()
                .any(|node| node.kind() == CALL && tail(&callee(parsed, node)) == "pipeline")
        })
}

fn is_exempt_iterable(parsed: &ParsedFile, loop_node: Node<'_>, bindings: &Bindings) -> bool {
    let Some(iterable) = loop_node.child_by_field_name("right") else {
        return true;
    };
    if iterable.kind() == "subscript" {
        return children(iterable).into_iter().any(|child| child.kind() == "slice");
    }
    if iterable.kind() != CALL {
        return false;
    }
    let raw = callee(parsed, iterable);
    BATCH_CALLS.contains(&raw.as_ref())
        || qualified_callee(&raw, bindings).is_some_and(|qualified| BATCH_CALLS.contains(&qualified.as_str()))
}

fn loop_owned_nodes<'tree>(parsed: &ParsedFile, body: Node<'tree>, check_pipeline: bool) -> Vec<Node<'tree>> {
    let mut pending = children(body);
    pending.reverse();
    let mut output = Vec::new();
    while let Some(node) = pending.pop() {
        let kind = node.kind();
        if LOOP_STOP.contains(&kind) || (check_pipeline && kind == "with_statement" && is_pipeline_with(parsed, node)) {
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

fn contains_select(parsed: &ParsedFile, node: Node<'_>) -> bool {
    parsed.node_text(node).contains("select")
        && subtree_nodes(node)
            .into_iter()
            .any(|node| node.kind() == CALL && tail(&callee(parsed, node)) == "select")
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
    let statement_hits: Vec<_> = subtree_nodes(args)
        .into_iter()
        .filter(|node| is_var_ref(*node))
        .map(|node| parsed.node_text(node))
        .filter(|name| select_vars.contains_key(name))
        .collect();
    !statement_hits.is_empty()
        && (refs_args
            || statement_hits
                .iter()
                .any(|name| select_vars.get(name).copied().unwrap_or(false)))
}

fn update_select_vars<'a>(
    parsed: &'a ParsedFile,
    node: Node<'a>,
    select_vars: &mut FxHashMap<&'a str, bool>,
    targets: &Names<'a>,
) {
    let Some(left) = node
        .child_by_field_name("left")
        .filter(|left| left.kind() == "identifier")
    else {
        return;
    };
    let name = parsed.node_text(left);
    if let Some(right) = node.child_by_field_name("right")
        && contains_select(parsed, right)
    {
        select_vars.insert(name, expr_refs_targets(parsed, right, targets));
    } else {
        select_vars.remove(name);
    }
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
    if SA_EXEC_METHODS.contains(&method) {
        return is_sa_select_exec(ctx.parsed, args, select_vars, refs).then_some("SQLAlchemy read query");
    }
    if !refs {
        return None;
    }
    if ASYNCPG_METHODS.contains(&method) && ctx.has_db {
        return Some("database fetch query");
    }
    let scopes = ctx.scopes.for_loop(loop_node);
    if method == "get" && scopes.sessions.contains(receiver) {
        return Some("SQLAlchemy session.get() query");
    }
    if ASYNCPG_METHODS.contains(&method) && scopes.dbs.contains(receiver) {
        return Some("database fetch query");
    }
    (REDIS_METHODS.contains(&method) && scopes.redises.contains(receiver)).then_some("Redis single-key read")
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
    let method = text(ctx.parsed, function.child_by_field_name("attribute")).to_string();
    if !ctx.active.contains(method.as_str()) {
        return None;
    }
    let args = call.child_by_field_name("arguments")?;
    if args.named_child_count() == 0 {
        return None;
    }
    let receiver = ctx
        .parsed
        .compact_text(function.child_by_field_name("object"))
        .into_owned();
    let kind = query_kind(ctx, loop_node, &receiver, &method, args, select_vars, targets)?;
    Some(finding(
        ctx.parsed,
        line_of(call),
        CHECK_ID,
        Severity::Error,
        format!("{kind} '{receiver}.{method}()' runs inside a for loop over loop item (N+1 query); batch the read"),
    ))
}

fn loop_findings<'a>(ctx: &mut ScanCtx<'a>, loop_node: Node<'a>) -> Vec<Finding> {
    let (Some(body), Some(left)) = (
        loop_node.child_by_field_name("body"),
        loop_node.child_by_field_name("left"),
    ) else {
        return Vec::new();
    };
    if is_async(loop_node) || is_exempt_iterable(ctx.parsed, loop_node, ctx.bindings) {
        return Vec::new();
    }
    let body_text = ctx.parsed.node_text(body);
    if !ctx.active.iter().any(|method| body_text.contains(method)) {
        return Vec::new();
    }
    if ctx.has_pipe
        && ancestors(loop_node)
            .into_iter()
            .any(|ancestor| ancestor.kind() == "with_statement" && is_pipeline_with(ctx.parsed, ancestor))
    {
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
        } else if node.kind() == CALL
            && let Some(found) = call_finding(ctx, loop_node, node, &select_vars, &targets)
        {
            findings.push(found);
        }
    }
    findings
}

pub fn check_loop_queries(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language.is_script() {
        return script_loop_findings(parsed);
    }
    if parsed.language != Language::Python || parsed.is_test || !parsed.has_kind("for_statement") {
        return Vec::new();
    }
    let can_sa = parsed.text.contains("select") && (parsed.text.contains("execute") || parsed.text.contains("scalar"));
    let can_session = parsed.text.contains("Session") && parsed.text.contains("get");
    let can_db = parsed.text.contains("fetch") && DB_TEXT_TOKENS.iter().any(|token| parsed.text.contains(token));
    let can_redis = REDIS_TEXT_TOKENS.iter().any(|token| parsed.text.contains(token))
        && REDIS_METHOD_TOKENS.iter().any(|token| parsed.text.contains(token));
    if !(can_sa || can_session || can_db || can_redis) {
        return Vec::new();
    }
    let mut active = FxHashSet::default();
    if can_sa {
        active.extend(SA_EXEC_METHODS.iter().copied());
    }
    if can_session {
        active.insert("get");
    }
    if can_db {
        active.extend(ASYNCPG_METHODS.iter().copied());
    }
    if can_redis {
        active.extend(REDIS_METHODS.iter().copied());
    }
    let bindings = super::common::import_bindings(parsed);
    let has_db = can_db && bindings.values().any(|target| DB_IMPORT_ROOTS.contains(&head(target)));
    let mut ctx = ScanCtx {
        parsed,
        scopes: ScopeCache::new(parsed, &bindings),
        bindings: &bindings,
        active,
        can_sa,
        has_db,
        has_pipe: parsed.text.contains("pipeline"),
    };
    let mut findings = Vec::new();
    for loop_node in parsed.nodes_of(&["for_statement"]) {
        findings.extend(loop_findings(&mut ctx, loop_node));
    }
    sorted(findings)
}
