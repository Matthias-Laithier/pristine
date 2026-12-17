//! SAFE-16: unvalidated boundary parsing (type assertions on external data,
//! raw dict route bodies, hand-parsed JSON, and Zod bypasses).

use std::collections::HashMap;

use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::script_calls::{enclosing_function, script_bindings};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::{compact_text, owned_nodes};
use crate::syntax::python_calls::{import_bindings, qualified_callee};
use crate::syntax::{ParsedFile, line_of, named_children};

pub const CHECK_ID: &str = "SAFE-16";

const ROUTE_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "options", "head", "api_route"];
const ROUTE_RECEIVERS: &[&str] = &["app", "router", "bp"];
const ROUTE_RECEIVER_SUFFIXES: &[&str] = &["_app", "_router", "_bp"];
const WEB_FRAMEWORKS: &[&str] = &[
    "fastapi",
    "starlette",
    "flask",
    "litestar",
    "sanic",
    "quart",
    "aiohttp",
    "bottle",
];
const JSON_DECODE_CALLS: &[&str] = &["json.loads", "json.load", "orjson.loads", "ujson.loads"];
const PYDANTIC_VALIDATORS: &[&str] = &[
    "model_validate",
    "model_validate_json",
    "validate_python",
    "validate_json",
    "parse_obj",
];
const SCOPE_BREAK_KINDS: &[&str] = &["function_definition", "lambda"];
const MIN_HAND_PARSED_KEYS: usize = 3;

const RAW_DICT_TYPES: &[&str] = &["dict", "Dict", "Mapping", "MutableMapping"];
const CONTAINER_WRAPPERS: &[&str] = &["Optional", "Union", "Annotated", "list", "List", "Sequence", "Iterable"];
const DEPENDENCY_CALLS: &[&str] = &["Depends", "Security"];
const WRAPPER_KINDS: &[&str] = &["type", "parenthesized_expression", "binary_operator", "union_type"];

const ROUTE_DICT_FIX: &str = "define a Pydantic BaseModel for the request body instead of accepting a raw dict";
const ROUTE_JSON_FIX: &str =
    "declare a Pydantic BaseModel parameter or validate with model_validate instead of raw request.json()";
const HAND_PARSE_FIX: &str = "parse external JSON with a Pydantic BaseModel (model_validate / model_validate_json) instead of hand-parsing dicts";

const ASSERTION_PARTS: usize = 2;
const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
const UNVALIDATED_CALLEES: &[&str] = &[
    "JSON.parse",
    "localStorage.getItem",
    "window.localStorage.getItem",
    "globalThis.localStorage.getItem",
    "sessionStorage.getItem",
    "window.sessionStorage.getItem",
    "globalThis.sessionStorage.getItem",
    "searchParams.get",
    "URLSearchParams.get",
    "Object.fromEntries",
    "useLoaderData",
    "useRouteLoaderData",
];
const UNVALIDATED_PROPERTIES: &[&str] = &["history.state", "window.history.state", "globalThis.history.state"];
const UNVALIDATED_METHODS: &[&str] = &["json", "text", "formData"];
const SAFE_TARGETS: &[&str] = &["unknown", "any", "const"];
const ZOD_FIX: &str = "parse external data through a Zod schema (Schema.parse(...)) instead of trusting its type";
const SCRIPT_BOUNDARY_TOKENS: &[&str] = &[
    "JSON",
    "json",
    "text",
    "formData",
    "Storage",
    "searchParams",
    "URLSearchParams",
    "fromEntries",
    "useLoaderData",
    "useRouteLoaderData",
    "history",
];
const ZOD_PARSE_METHODS: &[&str] = &["parse", "parseAsync"];
const ZOD_ANY_FIX: &str = "replace 'z.any()' with an explicit Zod schema or 'z.unknown()' and narrow it";
const ZOD_DISCARD_MESSAGE: &str = "discards Zod '.parse()' return value (which strips unknown keys and applies \
                                   defaults/transforms); assign and use the parsed result";

fn error_at(parsed: &ParsedFile, line: usize, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line, CHECK_ID, Severity::Error, message)
}

fn error(parsed: &ParsedFile, node: Node<'_>, message: impl Into<String>) -> Finding {
    error_at(parsed, line_of(node), message)
}

fn is_json_decode_call(parsed: &ParsedFile, mut node: Option<Node<'_>>, bindings: &HashMap<String, String>) -> bool {
    while let Some(current) = node {
        if matches!(current.kind(), "await" | "parenthesized_expression") {
            node = named_children(current).into_iter().next();
        } else {
            node = Some(current);
            break;
        }
    }
    let Some(node) = node.filter(|node| node.kind() == "call") else {
        return false;
    };
    let callee = callee_of(&parsed.text, node);
    callee.ends_with(".json")
        || qualified_callee(&callee, bindings).is_some_and(|qualified| JSON_DECODE_CALLS.contains(&qualified.as_str()))
}

fn identifier_args(parsed: &ParsedFile, call: Node<'_>) -> Vec<String> {
    call.child_by_field_name("arguments")
        .map(named_children)
        .unwrap_or_default()
        .into_iter()
        .filter(|arg| arg.kind() == "identifier")
        .map(|arg| parsed.node_text(arg).to_string())
        .collect()
}

fn is_route_decorator_expr(
    parsed: &ParsedFile,
    expression: Option<Node<'_>>,
    bindings: &HashMap<String, String>,
    has_web_import: bool,
) -> bool {
    let Some(expression) = expression.filter(|expr| expr.kind() == "call") else {
        return false;
    };
    let callee = callee_of(&parsed.text, expression);
    let Some((receiver, method)) = callee.rsplit_once('.') else {
        return false;
    };
    if !ROUTE_METHODS.contains(&method) {
        return false;
    }
    if let Some(qualified) = qualified_callee(&callee, bindings) {
        if !WEB_FRAMEWORKS.contains(&qualified.split('.').next().unwrap_or("")) {
            return false;
        }
    }
    let tail = receiver.rsplit('.').next().unwrap_or("").to_lowercase();
    ROUTE_RECEIVERS.contains(&tail.as_str())
        || ROUTE_RECEIVER_SUFFIXES.iter().any(|suffix| tail.ends_with(suffix))
        || has_web_import
}

fn is_route_decorated(
    parsed: &ParsedFile,
    decorated: Node<'_>,
    bindings: &HashMap<String, String>,
    has_web_import: bool,
) -> bool {
    named_children(decorated)
        .into_iter()
        .filter(|child| child.kind() == "decorator")
        .any(|child| {
            is_route_decorator_expr(
                parsed,
                named_children(child).into_iter().next(),
                bindings,
                has_web_import,
            )
        })
}

fn parameter_name_and_type<'tree>(parsed: &ParsedFile, param: Node<'tree>) -> (String, Option<Node<'tree>>) {
    if param.kind() == "typed_parameter" {
        let name = named_children(param)
            .into_iter()
            .find(|child| child.kind() == "identifier");
        return (
            name.map(|node| parsed.node_text(node).to_string()).unwrap_or_default(),
            param.child_by_field_name("type"),
        );
    }
    if param.kind() == "typed_default_parameter" {
        return (
            parsed
                .text_of(param.child_by_field_name("name"))
                .unwrap_or("")
                .to_string(),
            param.child_by_field_name("type"),
        );
    }
    (String::new(), None)
}

fn is_dependency_call(parsed: &ParsedFile, call: Node<'_>, bindings: Option<&HashMap<String, String>>) -> bool {
    let callee = callee_of(&parsed.text, call);
    if DEPENDENCY_CALLS.contains(&callee.rsplit('.').next().unwrap_or("")) {
        return true;
    }
    bindings
        .and_then(|bindings| qualified_callee(&callee, bindings))
        .is_some_and(|qualified| DEPENDENCY_CALLS.contains(&qualified.rsplit('.').next().unwrap_or("")))
}

fn is_dependency_param(
    parsed: &ParsedFile,
    param: Node<'_>,
    annotation: Option<Node<'_>>,
    bindings: &HashMap<String, String>,
) -> bool {
    let default = if param.kind() == "typed_default_parameter" {
        param.child_by_field_name("value")
    } else {
        None
    };
    if default.is_some_and(|default| default.kind() == "call" && is_dependency_call(parsed, default, Some(bindings))) {
        return true;
    }
    let Some(annotation) = annotation else {
        return false;
    };
    if crate::syntax::parsing::typed_subtree_nodes(annotation, &["call"])
        .into_iter()
        .any(|call| is_dependency_call(parsed, call, Some(bindings)))
    {
        return true;
    }
    let text = parsed.node_text(annotation);
    text.contains("Depends(") || text.contains("Security(")
}

fn container_parts<'tree>(parsed: &'tree ParsedFile, node: Node<'tree>) -> Option<(String, Vec<Node<'tree>>)> {
    if node.kind() == "generic_type" {
        let children = named_children(node);
        let head = children
            .first()
            .map(|head| parsed.node_text(*head).rsplit('.').next().unwrap_or("").to_string())?;
        let args = children
            .get(1)
            .map(|holder| named_children(*holder))
            .unwrap_or_default();
        return Some((head, args));
    }
    if node.kind() == "subscript" {
        let head = parsed.text_of(node.child_by_field_name("value"))?;
        let args = parsed.child_nodes_by_field(node, "subscript");
        return Some((head.rsplit('.').next().unwrap_or("").to_string(), args));
    }
    None
}

fn expand_node<'tree>(parsed: &'tree ParsedFile, node: Node<'tree>) -> (bool, Vec<Node<'tree>>) {
    if WRAPPER_KINDS.contains(&node.kind()) {
        return (false, named_children(node));
    }
    if let Some((head, args)) = container_parts(parsed, node) {
        if RAW_DICT_TYPES.contains(&head.as_str()) {
            return (true, Vec::new());
        }
        if head == "Annotated" {
            return (false, args.into_iter().take(1).collect());
        }
        if CONTAINER_WRAPPERS.contains(&head.as_str()) {
            return (false, args);
        }
        return (false, Vec::new());
    }
    let tail = parsed
        .text_of(Some(node))
        .unwrap_or("")
        .rsplit('.')
        .next()
        .unwrap_or("");
    (RAW_DICT_TYPES.contains(&tail), Vec::new())
}

fn contains_raw_dict(parsed: &ParsedFile, type_node: Option<Node<'_>>) -> bool {
    let mut pending: Vec<Node<'_>> = type_node.into_iter().collect();
    while let Some(node) = pending.pop() {
        let (is_raw, next) = expand_node(parsed, node);
        if is_raw {
            return true;
        }
        pending.extend(next);
    }
    false
}

fn route_findings(
    parsed: &ParsedFile,
    function: Node<'_>,
    bindings: &HashMap<String, String>,
    check_json: bool,
    findings: &mut Vec<Finding>,
) {
    let params: Vec<Node<'_>> = function
        .child_by_field_name("parameters")
        .map(named_children)
        .unwrap_or_default();
    for param in params {
        let (name, annotation) = parameter_name_and_type(parsed, param);
        if !name.is_empty()
            && !is_dependency_param(parsed, param, annotation, bindings)
            && contains_raw_dict(parsed, annotation)
        {
            findings.push(error(
                parsed,
                param,
                format!("route parameter '{name}' accepts a raw dict; {ROUTE_DICT_FIX}"),
            ));
        }
    }
    if !check_json || !parsed.text_of(Some(function)).unwrap_or("").contains("json") {
        return;
    }
    let mut json_calls: Vec<(usize, String)> = Vec::new();
    for node in owned_nodes(function, SCOPE_BREAK_KINDS) {
        if node.kind() != "call" {
            continue;
        }
        let callee = callee_of(&parsed.text, node);
        if PYDANTIC_VALIDATORS.contains(&callee.rsplit('.').next().unwrap_or("")) {
            return;
        }
        if callee.ends_with(".json") {
            json_calls.push((line_of(node), callee.to_string()));
        }
    }
    for (line, callee) in json_calls {
        findings.push(error_at(
            parsed,
            line,
            format!("route reads '{callee}()' without Pydantic validation; {ROUTE_JSON_FIX}"),
        ));
    }
}

fn get_receiver<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> Option<Node<'tree>> {
    let function = node.child_by_field_name("function")?;
    if function.kind() != "attribute" || parsed.text_of(function.child_by_field_name("attribute")) != Some("get") {
        return None;
    }
    function.child_by_field_name("object")
}

fn chained_get_receiver(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let inner = get_receiver(parsed, node);
    let root = inner
        .filter(|inner| inner.kind() == "call")
        .and_then(|inner| get_receiver(parsed, inner));
    root.filter(|root| root.kind() == "identifier")
        .map(|root| parsed.node_text(root).to_string())
}

fn key_access_target(parsed: &ParsedFile, node: Node<'_>) -> Option<(String, String)> {
    if node.kind() == "subscript" {
        let object = node.child_by_field_name("value");
        let key = node.child_by_field_name("subscript");
        let (object, key) = (object?, key?);
        if object.kind() == "identifier" && key.kind() == "string" {
            return Some((parsed.node_text(object).to_string(), parsed.node_text(key).to_string()));
        }
        return None;
    }
    let object = get_receiver(parsed, node)?;
    let arguments = node.child_by_field_name("arguments");
    let first = arguments.filter(|args| args.named_child_count() > 0)?.named_child(0)?;
    if object.kind() != "identifier" || first.kind() != "string" {
        return None;
    }
    Some((
        parsed.node_text(object).to_string(),
        parsed.node_text(first).to_string(),
    ))
}

fn collect_hand_parse(
    parsed: &ParsedFile,
    function: Node<'_>,
    decoded: &HashMap<String, usize>,
) -> (Vec<String>, Vec<(usize, String)>, HashMap<String, Vec<String>>) {
    let mut validated: Vec<String> = Vec::new();
    let mut chained_hits: Vec<(usize, String)> = Vec::new();
    let mut keys_by_var: HashMap<String, Vec<String>> = HashMap::new();
    for node in owned_nodes(function, SCOPE_BREAK_KINDS) {
        if !matches!(node.kind(), "call" | "subscript") {
            continue;
        }
        if node.kind() == "call" {
            let callee = callee_of(&parsed.text, node);
            if PYDANTIC_VALIDATORS.contains(&callee.rsplit('.').next().unwrap_or("")) {
                validated.extend(identifier_args(parsed, node));
            }
        }
        if node.kind() == "call" {
            if let Some(chained) = chained_get_receiver(parsed, node) {
                if decoded.contains_key(&chained) {
                    chained_hits.push((line_of(node), chained));
                }
            }
        }
        if let Some((variable, key)) = key_access_target(parsed, node) {
            if decoded.contains_key(&variable) {
                let keys = keys_by_var.entry(variable).or_default();
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
    }
    (validated, chained_hits, keys_by_var)
}

fn hand_parse_findings(
    parsed: &ParsedFile,
    function: Node<'_>,
    decoded: &HashMap<String, usize>,
    findings: &mut Vec<Finding>,
) {
    let (validated, chained_hits, keys_by_var) = collect_hand_parse(parsed, function, decoded);
    let mut flagged: Vec<String> = Vec::new();
    for (line, name) in chained_hits {
        if !validated.contains(&name) && !flagged.contains(&name) {
            flagged.push(name.clone());
            findings.push(error_at(
                parsed,
                line,
                format!("chained '.get().get()' on decoded JSON '{name}'; {HAND_PARSE_FIX}"),
            ));
        }
    }
    let mut named_keys: Vec<(String, Vec<String>)> = keys_by_var.into_iter().collect();
    named_keys.sort_by(|left, right| left.0.cmp(&right.0));
    for (name, keys) in named_keys {
        if !validated.contains(&name) && !flagged.contains(&name) && keys.len() >= MIN_HAND_PARSED_KEYS {
            if let Some(line) = decoded.get(&name).copied() {
                findings.push(error_at(
                    parsed,
                    line,
                    format!(
                        "extracts {} keys manually from decoded JSON '{name}'; {HAND_PARSE_FIX}",
                        keys.len()
                    ),
                ));
            }
        }
    }
}

fn decoded_by_function<'tree>(
    parsed: &'tree ParsedFile,
    bindings: &HashMap<String, String>,
) -> Vec<(Node<'tree>, HashMap<String, usize>)> {
    let mut groups: Vec<(Node<'_>, HashMap<String, usize>)> = Vec::new();
    for node in parsed.nodes_of(&["assignment"]) {
        if !is_json_decode_call(parsed, node.child_by_field_name("right"), bindings) {
            continue;
        }
        let Some(left) = node
            .child_by_field_name("left")
            .filter(|left| left.kind() == "identifier")
        else {
            continue;
        };
        let scope = crate::syntax::python_scopes::ancestors(node)
            .into_iter()
            .find(|parent| SCOPE_BREAK_KINDS.contains(&parent.kind()))
            .filter(|scope| scope.kind() == "function_definition");
        let Some(scope) = scope else {
            continue;
        };
        match groups.iter_mut().find(|(group, _)| group.id() == scope.id()) {
            Some((_, decoded)) => {
                decoded
                    .entry(parsed.node_text(left).to_string())
                    .or_insert_with(|| line_of(node));
            }
            None => {
                let mut decoded = HashMap::new();
                decoded.insert(parsed.node_text(left).to_string(), line_of(node));
                groups.push((scope, decoded));
            }
        }
    }
    groups
}

fn python_boundary_parsing(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let bindings = import_bindings(parsed);
    let has_json = parsed.text.contains("json");
    let decorated_nodes = parsed.nodes_of(&["decorated_definition"]);
    let has_web = !decorated_nodes.is_empty()
        && bindings
            .values()
            .any(|target| WEB_FRAMEWORKS.contains(&target.split('.').next().unwrap_or("")));
    for decorated in &decorated_nodes {
        let Some(function) = decorated
            .child_by_field_name("definition")
            .filter(|definition| definition.kind() == "function_definition")
        else {
            continue;
        };
        if is_route_decorated(parsed, *decorated, &bindings, has_web) {
            route_findings(parsed, function, &bindings, has_json, findings);
        }
    }
    if has_json && parsed.has_kind("call") {
        for (function, decoded) in decoded_by_function(parsed, &bindings) {
            hand_parse_findings(parsed, function, &decoded, findings);
        }
    }
}

fn unwrap_script_expr<'a>(mut node: Option<Node<'a>>) -> Option<Node<'a>> {
    loop {
        let current = node?;
        match current.kind() {
            "parenthesized_expression" | "await_expression" | "as_expression" => {
                node = named_children(current).into_iter().next();
            }
            "type_assertion" => {
                node = named_children(current).into_iter().last();
            }
            _ => return Some(current),
        }
    }
}

fn zod_aliases(parsed: &ParsedFile) -> Vec<String> {
    let mut aliases = vec!["z".to_string()];
    if !parsed.text.contains("zod") {
        return aliases;
    }
    for (local, target) in script_bindings(parsed) {
        if target == "zod" || (target.starts_with("zod/") && (target.ends_with("/z") || target.ends_with("/default"))) {
            aliases.push(local);
        }
    }
    aliases
}

fn chain_step<'tree>(_parsed: &ParsedFile, node: Node<'tree>) -> Option<Node<'tree>> {
    if node.kind() == "call_expression" {
        return unwrap_script_expr(node.child_by_field_name("function"));
    }
    if node.kind() == "member_expression" {
        return unwrap_script_expr(node.child_by_field_name("object"));
    }
    None
}

fn z<'tree>(_parsed: &ParsedFile, node: Option<Node<'tree>>) -> Option<Node<'tree>> {
    unwrap_script_expr(node)
}

fn is_zod_chain(parsed: &ParsedFile, node: Option<Node<'_>>, zod_vars: &[String], aliases: &[String]) -> bool {
    let Some(mut current) = z(parsed, node).filter(|node| node.kind() == "call_expression") else {
        return false;
    };
    while let Some(next) = chain_step(parsed, current) {
        let name = if next.kind() == "identifier" {
            parsed.node_text(next)
        } else {
            ""
        };
        if current.kind() == "member_expression"
            && (aliases.iter().any(|alias| alias == name)
                || zod_vars.iter().any(|variable| variable == name)
                || name.ends_with("Schema"))
        {
            return true;
        }
        current = next;
    }
    false
}

fn is_zod_schema(parsed: &ParsedFile, node: Option<Node<'_>>, zod_vars: &[String], aliases: &[String]) -> bool {
    let Some(expression) = z(parsed, node) else {
        return false;
    };
    if expression.kind() == "identifier" {
        let name = parsed.node_text(expression);
        return zod_vars.iter().any(|variable| variable == name) || name.ends_with("Schema");
    }
    is_zod_chain(parsed, Some(expression), zod_vars, aliases)
}

fn has_arguments(_parsed: &ParsedFile, call: Node<'_>) -> bool {
    call.child_by_field_name("arguments")
        .is_some_and(|args| named_children(args).iter().any(|child| child.kind() != "comment"))
}

fn boundary_source(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let expression = z(parsed, node)?;
    if expression.kind() == "member_expression" {
        let dotted = compact_text(&parsed.text, Some(expression)).to_string();
        return UNVALIDATED_PROPERTIES.contains(&dotted.as_str()).then_some(dotted);
    }
    if expression.kind() != "call_expression" {
        return None;
    }
    let callee = callee_of(&parsed.text, expression);
    if UNVALIDATED_CALLEES.contains(&callee.as_ref()) || callee.ends_with(".searchParams.get") {
        return Some(callee.to_string());
    }
    let method = callee.rsplit('.').next().unwrap_or("");
    if callee.contains('.') && UNVALIDATED_METHODS.contains(&method) && !has_arguments(parsed, expression) {
        return Some(callee.to_string());
    }
    None
}

fn assertion_finding(parsed: &ParsedFile, node: Node<'_>, raw_vars: &HashMap<String, String>) -> Option<Finding> {
    let named = named_children(node);
    if named.len() < ASSERTION_PARTS {
        return None;
    }
    let (expression, mut target_node) = if node.kind() == "as_expression" {
        (named[0], *named.last()?)
    } else {
        (*named.last()?, named[0])
    };
    if target_node.kind() == "type_arguments" && target_node.named_child_count() > 0 {
        target_node = target_node.named_child(0)?;
    }
    let target = parsed.text_of(Some(target_node)).unwrap_or("").trim().to_string();
    if target.is_empty() || SAFE_TARGETS.contains(&target.as_str()) {
        return None;
    }
    let mut source = boundary_source(parsed, Some(expression));
    if source.is_none() {
        if let Some(unwrapped) = z(parsed, Some(expression)).filter(|unwrapped| unwrapped.kind() == "identifier") {
            source = raw_vars.get(parsed.node_text(unwrapped)).cloned();
        }
    }
    let source = source?;
    let label = if UNVALIDATED_PROPERTIES.contains(&source.as_str()) {
        source
    } else {
        format!("{source}()")
    };
    Some(error(
        parsed,
        node,
        format!("asserts type '{target}' on unvalidated '{label}'; {ZOD_FIX}"),
    ))
}

fn annotated_variable_finding(parsed: &ParsedFile, node: Node<'_>) -> Option<Finding> {
    let type_node = node.child_by_field_name("type")?;
    let source = boundary_source(parsed, node.child_by_field_name("value"))?;
    if source != "JSON.parse" && !source.ends_with(".json") {
        return None;
    }
    let target = parsed
        .text_of(Some(type_node))
        .unwrap_or("")
        .trim_start_matches(':')
        .trim()
        .to_string();
    if target.is_empty() || SAFE_TARGETS.contains(&target.as_str()) {
        return None;
    }
    Some(error(
        parsed,
        node,
        format!("assigns unvalidated '{source}()' directly to typed '{target}'; {ZOD_FIX}"),
    ))
}

fn discarded_parse_callee<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> Option<Node<'tree>> {
    if node.named_child_count() == 0 {
        return None;
    }
    let call = z(parsed, node.named_child(0)).filter(|call| call.kind() == "call_expression")?;
    let callee = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "member_expression")?;
    ZOD_PARSE_METHODS
        .contains(&parsed.text_of(callee.child_by_field_name("property")).unwrap_or(""))
        .then_some(callee)
}

fn discarded_zod_parse_finding(
    parsed: &ParsedFile,
    node: Node<'_>,
    callee: Node<'_>,
    zod_vars: &[String],
    aliases: &[String],
) -> Option<Finding> {
    is_zod_schema(parsed, callee.child_by_field_name("object"), zod_vars, aliases)
        .then(|| error(parsed, node, ZOD_DISCARD_MESSAGE))
}

fn zod_any_findings(parsed: &ParsedFile, aliases: &[String], findings: &mut Vec<Finding>) {
    let message = format!("bypasses Zod validation with 'z.any()'; {ZOD_ANY_FIX}");
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(function) = call
            .child_by_field_name("function")
            .filter(|function| function.kind() == "member_expression")
        else {
            continue;
        };
        if parsed.text_of(function.child_by_field_name("property")) == Some("any")
            && aliases
                .iter()
                .any(|alias| alias == compact_text(&parsed.text, function.child_by_field_name("object")).as_ref())
        {
            findings.push(error(parsed, call, message.clone()));
        }
    }
}

struct ScriptScanFlags<'a> {
    has_assertions: bool,
    has_typed_json: bool,
    parse_callees: Vec<(Node<'a>, Node<'a>)>,
}

fn track_declarator(
    parsed: &ParsedFile,
    node: Node<'_>,
    raw_vars: &mut HashMap<String, String>,
    zod_vars: &mut Vec<String>,
    aliases: &[String],
    flags: &ScriptScanFlags<'_>,
) {
    let value = node.child_by_field_name("value");
    let source = if flags.has_assertions {
        boundary_source(parsed, value)
    } else {
        None
    };
    if flags.parse_callees.is_empty() && source.is_none() {
        return;
    }
    let Some(name_node) = node
        .child_by_field_name("name")
        .filter(|name| name.kind() == "identifier")
    else {
        return;
    };
    let name = parsed.node_text(name_node).to_string();
    if let Some(source) = source {
        raw_vars.insert(name.clone(), source);
    }
    if !flags.parse_callees.is_empty() {
        if is_zod_chain(parsed, value, zod_vars, aliases) {
            if !zod_vars.contains(&name) {
                zod_vars.push(name);
            }
        } else {
            zod_vars.retain(|variable| variable != &name);
        }
    }
}

fn scan_scope_nodes(
    parsed: &ParsedFile,
    nodes: &[ScanNode<'_>],
    zod_vars: &mut Vec<String>,
    aliases: &[String],
    flags: &ScriptScanFlags<'_>,
    findings: &mut Vec<Finding>,
) {
    let mut raw_vars: HashMap<String, String> = HashMap::new();
    for entry in nodes {
        let finding = match entry.node.kind() {
            "variable_declarator" => {
                track_declarator(parsed, entry.node, &mut raw_vars, zod_vars, aliases, flags);
                if flags.has_typed_json {
                    annotated_variable_finding(parsed, entry.node)
                } else {
                    None
                }
            }
            "as_expression" | "type_assertion" => assertion_finding(parsed, entry.node, &raw_vars),
            _ => entry
                .parse_callee
                .and_then(|callee| discarded_zod_parse_finding(parsed, entry.node, callee, zod_vars, aliases)),
        };
        if let Some(finding) = finding {
            findings.push(finding);
        }
    }
}

struct ScanNode<'a> {
    node: Node<'a>,
    parse_callee: Option<Node<'a>>,
}

fn scoped_boundary_findings(
    parsed: &ParsedFile,
    aliases: &[String],
    flags: &ScriptScanFlags<'_>,
    findings: &mut Vec<Finding>,
) {
    let mut kinds: Vec<&str> = vec!["variable_declarator"];
    if flags.has_assertions {
        kinds.push("as_expression");
        kinds.push("type_assertion");
    }
    let root = parsed.root();
    let mut entries: Vec<ScanNode<'_>> = parsed
        .nodes_of(&kinds)
        .into_iter()
        .map(|node| ScanNode {
            node,
            parse_callee: None,
        })
        .collect();
    entries.extend(flags.parse_callees.iter().map(|(node, callee)| ScanNode {
        node: *node,
        parse_callee: Some(*callee),
    }));
    entries.sort_by_key(|entry| (entry.node.start_byte(), std::cmp::Reverse(entry.node.end_byte())));
    let mut groups: Vec<(usize, Vec<ScanNode<'_>>)> = Vec::new();
    for entry in entries {
        let scope = enclosing_function(entry.node).unwrap_or(root);
        let id = scope.id();
        match groups.iter_mut().find(|(group_id, _)| *group_id == id) {
            Some((_, group)) => group.push(entry),
            None => groups.push((id, vec![entry])),
        }
    }
    let mut module_zod: Vec<String> = Vec::new();
    if let Some(index) = groups.iter().position(|(id, _)| *id == root.id()) {
        let (_, nodes) = groups.remove(index);
        scan_scope_nodes(parsed, &nodes, &mut module_zod, aliases, flags, findings);
    }
    for (_, nodes) in groups {
        let mut scope_zod = module_zod.clone();
        scan_scope_nodes(parsed, &nodes, &mut scope_zod, aliases, flags, findings);
    }
}

fn script_boundary_parsing(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    if DECLARATION_SUFFIXES.iter().any(|suffix| parsed.path.ends_with(suffix)) {
        return;
    }
    let text = &parsed.text;
    let has_any = parsed.has_kind("call_expression")
        && text.contains("any")
        && (text.contains(".any") || text.contains("z.") || text.contains("zod"));
    let has_assertions = (parsed.has_kind("as_expression") || parsed.has_kind("type_assertion"))
        && SCRIPT_BOUNDARY_TOKENS.iter().any(|token| text.contains(token));
    let has_typed_json = parsed.has_kind("type_annotation") && (text.contains("json") || text.contains("JSON"));
    let mut parse_callees: Vec<(Node<'_>, Node<'_>)> = Vec::new();
    if text.contains("parse") {
        for node in parsed.nodes_of(&["expression_statement"]) {
            if !parsed.is_ascii() {
                let slice = text.get(node.start_byte()..node.end_byte()).unwrap_or("");
                if !slice.contains("parse") {
                    continue;
                }
            }
            if let Some(callee) = discarded_parse_callee(parsed, node) {
                parse_callees.push((node, callee));
            }
        }
    }
    let flags = ScriptScanFlags {
        has_assertions,
        has_typed_json,
        parse_callees,
    };
    let aliases = if has_any || !flags.parse_callees.is_empty() {
        zod_aliases(parsed)
    } else {
        Vec::new()
    };
    if has_any {
        zod_any_findings(parsed, &aliases, findings);
    }
    if flags.has_assertions || !flags.parse_callees.is_empty() {
        scoped_boundary_findings(parsed, &aliases, &flags, findings);
    } else if flags.has_typed_json {
        for node in parsed.nodes_of(&["variable_declarator"]) {
            if let Some(finding) = annotated_variable_finding(parsed, node) {
                findings.push(finding);
            }
        }
    }
}

fn check_boundary_parsing(parsed: &ParsedFile) -> Vec<Finding> {
    let text = &parsed.text;
    let may = match parsed.language {
        crate::syntax::Language::Python => {
            let decorated = parsed.has_kind("decorated_definition");
            let dict_tokens = ["dict", "Dict", "Mapping"].iter().any(|token| text.contains(token));
            parsed.has_kind("function_definition")
                && !parsed.is_test
                && ((text.contains("json") && (parsed.has_kind("assignment") || decorated))
                    || (decorated && dict_tokens))
        }
        language if language.is_script() => !parsed.is_test,
        _ => false,
    };
    if !may {
        return Vec::new();
    }
    let mut findings = Vec::new();
    if parsed.language == crate::syntax::Language::Python {
        python_boundary_parsing(parsed, &mut findings);
        findings.sort_by_key(|finding| finding.line);
    } else {
        script_boundary_parsing(parsed, &mut findings);
    }
    findings
}

pub const BOUNDARY_PARSING: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Unvalidated Boundary Parsing",
    summary: "Unvalidated external data parsing: TypeScript type assertions (as T / <T>), direct typed assignments, \
              or two-step casts on JSON.parse, *.json(), *.text(), *.formData(), web storage, searchParams, \
              Object.fromEntries, router loader data, and history.state reads, plus z.any() and discarded Zod \
              .parse()/.parseAsync() results (use an explicit Zod schema and assign its parsed output); Python route \
              handlers accepting raw dict bodies (including Optional/Union/Annotated/list wrappers) or raw *.json() \
              without Pydantic validation, and functions hand-parsing decoded JSON via chained .get().get() or 3+ \
              manual key lookups (use Pydantic BaseModel). Tests and .d.ts are exempt.",
    languages: CheckLanguages::All,
    run: check_boundary_parsing,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::Language;

    fn parse(name: &str, text: &str) -> ParsedFile {
        ParsedFile::parse(name.to_string(), Language::Python, text.to_string(), false).expect("parse")
    }

    fn parse_script(name: &str, text: &str) -> ParsedFile {
        ParsedFile::parse(name.to_string(), Language::TypeScript, text.to_string(), false).expect("parse")
    }

    fn lines(parsed: &ParsedFile) -> Vec<usize> {
        check_boundary_parsing(parsed)
            .into_iter()
            .map(|finding| finding.line)
            .collect()
    }

    #[test]
    fn flags_typescript_assertions_and_typed_assignments_on_json() {
        let source = "interface User { id: string }\n\
                      export async function load(raw: string, res: Response): Promise<User> {\n\
                      \x20 const fromRaw = JSON.parse(raw) as User;\n\
                      \x20 const fromRes: User = await res.json();\n\
                      \x20 const safe: unknown = JSON.parse(raw);\n\
                      \x20 return fromRaw ?? fromRes ?? (safe as unknown);\n\
                      }\n";
        assert_eq!(lines(&parse_script("loader.ts", source)), vec![3, 4]);
    }

    #[test]
    fn flags_fastapi_raw_dict_and_unvalidated_request_json() {
        let source = "from fastapi import APIRouter, Request\n\
                      router = APIRouter()\n\
                      @router.post('/items')\n\
                      async def create_item(payload: dict[str, object]) -> dict[str, object]:\n\
                      \x20   return payload\n\
                      @router.put('/items')\n\
                      async def update_item(request: Request) -> object:\n\
                      \x20   return await request.json()\n";
        assert_eq!(lines(&parse("routes.py", source)), vec![4, 8]);
    }

    #[test]
    fn allows_fastapi_route_with_pydantic_validation() {
        let source = "from fastapi import APIRouter, FastAPI, Request\n\
                      from pydantic import BaseModel\n\
                      app = FastAPI()\n\
                      router = APIRouter()\n\
                      class Item(BaseModel):\n\
                      \x20   name: str\n\
                      @router.post('/items')\n\
                      async def create_item(payload: Item) -> Item:\n\
                      \x20   return payload\n\
                      @router.put('/items')\n\
                      async def update_item(request: Request) -> Item:\n\
                      \x20   raw = await request.json()\n\
                      \x20   return Item.model_validate(raw)\n\
                      app.include_router(router)\n";
        assert!(lines(&parse("routes.py", source)).is_empty());
    }

    #[test]
    fn flags_python_hand_parsed_json_dict_digging() {
        let source = "import json\n\
                      def parse_user(text: str) -> tuple[object, object, object]:\n\
                      \x20   data = json.loads(text)\n\
                      \x20   return data.get('id'), data.get('name'), data['email']\n\
                      def dig_nested(text: str) -> object:\n\
                      \x20   payload = json.loads(text)\n\
                      \x20   return payload.get('user', {}).get('name')\n";
        assert_eq!(lines(&parse("parser.py", source)), vec![3, 7]);
    }

    #[test]
    fn catches_wrapped_dict_routes_two_step_casts_and_zod_any() {
        let py_source = "from typing import Annotated\n\
                         from fastapi import APIRouter, Body, Depends\n\
                         router = APIRouter()\n\
                         @router.post('/wrapped')\n\
                         async def wrapped(\n\
                         \x20   body: dict[str, str] | None,\n\
                         \x20   extra: Annotated[dict[str, str], Body()],\n\
                         \x20   cfg: dict[str, str] = Depends(get_cfg),\n\
                         ) -> object:\n\
                         \x20   return body, extra, cfg\n";
        assert_eq!(lines(&parse("wrapped.py", py_source)), vec![6, 7]);
        let ts_source = "import { z } from 'zod';\n\
                         interface User { id: string }\n\
                         export const Loose = z.any();\n\
                         export async function twoStep(res: Response): Promise<User> {\n\
                         \x20 const raw = await res.json();\n\
                         \x20 const stored = window.localStorage.getItem('user') as User;\n\
                         \x20 return (raw as User) ?? stored;\n\
                         }\n";
        assert_eq!(lines(&parse_script("two_step.ts", ts_source)), vec![3, 6, 7]);
    }

    #[test]
    fn flags_discarded_zod_parse_and_allows_assigned_parse() {
        let source = "import { z } from 'zod';\n\
                      const Account = z.object({ id: z.string() });\n\
                      export async function validate(raw: unknown, other: { parse: (v: unknown) => void }) {\n\
                      \x20 Account.parse(raw);\n\
                      \x20 await UserSchema.parseAsync(raw);\n\
                      \x20 z.object({ ok: z.boolean() }).strict().parse(raw);\n\
                      \x20 const kept = Account.parse(raw);\n\
                      \x20 JSON.parse('{}');\n\
                      \x20 other.parse(raw);\n\
                      \x20 return kept;\n\
                      }\n";
        assert_eq!(lines(&parse_script("zod_parse.ts", source)), vec![4, 5, 6]);
    }

    #[test]
    fn flags_router_search_params_form_entries_and_history_state_casts() {
        let source = "interface Tab { name: string }\n\
                      export function readSources(url: URL, searchParams: URLSearchParams, fd: FormData) {\n\
                      \x20 const a = searchParams.get('tab') as Tab;\n\
                      \x20 const b = url.searchParams.get('tab') as Tab;\n\
                      \x20 const c = URLSearchParams.get('tab') as Tab;\n\
                      \x20 const d = Object.fromEntries(fd) as Tab;\n\
                      \x20 const e = useLoaderData() as Tab;\n\
                      \x20 const f = useRouteLoaderData('root') as Tab;\n\
                      \x20 const g = history.state as Tab;\n\
                      \x20 const rawState = window.history.state;\n\
                      \x20 const h = rawState as Tab;\n\
                      \x20 const safe = history.state as unknown;\n\
                      \x20 return [a, b, c, d, e, f, g, h, safe];\n\
                      }\n";
        assert_eq!(
            lines(&parse_script("router_sources.ts", source)),
            vec![3, 4, 5, 6, 7, 8, 9, 11]
        );
    }

    #[test]
    fn python_boundary_parsing_handles_qualified_types_depends_alias_and_mock_patch() {
        let source = "import typing\n\
                      from unittest import mock\n\
                      from fastapi import APIRouter, Body, Depends as Dep\n\
                      router = APIRouter()\n\
                      @router.post('/x')\n\
                      async def route(\n\
                      \x20   a: (dict | None),\n\
                      \x20   b: typing.Optional[dict[str, str]],\n\
                      \x20   c: typing.Annotated[dict[str, str], Body()],\n\
                      \x20   d: dict[str, str] = Dep(get_cfg),\n\
                      \x20   e: typing.Annotated[dict[str, str], Dep(get_cfg)] = None,\n\
                      ) -> object:\n\
                      \x20   return a, b, c, d, e\n\
                      @mock.patch('mod.fn')\n\
                      def patched(payload: dict[str, str]) -> dict[str, str]:\n\
                      \x20   return payload\n";
        assert_eq!(lines(&parse("edge.py", source)), vec![7, 8, 9]);
    }

    #[test]
    fn script_boundary_parsing_handles_aliases_chained_casts_and_response_json_args() {
        let source = "import { z as schema } from 'zod';\n\
                      interface User { id: string }\n\
                      export const Loose = schema . any();\n\
                      export async function check(raw: string, data: User) {\n\
                      \x20 const ok = <unknown>JSON . parse(raw);\n\
                      \x20 const bad = JSON . parse(raw) as unknown as User;\n\
                      \x20 const out = NextResponse.json(data);\n\
                      \x20 const out2 = Response.json(data, { status: 200 });\n\
                      \x20 const S = schema.object({ id: schema.string() });\n\
                      \x20 S.parse (raw);\n\
                      \x20 return { ok, bad, out, out2 };\n\
                      }\n";
        assert_eq!(lines(&parse_script("edge.ts", source)), vec![3, 6, 10]);
    }
}
