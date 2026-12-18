use super::zod_boundaries::unwrap_script_expr;
pub(super) use super::zod_boundaries::{annotated_variable_finding, assertion_finding, boundary_source};
use super::{Names, error};
use crate::checks::boundaries::data_flow::common::extend_findings;
use crate::clients::script_calls::script_bindings;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::parsing::compact_text;
use tree_sitter::Node;

const ZOD_PARSE_METHODS: &[&str] = &["parse", "parseAsync"];
const ZOD_ANY_FIX: &str = "replace 'z.any()' with an explicit Zod schema or 'z.unknown()' and narrow it";
const ZOD_DISCARD_MESSAGE: &str = "discards Zod '.parse()' return value (which strips unknown keys and applies \
                                   defaults/transforms); assign and use the parsed result";

pub(super) fn zod_aliases(parsed: &ParsedFile) -> Names {
    let mut aliases: Names = ["z".to_string()].into_iter().collect();
    if !parsed.text.contains("zod") {
        return aliases;
    }
    aliases.extend(
        script_bindings(parsed)
            .into_iter()
            .filter(|(_, target)| {
                target == "zod"
                    || (target.starts_with("zod/") && (target.ends_with("/z") || target.ends_with("/default")))
            })
            .map(|(local, _)| local),
    );
    aliases
}

fn chain_step(node: Node<'_>) -> Option<Node<'_>> {
    match node.kind() {
        "call_expression" => unwrap_script_expr(node.child_by_field_name("function")),
        "member_expression" => unwrap_script_expr(node.child_by_field_name("object")),
        _ => None,
    }
}

pub(super) fn is_zod_chain(parsed: &ParsedFile, node: Option<Node<'_>>, zod_vars: &Names, aliases: &Names) -> bool {
    let Some(mut current) = unwrap_script_expr(node).filter(|node| node.kind() == "call_expression") else {
        return false;
    };
    while let Some(next) = chain_step(current) {
        let name = if next.kind() == "identifier" {
            parsed.node_text(next)
        } else {
            ""
        };
        if current.kind() == "member_expression"
            && (aliases.contains(name) || zod_vars.contains(name) || name.ends_with("Schema"))
        {
            return true;
        }
        current = next;
    }
    false
}

pub(super) fn is_zod_schema(parsed: &ParsedFile, node: Option<Node<'_>>, zod_vars: &Names, aliases: &Names) -> bool {
    let Some(expression) = unwrap_script_expr(node) else {
        return false;
    };
    if expression.kind() == "identifier" {
        let name = parsed.node_text(expression);
        return zod_vars.contains(name) || name.ends_with("Schema");
    }
    is_zod_chain(parsed, Some(expression), zod_vars, aliases)
}

fn is_any_call(parsed: &ParsedFile, call: Node<'_>, aliases: &Names) -> bool {
    let Some(function) = call.child_by_field_name("function").filter(|function| {
        function.kind() == "member_expression"
            && parsed.text_of(function.child_by_field_name("property")) == Some("any")
    }) else {
        return false;
    };
    let object = compact_text(&parsed.text, function.child_by_field_name("object"));
    aliases.contains(object.as_ref())
}

pub(super) fn zod_any_findings(parsed: &ParsedFile, aliases: &Names, findings: &mut Vec<Finding>) {
    let message = format!("bypasses Zod validation with 'z.any()'; {ZOD_ANY_FIX}");
    extend_findings(parsed.nodes_of(&["call_expression"]), findings, |call| {
        is_any_call(parsed, call, aliases).then(|| error(parsed, call, message.clone()))
    });
}

pub(super) fn parse_callee<'tree>(parsed: &'tree ParsedFile, node: Node<'tree>) -> Option<Node<'tree>> {
    if node.named_child_count() == 0 {
        return None;
    }
    let call = unwrap_script_expr(node.named_child(0)).filter(|call| call.kind() == "call_expression")?;
    let callee = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "member_expression")?;
    ZOD_PARSE_METHODS
        .contains(&parsed.text_of(callee.child_by_field_name("property"))?)
        .then_some(callee)
}

pub(super) fn discarded_parse_finding(
    parsed: &ParsedFile,
    node: Node<'_>,
    zod_vars: &Names,
    aliases: &Names,
) -> Option<Finding> {
    let callee = parse_callee(parsed, node)?;
    is_zod_schema(parsed, callee.child_by_field_name("object"), zod_vars, aliases)
        .then(|| error(parsed, node, ZOD_DISCARD_MESSAGE))
}
