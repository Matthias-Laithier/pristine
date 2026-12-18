use super::{Bindings, HAND_PARSE_FIX, PYDANTIC_VALIDATORS, SCOPE_BREAK_KINDS, error_at};
use crate::clients::syntax::qualified_callee;
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::owned_nodes;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{ParsedFile, line_of, named_children};
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

type Decoded<'a> = FxHashMap<&'a str, usize>;
type HandParse<'a> = (
    FxHashSet<&'a str>,
    Vec<(usize, &'a str)>,
    FxHashMap<&'a str, FxHashSet<&'a str>>,
);
const JSON_DECODE_CALLS: &[&str] = &["json.loads", "json.load", "orjson.loads", "ujson.loads"];
const MIN_HAND_PARSED_KEYS: usize = 3;
fn is_json_decode_call(parsed: &ParsedFile, mut node: Option<Node<'_>>, bindings: &Bindings) -> bool {
    while let Some(current) = node.filter(|node| matches!(node.kind(), "await" | "parenthesized_expression")) {
        node = named_children(current).into_iter().next();
    }
    let Some(node) = node.filter(|node| node.kind() == "call") else {
        return false;
    };
    let callee = callee_of(&parsed.text, node);
    callee.ends_with(".json")
        || qualified_callee(&callee, bindings).is_some_and(|qualified| JSON_DECODE_CALLS.contains(&qualified.as_str()))
}
fn identifier_args<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Vec<&'a str> {
    call.child_by_field_name("arguments")
        .map(named_children)
        .unwrap_or_default()
        .into_iter()
        .filter(|arg| arg.kind() == "identifier")
        .map(|arg| parsed.node_text(arg))
        .collect()
}
fn collect_call<'a>(
    parsed: &'a ParsedFile,
    node: Node<'a>,
    decoded: &Decoded<'a>,
    validated: &mut FxHashSet<&'a str>,
    chained_hits: &mut Vec<(usize, &'a str)>,
) {
    let callee = callee_of(&parsed.text, node);
    if PYDANTIC_VALIDATORS.contains(&callee.rsplit('.').next().unwrap_or("")) {
        validated.extend(identifier_args(parsed, node));
    }
    if let Some(chained) = chained_get_receiver(parsed, node)
        && decoded.contains_key(chained)
    {
        chained_hits.push((line_of(node), chained));
    }
}
fn collect_hand_parse<'a>(parsed: &'a ParsedFile, function: Node<'a>, decoded: &Decoded<'a>) -> HandParse<'a> {
    let mut validated = FxHashSet::default();
    let mut chained_hits = Vec::new();
    let mut keys_by_var: FxHashMap<&'a str, FxHashSet<&'a str>> = FxHashMap::default();
    for node in owned_nodes(function, SCOPE_BREAK_KINDS) {
        match node.kind() {
            "call" => collect_call(parsed, node, decoded, &mut validated, &mut chained_hits),
            "subscript" => {}
            _ => continue,
        }
        if let Some((variable, key)) = key_access_target(parsed, node)
            && decoded.contains_key(variable)
        {
            keys_by_var.entry(variable).or_default().insert(key);
        }
    }
    (validated, chained_hits, keys_by_var)
}
fn chained_findings<'a>(
    parsed: &ParsedFile,
    chained_hits: Vec<(usize, &'a str)>,
    validated: &FxHashSet<&'a str>,
    findings: &mut Vec<Finding>,
) -> FxHashSet<&'a str> {
    let mut flagged = FxHashSet::default();
    findings.extend(
        chained_hits
            .into_iter()
            .filter(|&(_, name)| !validated.contains(name) && flagged.insert(name))
            .map(|(line, name)| {
                error_at(
                    parsed,
                    line,
                    format!("chained '.get().get()' on decoded JSON '{name}'; {HAND_PARSE_FIX}"),
                )
            }),
    );
    flagged
}
fn key_findings<'a>(
    parsed: &ParsedFile,
    decoded: &Decoded<'a>,
    keys_by_var: FxHashMap<&'a str, FxHashSet<&'a str>>,
    validated: &FxHashSet<&'a str>,
    flagged: &FxHashSet<&'a str>,
    findings: &mut Vec<Finding>,
) {
    let mut named_keys: Vec<_> = keys_by_var.into_iter().collect();
    named_keys.sort_by_key(|(name, _)| *name);
    findings.extend(named_keys.into_iter().filter_map(|(name, keys)| {
        if validated.contains(name) || flagged.contains(name) || keys.len() < MIN_HAND_PARSED_KEYS {
            return None;
        }
        let line = decoded.get(name).copied()?;
        Some(error_at(
            parsed,
            line,
            format!(
                "extracts {} keys manually from decoded JSON '{name}'; {HAND_PARSE_FIX}",
                keys.len()
            ),
        ))
    }));
}
fn push_decoded<'a>(groups: &mut Vec<(Node<'a>, Decoded<'a>)>, scope: Node<'a>, name: &'a str, line: usize) {
    if let Some((_, decoded)) = groups.iter_mut().find(|(group, _)| group.id() == scope.id()) {
        decoded.entry(name).or_insert(line);
    } else {
        groups.push((scope, [(name, line)].into_iter().collect()));
    }
}
fn decoded_by_function<'a>(parsed: &'a ParsedFile, bindings: &Bindings) -> Vec<(Node<'a>, Decoded<'a>)> {
    let mut groups: Vec<(Node<'a>, Decoded<'a>)> = Vec::new();
    parsed
        .nodes_of(&["assignment"])
        .into_iter()
        .filter(|node| is_json_decode_call(parsed, node.child_by_field_name("right"), bindings))
        .filter_map(|node| decoded_target(parsed, node))
        .for_each(|(scope, name, line)| push_decoded(&mut groups, scope, name, line));
    groups
}
fn decoded_target<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> Option<(Node<'a>, &'a str, usize)> {
    let left = node
        .child_by_field_name("left")
        .filter(|left| left.kind() == "identifier")?;
    let scope = ancestors(node)
        .into_iter()
        .find(|parent| SCOPE_BREAK_KINDS.contains(&parent.kind()))
        .filter(|scope| scope.kind() == "function_definition")?;
    Some((scope, parsed.node_text(left), line_of(node)))
}
pub(super) fn hand_parse_findings(parsed: &ParsedFile, bindings: &Bindings, findings: &mut Vec<Finding>) {
    for (function, decoded) in decoded_by_function(parsed, bindings) {
        let (validated, chained_hits, keys_by_var) = collect_hand_parse(parsed, function, &decoded);
        let flagged = chained_findings(parsed, chained_hits, &validated, findings);
        key_findings(parsed, &decoded, keys_by_var, &validated, &flagged, findings);
    }
}

pub(super) fn get_receiver<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> Option<Node<'tree>> {
    let function = node.child_by_field_name("function")?;
    (function.kind() == "attribute" && parsed.text_of(function.child_by_field_name("attribute")) == Some("get"))
        .then_some(())?;
    function.child_by_field_name("object")
}
pub(super) fn chained_get_receiver<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    get_receiver(parsed, node)
        .filter(|inner| inner.kind() == "call")
        .and_then(|inner| get_receiver(parsed, inner))
        .filter(|root| root.kind() == "identifier")
        .map(|root| parsed.node_text(root))
}
fn identifier_key<'a>(
    parsed: &'a ParsedFile,
    object: Option<Node<'_>>,
    key: Option<Node<'_>>,
) -> Option<(&'a str, &'a str)> {
    let (object, key) = (object?, key?);
    (object.kind() == "identifier" && key.kind() == "string").then(|| (parsed.node_text(object), parsed.node_text(key)))
}
pub(super) fn key_access_target<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<(&'a str, &'a str)> {
    if node.kind() == "subscript" {
        return identifier_key(
            parsed,
            node.child_by_field_name("value"),
            node.child_by_field_name("subscript"),
        );
    }
    let object = get_receiver(parsed, node)?;
    let arguments = node.child_by_field_name("arguments")?;
    let first = arguments.named_child(0)?;
    identifier_key(parsed, Some(object), Some(first))
}
