use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::is_async;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of, named_children};

use super::common::{
    FETCH_CALLEES, SCRIPT_FN_KINDS, ScopeRole, ScriptContext, assigned_call_names, callee_text, eligible,
    enclosing_body_function, finding, has_hook_token, jsx_attr, non_comment_children, tag_name, text, unwrap_parens,
};

const CHECK_ID: &str = "SAFE-34";
const CREATE_CONTEXT_CALLEES: &[&str] = &["createContext", "React.createContext"];
const INSERTION_CALLEES: &[&str] = &["useInsertionEffect", "React.useInsertionEffect"];
const UNSTABLE_KINDS: &[&str] = &[
    "object",
    "array",
    "arrow_function",
    "function_expression",
    "new_expression",
];
const NEW_TOKENS: &[&str] = &[
    "QueryClient",
    "WebSocket",
    "EventSource",
    "Worker",
    "BroadcastChannel",
    "Intl",
];
const CALL_ALLOC_TOKENS: &[&str] = &["Router", "createContext", "axios", "z.", "useInsertionEffect"];
const SIDE_EFFECT_TOKENS: &[&str] = &["fetch", "mutate", "Storage", "setTimeout", "queueMicrotask", "scrollTo"];
const PROVIDER_FIX: &str =
    "memoize the Context Provider value with useMemo/useCallback or lift static values to module scope";
const ALLOC_FIX: &str = "move this allocation to module scope, a lazy useState initializer, or useMemo";
const EFFECT_FIX: &str = "move render-body side effects into event handlers or a dedicated data/store primitive";
const INSERTION_FIX: &str = "avoid useInsertionEffect in application code; reserve it for CSS-in-JS libraries";
const REF_FIX: &str = "do not read or write ref.current during render; move ref access into an event handler, ref callback, or external-store subscriber (never useEffect)";
const SETTER_FIX: &str =
    "do not call a useState setter unconditionally during render; derive state or guard the update";

type Roles = FxHashMap<usize, ScopeRole>;
type FnMap<'a> = FxHashMap<usize, Node<'a>>;
type BodyFindings = FxHashMap<usize, Vec<(usize, Finding)>>;

fn err(parsed: &ParsedFile, node: Node<'_>, message: String) -> Finding {
    finding(parsed, node, CHECK_ID, Severity::Error, message)
}

fn fn_role<'a>(cx: &ScriptContext<'a>, function: Node<'a>, cache: &mut Roles) -> ScopeRole {
    if let Some(role) = cache.get(&function.id()) {
        return *role;
    }
    let body = if SCRIPT_FN_KINDS.contains(&function.kind()) {
        function.child_by_field_name("body")
    } else {
        None
    };
    let role = if body.is_some_and(|node| !FUNCTION_KINDS.contains(&node.kind())) {
        let found = cx.scope_role(function, true);
        ScopeRole {
            identified: found.identified,
            component: found.component,
            hook: found.hook,
        }
    } else {
        ScopeRole::default()
    };
    cache.insert(function.id(), role);
    role
}

fn unstable_locals<'a>(parsed: &'a ParsedFile, function: Node<'a>) -> FxHashSet<&'a str> {
    let mut names = FxHashSet::default();
    let Some(body) = function.child_by_field_name("body") else {
        return names;
    };
    if body.kind() == "statement_block" {
        for statement in named_children(body) {
            if statement.kind() == "function_declaration" {
                names.insert(text(parsed, statement.child_by_field_name("name")));
            }
        }
    }
    let (lo, hi) = (body.start_byte(), body.end_byte());
    for declarator in parsed.nodes_of(&["variable_declarator"]) {
        if declarator.start_byte() < lo || declarator.end_byte() > hi {
            continue;
        }
        let target = declarator.child_by_field_name("name");
        let value = if target.is_some_and(|node| node.kind() == "identifier") {
            unwrap_parens(declarator.child_by_field_name("value"))
        } else {
            None
        };
        if let (Some(target), Some(value)) = (target, value)
            && UNSTABLE_KINDS.contains(&value.kind())
            && enclosing_body_function(declarator) == Some(function)
        {
            names.insert(text(parsed, Some(target)));
        }
    }
    names.retain(|name| !name.is_empty());
    names
}

fn owning_render_fn<'a>(cx: &ScriptContext<'a>, element: Node<'a>, roles: &mut Roles) -> Option<Node<'a>> {
    let mut holder = element.parent();
    while let Some(current) = holder {
        if SCRIPT_FN_KINDS.contains(&current.kind()) && fn_role(cx, current, roles).identified {
            return Some(current);
        }
        holder = current.parent();
    }
    None
}

fn is_unstable_expr<'a>(
    parsed: &'a ParsedFile,
    expression: Node<'a>,
    owner: Node<'a>,
    cache: &mut FxHashMap<usize, FxHashSet<&'a str>>,
) -> bool {
    if expression.kind() != "identifier" {
        return UNSTABLE_KINDS.contains(&expression.kind());
    }
    let locals = cache
        .entry(owner.id())
        .or_insert_with(|| unstable_locals(parsed, owner));
    locals.contains(text(parsed, Some(expression)))
}

fn provider_findings<'a>(cx: &ScriptContext<'a>, roles: &mut Roles) -> Vec<Finding> {
    let parsed = cx.parsed;
    let contexts = if parsed.text.contains("createContext") {
        assigned_call_names(parsed, CREATE_CONTEXT_CALLEES, true)
    } else {
        FxHashSet::default()
    };
    let mut cache = FxHashMap::default();
    let mut findings = Vec::new();
    for element in cx.jsx_openings() {
        let tag = tag_name(parsed, *element);
        if !tag.ends_with(".Provider") && !contexts.contains(tag) {
            continue;
        }
        let Some(attr) = jsx_attr(parsed, *element, "value") else {
            continue;
        };
        if attr.kind() != "jsx_expression" || attr.named_child_count() != 1 {
            continue;
        }
        let Some(expression) = unwrap_parens(attr.named_child(0)) else {
            continue;
        };
        let Some(owner) = owning_render_fn(cx, *element, roles) else {
            continue;
        };
        if is_unstable_expr(parsed, expression, owner, &mut cache) {
            findings.push(err(
                parsed,
                *element,
                format!("unstable value passed to '{tag}'; {PROVIDER_FIX}"),
            ));
        }
    }
    findings
}

fn is_new_allocation(ctor: &str) -> bool {
    matches!(
        ctor,
        "QueryClient"
            | "WebSocket"
            | "EventSource"
            | "Worker"
            | "BroadcastChannel"
            | "Intl.NumberFormat"
            | "Intl.DateTimeFormat"
            | "Intl.Collator"
            | "Intl.RelativeTimeFormat"
    )
}

fn is_call_allocation(callee: &str) -> bool {
    matches!(
        callee,
        "createContext"
            | "React.createContext"
            | "createBrowserRouter"
            | "createHashRouter"
            | "axios.create"
            | "z.object"
            | "z.union"
            | "z.discriminatedUnion"
    )
}

fn is_side_effect(callee: &str) -> bool {
    FETCH_CALLEES.contains(&callee)
        || matches!(
            callee,
            "setTimeout"
                | "window.setTimeout"
                | "queueMicrotask"
                | "window.scrollTo"
                | "localStorage.setItem"
                | "localStorage.removeItem"
                | "localStorage.clear"
                | "sessionStorage.setItem"
                | "sessionStorage.removeItem"
                | "sessionStorage.clear"
        )
        || callee.ends_with(".mutate")
        || callee.ends_with(".mutateAsync")
}

struct BodyHit<'a> {
    node: Node<'a>,
    message: String,
    component_only: bool,
    is_fetch: bool,
}

fn body_hits<'a>(parsed: &'a ParsedFile, has_jsx: bool) -> Vec<BodyHit<'a>> {
    let text = &parsed.text;
    let mut hits = Vec::new();
    if text.contains("new") && NEW_TOKENS.iter().any(|token| text.contains(token)) {
        for node in parsed.nodes_of(&["new_expression"]) {
            let ctor = super::common::compact_text(parsed, node.child_by_field_name("constructor"));
            if is_new_allocation(&ctor) {
                hits.push(BodyHit {
                    node,
                    message: format!("allocates 'new {ctor}()' during render; {ALLOC_FIX}"),
                    component_only: false,
                    is_fetch: false,
                });
            }
        }
    }
    let alloc = CALL_ALLOC_TOKENS.iter().any(|token| text.contains(token));
    let fx = has_jsx && SIDE_EFFECT_TOKENS.iter().any(|token| text.contains(token));
    if alloc || fx {
        for node in parsed.nodes_of(&["call_expression"]) {
            let callee = callee_text(parsed, node);
            let message = if alloc && is_call_allocation(&callee) {
                Some((format!("calls '{callee}()' during render; {ALLOC_FIX}"), false))
            } else if alloc && INSERTION_CALLEES.contains(&callee.as_ref()) {
                Some((format!("calls '{callee}'; {INSERTION_FIX}"), false))
            } else if fx && is_side_effect(&callee) {
                Some((
                    format!("runs side effect '{callee}()' during render; {EFFECT_FIX}"),
                    true,
                ))
            } else {
                None
            };
            if let Some((message, component_only)) = message {
                hits.push(BodyHit {
                    node,
                    message,
                    component_only,
                    is_fetch: FETCH_CALLEES.contains(&callee.as_ref()),
                });
            }
        }
    }
    if has_jsx && text.contains("document") && text.contains("title") {
        for node in parsed.nodes_of(&["assignment_expression", "augmented_assignment_expression"]) {
            let left = super::common::compact_text(parsed, node.child_by_field_name("left"));
            if left == "document.title" {
                hits.push(BodyHit {
                    node,
                    message: format!("mutates 'document.title' during render; {EFFECT_FIX}"),
                    component_only: true,
                    is_fetch: false,
                });
            }
        }
    }
    hits
}

fn collect_body_findings<'a>(cx: &ScriptContext<'a>, roles: &mut Roles, has_jsx: bool) -> (FnMap<'a>, BodyFindings) {
    let parsed = cx.parsed;
    let mut functions = FxHashMap::default();
    let mut by_function: BodyFindings = FxHashMap::default();
    for hit in body_hits(parsed, has_jsx) {
        let Some(function) = enclosing_body_function(hit.node) else {
            continue;
        };
        if hit.is_fetch && is_async(function) {
            continue;
        }
        let role = fn_role(cx, function, roles);
        if role.component || (role.hook && !hit.component_only) {
            functions.insert(function.id(), function);
            by_function
                .entry(function.id())
                .or_default()
                .push((hit.node.start_byte(), err(parsed, hit.node, hit.message)));
        }
    }
    (functions, by_function)
}

fn ref_current_name<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> &'a str {
    let Some(node) = node.filter(|node| node.kind() == "member_expression") else {
        return "";
    };
    let object = node.child_by_field_name("object");
    if object.is_none_or(|node| node.kind() != "identifier")
        || text(parsed, node.child_by_field_name("property")) != "current"
    {
        return "";
    }
    text(parsed, object)
}

fn null_check_ref<'a>(parsed: &'a ParsedFile, condition: Option<Node<'a>>) -> Option<(&'a str, Node<'a>)> {
    let expression = unwrap_parens(condition)?;
    if expression.kind() == "unary_expression" && text(parsed, expression.child_by_field_name("operator")) == "!" {
        let argument = unwrap_parens(expression.child_by_field_name("argument"))?;
        let name = ref_current_name(parsed, Some(argument));
        return (!name.is_empty()).then_some((name, argument));
    }
    if expression.kind() != "binary_expression"
        || !matches!(text(parsed, expression.child_by_field_name("operator")), "==" | "===")
    {
        return None;
    }
    let left = unwrap_parens(expression.child_by_field_name("left"))?;
    let right = unwrap_parens(expression.child_by_field_name("right"))?;
    let left_name = ref_current_name(parsed, Some(left));
    if !left_name.is_empty() && matches!(text(parsed, Some(right)), "null" | "undefined") {
        return Some((left_name, left));
    }
    let right_name = ref_current_name(parsed, Some(right));
    if !right_name.is_empty() && matches!(text(parsed, Some(left)), "null" | "undefined") {
        return Some((right_name, right));
    }
    None
}

fn single_statement(node: Option<Node<'_>>) -> Option<Node<'_>> {
    let node = node?;
    if node.kind() != "statement_block" {
        return Some(node);
    }
    let statements = non_comment_children(node);
    (statements.len() == 1).then(|| statements[0])
}

fn lazy_init_ids<'a>(parsed: &'a ParsedFile, function: Node<'a>, refs: &FxHashSet<&'a str>) -> FxHashSet<usize> {
    let mut exempt = FxHashSet::default();
    let Some(body) = function.child_by_field_name("body") else {
        return exempt;
    };
    let (lo, hi) = (body.start_byte(), body.end_byte());
    for statement in parsed.nodes_of(&["if_statement"]) {
        if statement.start_byte() < lo
            || statement.end_byte() > hi
            || statement.child_by_field_name("alternative").is_some()
            || enclosing_body_function(statement) != Some(function)
        {
            continue;
        }
        let Some((name, checked)) = null_check_ref(parsed, statement.child_by_field_name("condition")) else {
            continue;
        };
        if !refs.contains(name) {
            continue;
        }
        let inner = single_statement(statement.child_by_field_name("consequence"));
        let assignment = inner.and_then(|node| {
            (node.kind() == "expression_statement" && node.named_child_count() == 1)
                .then(|| unwrap_parens(node.named_child(0)))
                .flatten()
        });
        let lhs = assignment.and_then(|node| {
            (node.kind() == "assignment_expression")
                .then(|| node.child_by_field_name("left"))
                .flatten()
        });
        if lhs.is_some_and(|node| ref_current_name(parsed, Some(node)) == name) {
            exempt.insert(checked.id());
            exempt.insert(lhs.expect("checked above").id());
        }
    }
    exempt
}

fn is_write(node: Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    if matches!(
        parent.kind(),
        "assignment_expression" | "augmented_assignment_expression"
    ) && parent.child_by_field_name("left") == Some(node)
    {
        return true;
    }
    parent.kind() == "update_expression"
}

fn collect_ref_accesses<'a>(cx: &ScriptContext<'a>, roles: &mut Roles) -> (FnMap<'a>, BodyFindings) {
    let parsed = cx.parsed;
    if !parsed.text.contains("useRef") || !parsed.text.contains(".current") {
        return (FxHashMap::default(), FxHashMap::default());
    }
    let mut functions = FxHashMap::default();
    let mut refs_by_function: FxHashMap<usize, FxHashSet<&'a str>> = FxHashMap::default();
    for declarator in parsed.nodes_of(&["variable_declarator"]) {
        let target = declarator.child_by_field_name("name");
        let value = if target.is_some_and(|node| node.kind() == "identifier") {
            unwrap_parens(declarator.child_by_field_name("value"))
        } else {
            None
        };
        let Some(value) = value.filter(|node| node.kind() == "call_expression") else {
            continue;
        };
        if !matches!(callee_text(parsed, value).as_ref(), "useRef" | "React.useRef") {
            continue;
        }
        let name = text(parsed, target);
        let Some(function) = enclosing_body_function(declarator) else {
            continue;
        };
        if !name.is_empty() && fn_role(cx, function, roles).identified {
            refs_by_function.entry(function.id()).or_default().insert(name);
            functions.insert(function.id(), function);
        }
    }
    if refs_by_function.is_empty() {
        return (FxHashMap::default(), FxHashMap::default());
    }
    let mut exempt_cache: FxHashMap<usize, FxHashSet<usize>> = FxHashMap::default();
    let mut seen = FxHashSet::default();
    let mut hits: BodyFindings = FxHashMap::default();
    for node in parsed.nodes_of(&["member_expression"]) {
        let name = ref_current_name(parsed, Some(node));
        if name.is_empty() {
            continue;
        }
        let Some(function) = enclosing_body_function(node) else {
            continue;
        };
        if !refs_by_function
            .get(&function.id())
            .is_some_and(|refs| refs.contains(name))
        {
            continue;
        }
        let exempt = exempt_cache
            .entry(function.id())
            .or_insert_with(|| lazy_init_ids(parsed, function, &refs_by_function[&function.id()]));
        let key = (function.id(), line_of(node), name);
        if exempt.contains(&node.id()) || !seen.insert(key) {
            continue;
        }
        let verb = if is_write(node) { "writes" } else { "reads" };
        hits.entry(function.id()).or_default().push((
            node.start_byte(),
            err(
                parsed,
                node,
                format!("{verb} '{name}.current' during render; {REF_FIX}"),
            ),
        ));
    }
    (functions, hits)
}

fn second_array_slot(pattern: Node<'_>) -> Option<Node<'_>> {
    let mut slot = 0usize;
    for index in 0..pattern.child_count() {
        let child = pattern.child(index)?;
        if child.kind() == "," {
            slot += 1;
        }
        if child.is_named() && child.kind() != "comment" && slot == 1 {
            return Some(child);
        }
    }
    None
}

fn unconditional_setters<'a>(parsed: &'a ParsedFile, function: Node<'a>, setters: &FxHashSet<&'a str>) -> Vec<Finding> {
    let mut found = Vec::new();
    let Some(body) = function.child_by_field_name("body") else {
        return found;
    };
    if body.kind() != "statement_block" {
        return found;
    }
    for statement in named_children(body) {
        if statement.kind() != "expression_statement" || statement.named_child_count() != 1 {
            continue;
        }
        let Some(expression) = unwrap_parens(statement.named_child(0)) else {
            continue;
        };
        if expression.kind() != "call_expression" {
            continue;
        }
        let callee = callee_text(parsed, expression);
        if setters.contains(callee.as_ref()) {
            found.push(err(
                parsed,
                expression,
                format!("unconditional '{callee}()' call in render body; {SETTER_FIX}"),
            ));
        }
    }
    found
}

fn collect_setters<'a>(cx: &ScriptContext<'a>, roles: &mut Roles) -> (FnMap<'a>, FxHashMap<usize, Vec<Finding>>) {
    let parsed = cx.parsed;
    let mut functions = FxHashMap::default();
    let mut by_function: FxHashMap<usize, FxHashSet<&'a str>> = FxHashMap::default();
    for declarator in parsed.nodes_of(&["variable_declarator"]) {
        let pattern = declarator.child_by_field_name("name");
        let value = if pattern.is_some_and(|node| node.kind() == "array_pattern") {
            unwrap_parens(declarator.child_by_field_name("value"))
        } else {
            None
        };
        let Some(value) = value.filter(|node| node.kind() == "call_expression") else {
            continue;
        };
        if !matches!(callee_text(parsed, value).as_ref(), "useState" | "React.useState") {
            continue;
        }
        let slot = pattern.and_then(second_array_slot);
        let name = if slot.is_some_and(|node| node.kind() == "identifier") {
            text(parsed, slot)
        } else {
            ""
        };
        let Some(function) = enclosing_body_function(declarator) else {
            continue;
        };
        if !name.is_empty() && fn_role(cx, function, roles).component {
            by_function.entry(function.id()).or_default().insert(name);
            functions.insert(function.id(), function);
        }
    }
    let mut findings = FxHashMap::default();
    for (id, setters) in &by_function {
        let found = unconditional_setters(parsed, functions[id], setters);
        if !found.is_empty() {
            findings.insert(*id, found);
        }
    }
    (functions, findings)
}

fn length_leak_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !parsed.text.contains(".length") || !parsed.text.contains("&&") {
        return findings;
    }
    for expression in parsed.nodes_of(&["jsx_expression"]) {
        if expression.named_child_count() != 1
            || expression
                .parent()
                .is_some_and(|parent| parent.kind() == "jsx_attribute")
        {
            continue;
        }
        let Some(inner) = unwrap_parens(expression.named_child(0)) else {
            continue;
        };
        if inner.kind() != "binary_expression" || text(parsed, inner.child_by_field_name("operator")) != "&&" {
            continue;
        }
        let Some(left) = unwrap_parens(inner.child_by_field_name("left")) else {
            continue;
        };
        if left.kind() == "member_expression" && text(parsed, left.child_by_field_name("property")) == "length" {
            let value = text(parsed, Some(left));
            let value = if value.is_empty() { "items.length" } else { value };
            findings.push(finding(
                parsed,
                expression,
                CHECK_ID,
                Severity::Warning,
                format!(
                    "JSX '{value} && ...' renders literal '0' when empty; write '{value} > 0 && ...' or use a ternary"
                ),
            ));
        }
    }
    findings
}

pub fn check_render_safety(parsed: &ParsedFile) -> Vec<Finding> {
    if !eligible(parsed) {
        return Vec::new();
    }
    let cx = ScriptContext::new(parsed);
    let has_jsx = parsed.text.contains('<') && cx.has_jsx();
    if !has_jsx && !has_hook_token(parsed) {
        return Vec::new();
    }
    let mut roles = Roles::default();
    let (mut functions, mut body_by_function) = collect_body_findings(&cx, &mut roles, has_jsx);
    let (setter_functions, mut setters_by_function) = if has_jsx && parsed.text.contains("useState") {
        collect_setters(&cx, &mut roles)
    } else {
        (FxHashMap::default(), FxHashMap::default())
    };
    let (ref_functions, mut refs_by_function) = collect_ref_accesses(&cx, &mut roles);
    functions.extend(setter_functions);
    functions.extend(ref_functions);
    let mut ordered: Vec<Node<'_>> = functions.values().copied().collect();
    ordered.sort_by_key(|node| (node.start_byte(), std::cmp::Reverse(node.end_byte())));
    let mut findings = Vec::new();
    for function in ordered {
        let id = function.id();
        let mut items = body_by_function.remove(&id).unwrap_or_default();
        items.extend(refs_by_function.remove(&id).unwrap_or_default());
        items.sort_by_key(|(start, _)| *start);
        findings.extend(items.into_iter().map(|(_, finding)| finding));
        findings.extend(setters_by_function.remove(&id).unwrap_or_default());
    }
    if has_jsx && (parsed.text.contains("Provider") || parsed.text.contains("createContext")) {
        findings.extend(provider_findings(&cx, &mut roles));
    }
    if has_jsx {
        findings.extend(length_leak_findings(parsed));
    }
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "React Render Purity, Context Stability, and Allocations",
    summary: concat!(
        "Unstable Context Provider values (inline or unmemoized local objects/arrays/functions/new expressions), ",
        "stateful or expensive allocations in component/hook render bodies (QueryClient, routers, createContext, Zod ",
        "schemas, Intl formatters, axios.create, WebSocket/EventSource/Worker/BroadcastChannel), direct render-body ",
        "side effects (fetch, mutate, web storage writes, timers, scrollTo, document.title), reading or writing ",
        "useRef().current during render, unconditional render useState setters, and useInsertionEffect in ",
        "JS/TS/JSX/TSX. Tests and .d.ts are exempt."
    ),
    languages: CheckLanguages::ScriptOnly,
    run: check_render_safety,
};
