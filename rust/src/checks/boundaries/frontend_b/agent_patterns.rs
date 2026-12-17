use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::JSX_KINDS;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of, named_children};

use super::common::{
    FETCH_CALLEES, SCRIPT_FN_KINDS, ScriptContext, callee_text, children, eligible, enclosing_body_function, file_name,
    finding, is_jsx_language, non_comment_children, parent_has, subtree, tail, text, trim_quotes, unwrap_parens,
};

const CHECK_ID: &str = "SAFE-41";
const USE_STATE_CALLEES: &[&str] = &["useState", "React.useState"];
const QUERY_HOOKS: &[&str] = &["useQuery", "useSuspenseQuery", "useInfiniteQuery"];
const LOADING_STATE_NAMES: &[&str] = &[
    "isLoading",
    "loading",
    "isSubmitting",
    "submitting",
    "isSaving",
    "saving",
    "isPending",
    "pending",
];
const QUERY_LOADING_NAMES: &[&str] = &["isLoading", "loading", "isFetching", "fetching"];
const DOM_TOKENS: &[&str] = &["getElementById", "querySelector", "appendChild", "innerHTML"];
const MIN_JSX_MAP_PROPS: usize = 2;
const MUTATION_STATE_MSG: &str = "use mutation.isPending instead of duplicating loading state with useState";
const QUERY_STATE_MSG: &str =
    "use query.isPending or query.isFetching instead of duplicating loading state with useState";
const JSX_MAP_MSG: &str = "building a JSX element map in render eagerly creates every branch; use a switch/helper component or hoist static elements to module scope";
const IMPERATIVE_DOM_MSG: &str = "avoid imperative DOM manipulation in React components; use refs and declarative JSX";
const CLIENT_ROUTE_MSG: &str = "avoid marking Next.js App Router page/layout files as 'use client'; keep routes as Server Components and push 'use client' down to interactive leaf components";
const SERVER_ACTION_MSG: &str = "Server Actions are public HTTP endpoints; validate inputs at runtime with a schema (e.g. Zod safeParse) before mutating state";
const REDIRECT_TRY_MSG: &str = "Next.js '{}()' throws an internal control-flow error; calling it inside try/catch breaks navigation — move it outside try or re-throw it";
const CLIENT_ENV_EXPOSURE_MSG: &str = "client-exposed env var '{}' leaks a secret into the browser bundle; move it to server-only code without the NEXT_PUBLIC_/VITE_ prefix";

static CLIENT_SECRET_ENV_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A((?:NEXT_PUBLIC|VITE)_[A-Z0-9_]*(?:SECRET|PRIVATE|PASSWORD|TOKEN|DATABASE_URL|API_KEY|SIGNING_KEY)[A-Z0-9_]*)\z")
        .expect("valid client secret environment regex")
});

fn agent_finding(parsed: &ParsedFile, node: Node<'_>, severity: Severity, message: impl Into<String>) -> Finding {
    finding(parsed, node, CHECK_ID, severity, message)
}

fn is_component<'a>(cx: &ScriptContext<'a>, function: Node<'a>, cache: &mut FxHashMap<usize, bool>) -> bool {
    if let Some(found) = cache.get(&function.id()) {
        return *found;
    }
    let found = SCRIPT_FN_KINDS.contains(&function.kind()) && cx.scope_role(function, true).component;
    cache.insert(function.id(), found);
    found
}

fn inside_component<'a>(cx: &ScriptContext<'a>, node: Node<'a>, cache: &mut FxHashMap<usize, bool>) -> bool {
    let mut holder = node.parent();
    while let Some(current) = holder {
        if SCRIPT_FN_KINDS.contains(&current.kind()) && is_component(cx, current, cache) {
            return true;
        }
        holder = current.parent();
    }
    false
}

fn false_state_name<'a>(parsed: &'a ParsedFile, declarator: Node<'a>) -> &'a str {
    let Some(pattern) = declarator
        .child_by_field_name("name")
        .filter(|node| node.kind() == "array_pattern")
    else {
        return "";
    };
    let Some(value) =
        unwrap_parens(declarator.child_by_field_name("value")).filter(|node| node.kind() == "call_expression")
    else {
        return "";
    };
    if !USE_STATE_CALLEES.contains(&callee_text(parsed, value).as_ref()) {
        return "";
    }
    let slots = non_comment_children(pattern);
    let name = slots
        .first()
        .filter(|node| node.kind() == "identifier")
        .map(|node| text(parsed, Some(*node)))
        .unwrap_or("");
    let args = value
        .child_by_field_name("arguments")
        .map(non_comment_children)
        .unwrap_or_default();
    if !name.is_empty() && args.first().is_some_and(|node| node.kind() == "false") {
        name
    } else {
        ""
    }
}

fn mutation_state_findings<'a>(cx: &ScriptContext<'a>) -> Vec<Finding> {
    let parsed = cx.parsed;
    let mut mutation_functions = FxHashSet::default();
    let mut query_functions = FxHashSet::default();
    for call in parsed.nodes_of(&["call_expression"]) {
        let callee = callee_text(parsed, call);
        let call_tail = tail(&callee);
        if call_tail != "useMutation" && !QUERY_HOOKS.contains(&call_tail) {
            continue;
        }
        let Some(function) = enclosing_body_function(call) else {
            continue;
        };
        if cx.scope_role(function, false).identified {
            if call_tail == "useMutation" {
                mutation_functions.insert(function.id());
            } else {
                query_functions.insert(function.id());
            }
        }
    }
    if mutation_functions.is_empty() && query_functions.is_empty() {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for declarator in parsed.nodes_of(&["variable_declarator"]) {
        let name = false_state_name(parsed, declarator);
        if name.is_empty() {
            continue;
        }
        let Some(function) = enclosing_body_function(declarator) else {
            continue;
        };
        if mutation_functions.contains(&function.id()) && LOADING_STATE_NAMES.contains(&name) {
            findings.push(agent_finding(
                parsed,
                declarator,
                Severity::Warning,
                format!("'{name}': {MUTATION_STATE_MSG}"),
            ));
        } else if query_functions.contains(&function.id()) && QUERY_LOADING_NAMES.contains(&name) {
            findings.push(agent_finding(
                parsed,
                declarator,
                Severity::Warning,
                format!("'{name}': {QUERY_STATE_MSG}"),
            ));
        }
    }
    findings
}

fn jsx_prop_count(node: Node<'_>) -> usize {
    named_children(node)
        .into_iter()
        .filter(|child| child.kind() == "pair")
        .filter(|child| {
            unwrap_parens(child.child_by_field_name("value")).is_some_and(|value| JSX_KINDS.contains(&value.kind()))
        })
        .count()
}

fn is_dynamic_index(subscript: Node<'_>) -> bool {
    unwrap_parens(subscript.child_by_field_name("index"))
        .is_some_and(|index| !matches!(index.kind(), "string" | "number"))
}

fn immediately_indexed(object: Node<'_>) -> bool {
    let mut current = object;
    while current
        .parent()
        .is_some_and(|parent| parent.kind() == "parenthesized_expression")
    {
        current = current.parent().expect("checked above");
    }
    current.parent().is_some_and(|parent| {
        parent.kind() == "subscript_expression"
            && parent.child_by_field_name("object") == Some(current)
            && is_dynamic_index(parent)
    })
}

fn assigned_map_name<'a>(parsed: &'a ParsedFile, object: Node<'a>) -> &'a str {
    let mut current = object;
    while current
        .parent()
        .is_some_and(|parent| parent.kind() == "parenthesized_expression")
    {
        current = current.parent().expect("checked above");
    }
    let Some(parent) = current.parent() else {
        return "";
    };
    if parent.kind() != "variable_declarator" || parent.child_by_field_name("value") != Some(current) {
        return "";
    }
    let target = parent.child_by_field_name("name");
    if target.is_some_and(|node| node.kind() == "identifier") {
        text(parsed, target)
    } else {
        ""
    }
}

fn jsx_map_findings<'a>(cx: &ScriptContext<'a>, cache: &mut FxHashMap<usize, bool>) -> Vec<Finding> {
    let parsed = cx.parsed;
    let mut local_maps: FxHashMap<(usize, &'a str), Node<'a>> = FxHashMap::default();
    let mut findings = Vec::new();
    for object in parsed.nodes_of(&["object"]) {
        if jsx_prop_count(object) < MIN_JSX_MAP_PROPS {
            continue;
        }
        let Some(function) = enclosing_body_function(object) else {
            continue;
        };
        if !is_component(cx, function, cache) {
            continue;
        }
        if immediately_indexed(object) {
            findings.push(agent_finding(parsed, object, Severity::Warning, JSX_MAP_MSG));
        } else {
            let name = assigned_map_name(parsed, object);
            if !name.is_empty() {
                local_maps.insert((function.id(), name), object);
            }
        }
    }
    if local_maps.is_empty() {
        return findings;
    }
    let mut flagged = FxHashSet::default();
    for subscript in parsed.nodes_of(&["subscript_expression"]) {
        let Some(target) =
            unwrap_parens(subscript.child_by_field_name("object")).filter(|node| node.kind() == "identifier")
        else {
            continue;
        };
        if !is_dynamic_index(subscript) {
            continue;
        }
        let Some(function) = enclosing_body_function(subscript) else {
            continue;
        };
        let key = (function.id(), text(parsed, Some(target)));
        if let Some(object) = local_maps.get(&key).copied()
            && flagged.insert(object.id())
        {
            findings.push(agent_finding(parsed, object, Severity::Warning, JSX_MAP_MSG));
        }
    }
    findings
}

fn is_focus_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let mut current = call;
    while current
        .parent()
        .is_some_and(|parent| matches!(parent.kind(), "parenthesized_expression" | "non_null_expression"))
    {
        current = current.parent().expect("checked above");
    }
    let Some(member) = current.parent() else {
        return false;
    };
    if member.kind() != "member_expression"
        || member.child_by_field_name("object") != Some(current)
        || text(parsed, member.child_by_field_name("property")) != "focus"
    {
        return false;
    }
    member
        .parent()
        .is_some_and(|outer| outer.kind() == "call_expression" && outer.child_by_field_name("function") == Some(member))
}

fn dom_call_severity(parsed: &ParsedFile, call: Node<'_>) -> Option<Severity> {
    let callee = callee_text(parsed, call);
    if callee == "document.body.appendChild" {
        return Some(Severity::Error);
    }
    if !matches!(
        callee.as_ref(),
        "document.getElementById" | "document.querySelector" | "document.querySelectorAll"
    ) {
        return None;
    }
    if callee == "document.getElementById" && is_focus_call(parsed, call) {
        return None;
    }
    Some(Severity::Warning)
}

fn imperative_dom_findings<'a>(cx: &ScriptContext<'a>, cache: &mut FxHashMap<usize, bool>) -> Vec<Finding> {
    let parsed = cx.parsed;
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        if let Some(severity) = dom_call_severity(parsed, call)
            && inside_component(cx, call, cache)
        {
            findings.push(agent_finding(parsed, call, severity, IMPERATIVE_DOM_MSG));
        }
    }
    if parsed.text.contains("innerHTML") {
        for assignment in parsed.nodes_of(&["assignment_expression", "augmented_assignment_expression"]) {
            let left = assignment.child_by_field_name("left");
            if left.is_some_and(|node| node.kind() == "member_expression")
                && text(parsed, left.and_then(|node| node.child_by_field_name("property"))) == "innerHTML"
                && inside_component(cx, assignment, cache)
            {
                findings.push(agent_finding(parsed, assignment, Severity::Error, IMPERATIVE_DOM_MSG));
            }
        }
    }
    findings
}

fn react_slop_findings<'a>(cx: &ScriptContext<'a>) -> Vec<Finding> {
    let parsed = cx.parsed;
    let mut findings = Vec::new();
    if parsed.text.contains("useState") && (parsed.text.contains("useMutation") || parsed.text.contains("Query")) {
        findings.extend(mutation_state_findings(cx));
    }
    if !is_jsx_language(parsed.language) || !parsed.text.contains('<') || !cx.has_jsx() {
        return findings;
    }
    let mut component_cache = FxHashMap::default();
    if parsed.text.contains('[') {
        findings.extend(jsx_map_findings(cx, &mut component_cache));
    }
    if DOM_TOKENS.iter().any(|token| parsed.text.contains(token)) {
        findings.extend(imperative_dom_findings(cx, &mut component_cache));
    }
    findings
}

fn directive_node<'a>(parsed: &'a ParsedFile, container: Node<'a>, target: &str) -> Option<Node<'a>> {
    for child in named_children(container) {
        if child.kind() == "comment" {
            continue;
        }
        if child.kind() != "expression_statement" {
            return None;
        }
        let inner = if child.named_child_count() == 1 {
            child.named_child(0)
        } else {
            None
        };
        let Some(inner) = inner.filter(|node| node.kind() == "string") else {
            return None;
        };
        if trim_quotes(text(parsed, Some(inner))) == target {
            return Some(child);
        }
    }
    None
}

fn is_server_only_module(module: &str) -> bool {
    const MODULES: &[&str] = &[
        "fs",
        "fs/promises",
        "path",
        "child_process",
        "crypto",
        "server-only",
        "@prisma/client",
        "drizzle-orm",
        "pg",
        "ioredis",
        "better-sqlite3",
        "next/headers",
    ];
    module.starts_with("node:")
        || MODULES.contains(&module)
        || MODULES
            .iter()
            .any(|package| module.strip_prefix(package).is_some_and(|rest| rest.starts_with('/')))
}

fn server_import_finding(parsed: &ParsedFile, import: Node<'_>) -> Option<Finding> {
    if children(import).into_iter().any(|child| child.kind() == "type") {
        return None;
    }
    let module = trim_quotes(text(parsed, import.child_by_field_name("source")));
    if module.is_empty() || !is_server_only_module(module) {
        return None;
    }
    Some(agent_finding(
        parsed,
        import,
        Severity::Error,
        format!(
            "client component imports server-only module '{module}'; move server code to a Server Component or Server Action"
        ),
    ))
}

fn client_boundary_findings(parsed: &ParsedFile, client_directive: Node<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    if parent_has(parsed.pure_path(), "app")
        && matches!(
            file_name(parsed.pure_path()),
            "page.tsx" | "page.jsx" | "page.ts" | "page.js" | "layout.tsx" | "layout.jsx" | "layout.ts" | "layout.js"
        )
    {
        findings.push(agent_finding(
            parsed,
            client_directive,
            Severity::Warning,
            CLIENT_ROUTE_MSG,
        ));
    }
    for import in parsed.nodes_of(&["import_statement"]) {
        if let Some(found) = server_import_finding(parsed, import) {
            findings.push(found);
        }
    }
    findings
}

fn nextjs_async(function: Node<'_>) -> bool {
    children(function).first().is_some_and(|child| child.kind() == "async")
}

fn has_params(function: Node<'_>) -> bool {
    if function.child_by_field_name("parameter").is_some() {
        return true;
    }
    function.child_by_field_name("parameters").is_some_and(|parameters| {
        named_children(parameters)
            .into_iter()
            .any(|child| child.kind() != "comment")
    })
}

fn is_mutation_callee(callee: &str) -> bool {
    FETCH_CALLEES.contains(&callee)
        || matches!(
            callee,
            "revalidatePath" | "revalidateTag" | "db.insert" | "db.update" | "db.delete"
        )
        || callee.starts_with("prisma.")
        || callee.contains(".prisma.")
}

fn lexical_async_functions(declaration: Node<'_>) -> Vec<Node<'_>> {
    named_children(declaration)
        .into_iter()
        .filter(|node| node.kind() == "variable_declarator")
        .filter_map(|variable| {
            unwrap_parens(variable.child_by_field_name("value")).filter(|value| {
                matches!(value.kind(), "arrow_function" | "function_expression") && nextjs_async(*value)
            })
        })
        .collect()
}

fn exported_async_actions(parsed: &ParsedFile) -> Vec<Node<'_>> {
    let mut actions = Vec::new();
    for raw in named_children(parsed.root()) {
        if raw.kind() != "export_statement" {
            continue;
        }
        let Some(declaration) = raw.child_by_field_name("declaration") else {
            continue;
        };
        if declaration.kind() == "function_declaration" && nextjs_async(declaration) {
            actions.push(declaration);
        } else if declaration.kind() == "lexical_declaration" {
            actions.extend(lexical_async_functions(declaration));
        }
    }
    actions
}

fn inline_server_actions(parsed: &ParsedFile) -> Vec<Node<'_>> {
    parsed
        .nodes_of(SCRIPT_FN_KINDS)
        .into_iter()
        .filter(|function| {
            nextjs_async(*function)
                && function.child_by_field_name("body").is_some_and(|body| {
                    body.kind() == "statement_block" && directive_node(parsed, body, "use server").is_some()
                })
        })
        .collect()
}

fn is_schema_parse_call(callee: &str) -> bool {
    let (receiver, method) = callee.rsplit_once('.').unwrap_or(("", callee));
    if !matches!(method, "parse" | "safeParse" | "parseAsync" | "safeParseAsync") {
        return false;
    }
    if method == "parse" {
        let tail = tail(receiver);
        return callee.contains('.')
            && !matches!(
                tail,
                "JSON"
                    | "Date"
                    | "URL"
                    | "path"
                    | "querystring"
                    | "qs"
                    | "cookie"
                    | "toml"
                    | "yaml"
                    | "YAML"
                    | "ini"
                    | "Number"
            );
    }
    true
}

fn action_needs_validation(parsed: &ParsedFile, function: Node<'_>) -> bool {
    if !has_params(function) {
        return false;
    }
    let Some(body) = function.child_by_field_name("body") else {
        return false;
    };
    let mut has_mutation = false;
    for call in subtree(body)
        .into_iter()
        .filter(|node| node.kind() == "call_expression")
    {
        let callee = callee_text(parsed, call);
        if is_schema_parse_call(&callee) {
            return false;
        }
        if is_mutation_callee(&callee) {
            has_mutation = true;
        }
    }
    has_mutation
}

fn server_action_findings(parsed: &ParsedFile, file_level: bool) -> Vec<Finding> {
    let mut candidates = if file_level {
        exported_async_actions(parsed)
    } else {
        Vec::new()
    };
    candidates.extend(inline_server_actions(parsed));
    let mut seen = FxHashSet::default();
    let mut findings = Vec::new();
    for function in candidates {
        if !seen.insert(function.id()) {
            continue;
        }
        if action_needs_validation(parsed, function) {
            findings.push(agent_finding(parsed, function, Severity::Warning, SERVER_ACTION_MSG));
        }
    }
    findings
}

fn nextjs_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if parsed.text.contains("use client")
        && let Some(directive) = directive_node(parsed, parsed.root(), "use client")
    {
        findings.extend(client_boundary_findings(parsed, directive));
    }
    if parsed.text.contains("use server") {
        let file_level = directive_node(parsed, parsed.root(), "use server").is_some();
        findings.extend(server_action_findings(parsed, file_level));
    }
    findings
}

fn imports_next_navigation(parsed: &ParsedFile) -> bool {
    parsed.text.contains("next/navigation")
        && parsed
            .nodes_of(&["import_statement"])
            .into_iter()
            .any(|import| trim_quotes(text(parsed, import.child_by_field_name("source"))) == "next/navigation")
}

fn inside_try_with_catch(node: Node<'_>) -> bool {
    let mut child = node;
    let mut holder = node.parent();
    while let Some(parent) = holder {
        if FUNCTION_KINDS.contains(&parent.kind()) {
            return false;
        }
        if parent.kind() == "try_statement" {
            let body = parent.child_by_field_name("body");
            let handler = parent.child_by_field_name("handler");
            return handler.is_some() && body.is_some() && child == body.expect("checked above");
        }
        child = parent;
        holder = parent.parent();
    }
    false
}

fn redirect_in_try_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !imports_next_navigation(parsed) || !parsed.text.contains("try") {
        return findings;
    }
    for call in parsed.nodes_of(&["call_expression"]) {
        let callee = callee_text(parsed, call);
        if matches!(callee.as_ref(), "redirect" | "permanentRedirect" | "notFound") && inside_try_with_catch(call) {
            findings.push(agent_finding(
                parsed,
                call,
                Severity::Error,
                REDIRECT_TRY_MSG.replace("{}", &callee),
            ));
        }
    }
    findings
}

fn is_exposed_secret_prop(property: &str) -> bool {
    const SAFE_WORDS: &[&str] = &[
        "PUBLISHABLE",
        "PUBLIC_KEY",
        "ANON_KEY",
        "TURNSTILE",
        "RECAPTCHA",
        "POSTHOG",
        "SENTRY",
    ];
    (property.starts_with("NEXT_PUBLIC_") || property.starts_with("VITE_"))
        && !SAFE_WORDS.iter().any(|safe| property.contains(safe))
        && CLIENT_SECRET_ENV_RE.is_match(property)
}

fn client_secret_env_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !parsed.text.contains("NEXT_PUBLIC_") && !parsed.text.contains("VITE_") {
        return findings;
    }
    let mut reported = FxHashSet::default();
    for node in parsed.nodes_of(&["member_expression"]) {
        let property = text(parsed, node.child_by_field_name("property"));
        if !is_exposed_secret_prop(property) {
            continue;
        }
        let key = (line_of(node), property);
        if reported.insert(key) {
            findings.push(Finding::code(
                parsed.path.clone(),
                key.0,
                CHECK_ID,
                Severity::Error,
                CLIENT_ENV_EXPOSURE_MSG.replace("{}", property),
            ));
        }
    }
    findings
}

fn nextjs_trap_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = redirect_in_try_findings(parsed);
    findings.extend(client_secret_env_findings(parsed));
    findings
}

pub fn check_agent_patterns(parsed: &ParsedFile) -> Vec<Finding> {
    if !eligible(parsed) {
        return Vec::new();
    }
    let cx = ScriptContext::new(parsed);
    let mut findings = react_slop_findings(&cx);
    findings.extend(nextjs_findings(parsed));
    findings.extend(nextjs_trap_findings(parsed));
    if findings.len() > 1 {
        findings.sort_by_key(|finding| finding.line);
    }
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "React, Next.js, and Frontend Agent Patterns",
    summary: concat!(
        "Frontend agent anti-patterns in JS/TS/JSX/TSX: manual loading/pending useState(false) duplicating ",
        "useMutation.isPending or useQuery.isPending/isFetching, JSX element maps built and dynamically indexed ",
        "inside component render bodies, imperative DOM queries or innerHTML writes inside React components, ",
        "'use client' on Next.js App Router page/layout files, server-only module imports in 'use client' files, ",
        "and unvalidated 'use server' Server Actions mutating state without schema parsing. Tests and .d.ts are exempt."
    ),
    languages: CheckLanguages::ScriptOnly,
    run: check_agent_patterns,
};
