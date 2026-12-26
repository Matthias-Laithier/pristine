use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::{CHECK_ID, constructor_name};
use crate::checks::boundaries::execution_b::common::{SCRIPT_FUNCTION_KINDS, error, unwrap_parens};
use crate::reports::findings::Finding;
use crate::syntax::parsing::{line_of, top_level_statements};
use crate::syntax::{ParsedFile, named_children};

const DECL_KINDS: &[&str] = &["lexical_declaration", "variable_declaration"];
const REGEX_METHODS: &[&str] = &["test", "exec"];

fn is_stateful(parsed: &ParsedFile, value: Node<'_>) -> bool {
    let target = unwrap_parens(value);
    if target.kind() == "regex" {
        return target
            .child_by_field_name("flags")
            .map(|flags| parsed.node_text(flags))
            .unwrap_or("")
            .contains(['g', 'y']);
    }
    let Some(arguments) = target
        .child_by_field_name("arguments")
        .filter(|_| constructor_name(parsed, target) == Some("RegExp"))
    else {
        return false;
    };
    arguments.named_child_count() >= 2
        && arguments
            .named_child(1)
            .is_some_and(|flags| flags.kind() == "string" && parsed.node_text(flags).contains(['g', 'y']))
}

fn stateful_decl_name<'text>(parsed: &'text ParsedFile, decl: Node<'_>) -> Option<&'text str> {
    if decl.kind() != "variable_declarator" {
        return None;
    }
    let name = decl.child_by_field_name("name")?;
    let value = decl.child_by_field_name("value")?;
    (name.kind() == "identifier" && is_stateful(parsed, value)).then(|| parsed.node_text(name))
}

fn module_stateful_regexes(parsed: &ParsedFile) -> FxHashSet<&str> {
    let mut names = FxHashSet::default();
    for statement in top_level_statements(parsed)
        .into_iter()
        .filter(|statement| DECL_KINDS.contains(&statement.kind()))
    {
        names.extend(
            named_children(statement)
                .into_iter()
                .filter_map(|declaration| stateful_decl_name(parsed, declaration)),
        );
    }
    names
}

fn inside_function(node: Node<'_>) -> bool {
    let mut parent = node.parent();
    while let Some(current) = parent {
        if SCRIPT_FUNCTION_KINDS.contains(&current.kind()) {
            return true;
        }
        parent = current.parent();
    }
    false
}

fn regex_call_name<'text>(parsed: &'text ParsedFile, call: Node<'_>) -> Option<&'text str> {
    let function = super::member_function(call)?;
    let method = function.child_by_field_name("property")?;
    let object = function.child_by_field_name("object")?;
    if !REGEX_METHODS.contains(&parsed.node_text(method)) || object.kind() != "identifier" {
        return None;
    }
    Some(parsed.node_text(object))
}

pub(super) fn regex_findings(parsed: &ParsedFile, calls: &[Node<'_>]) -> Vec<Finding> {
    if (!parsed.text.contains("test") && !parsed.text.contains("exec"))
        || (!parsed.text.contains("RegExp") && !parsed.text.contains('/'))
    {
        return Vec::new();
    }
    let stateful = module_stateful_regexes(parsed);
    if stateful.is_empty() {
        return Vec::new();
    }
    let mut seen = FxHashSet::default();
    let mut findings = Vec::new();
    for &call in calls {
        let Some(name) = regex_call_name(parsed, call) else {
            continue;
        };
        if !stateful.contains(name) || !inside_function(call) || !seen.insert((name, line_of(call))) {
            continue;
        }
        let message = format!(
            "module-level /g or /y RegExp '{name}' mutates lastIndex across calls; use matchAll() or a local RegExp"
        );
        findings.push(error(parsed, CHECK_ID, line_of(call), message));
    }
    findings
}
