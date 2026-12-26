use std::collections::HashMap;

use tree_sitter::Node;

use super::patterns::{
    JS_CALL, JS_EXPRESSION, JS_IMPORT, JS_MEMBER, JS_NEW, JS_SUBSCRIPT, JS_VARIABLE, PY_ATTRIBUTE, PY_CALL, PY_TAILS,
    PatternSpec, WorkSpec,
};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::parsing::compact_str;
use crate::syntax::python_calls::{import_bindings_in, qualified_callee};
use crate::syntax::{Language, ParsedFile, named_children};

fn subject<'a>(parsed: &ParsedFile, node: Node<'a>) -> Option<(Node<'a>, String)> {
    let fields = field_ids(parsed.language);
    let kind = parsed.kind_of(node);
    let function = match kind {
        "call" | "call_expression" => child_by_field_id(node, fields.function),
        "new_expression" => node.child_by_field_name("constructor"),
        _ => Some(node),
    }?;
    if kind == "attribute" && parsed.text_of(child_by_field_id(node, fields.attribute)) != Some("environ") {
        return None;
    }
    if kind == "variable_declarator" && exempt_destructure(parsed, node) {
        return None;
    }
    let subject = compact_str(parsed.node_text(function)).into_owned();
    let env = matches!(
        kind,
        "member_expression" | "subscript_expression" | "variable_declarator"
    );
    let exempt = (env && !subject.contains("process.env")) || (kind == "member_expression" && public_env(&subject));
    (!exempt).then_some((function, subject))
}

fn public_env(subject: &str) -> bool {
    let Some(rest) = subject.strip_prefix("process.env.") else {
        return false;
    };
    let node_env = rest
        .strip_prefix("NODE_ENV")
        .is_some_and(|tail| tail.chars().next().is_none_or(|c| c != '_' && !c.is_alphanumeric()));
    rest.starts_with("NEXT_PUBLIC_") || node_env
}

fn exempt_destructure(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let fields = field_ids(parsed.language);
    let Some(pattern) = child_by_field_id(node, fields.name).filter(|node| parsed.kind_of(*node) == "object_pattern")
    else {
        return false;
    };
    pattern.named_child_count() > 0
        && named_children(pattern).into_iter().all(|child| {
            let name = match parsed.kind_of(child) {
                "shorthand_property_identifier_pattern" => Some(child),
                "object_assignment_pattern" => child_by_field_id(child, fields.left),
                "pair_pattern" => child_by_field_id(child, fields.key),
                _ => None,
            };
            name.is_some_and(|name| {
                let text = parsed.node_text(name);
                text == "NODE_ENV" || text.starts_with("NEXT_PUBLIC_")
            })
        })
}

pub(super) fn patterns_for(language: Language, kind: &str) -> Option<&'static [PatternSpec]> {
    match (language, kind) {
        (Language::Python, "attribute") => Some(PY_ATTRIBUTE.as_slice()),
        (Language::Python, "call") => Some(PY_CALL.as_slice()),
        (language, "member_expression") if language.is_script() => Some(JS_MEMBER.as_slice()),
        (language, "subscript_expression") if language.is_script() => Some(JS_SUBSCRIPT.as_slice()),
        (language, "variable_declarator") if language.is_script() => Some(JS_VARIABLE.as_slice()),
        (language, "call_expression") if language.is_script() => Some(JS_CALL.as_slice()),
        (language, "new_expression") if language.is_script() => Some(JS_NEW.as_slice()),
        (language, "expression_statement") if language.is_script() => Some(JS_EXPRESSION.as_slice()),
        (language, "import_statement") if language.is_script() => Some(JS_IMPORT.as_slice()),
        _ => None,
    }
}

fn pattern_hit(target: &str, specs: &[PatternSpec]) -> Option<(usize, WorkSpec)> {
    specs
        .iter()
        .enumerate()
        .find(|(_, pattern)| pattern.regex.as_ref().is_some_and(|regex| regex.is_match(target)))
        .map(|(index, pattern)| (index, pattern.work))
}

fn best_work(subject: &str, qualified: Option<&str>, specs: &[PatternSpec]) -> Option<WorkSpec> {
    [Some(subject), qualified.filter(|qualified| *qualified != subject)]
        .into_iter()
        .flatten()
        .filter_map(|target| pattern_hit(target, specs))
        .min_by_key(|(index, _)| *index)
        .map(|(_, work)| work)
}

pub(super) fn match_work(
    parsed: &ParsedFile,
    node: Node<'_>,
    specs: &[PatternSpec],
    bindings: &mut Option<HashMap<String, String>>,
    filter_python: bool,
) -> Option<WorkSpec> {
    let (function, subject) = subject(parsed, node)?;
    let is_call = parsed.kind_of(node) == "call";
    if filter_python && is_call {
        let tail = child_by_field_id(function, field_ids(Language::Python).attribute).unwrap_or(function);
        if parsed.kind_of(tail) == "identifier" && !PY_TAILS.contains(parsed.node_text(tail)) {
            return None;
        }
    }
    let qualified = is_call.then(|| {
        qualified_callee(
            &subject,
            bindings.get_or_insert_with(|| import_bindings_in(&parsed.text, parsed.root())),
        )
    });
    best_work(&subject, qualified.flatten().as_deref(), specs)
}
