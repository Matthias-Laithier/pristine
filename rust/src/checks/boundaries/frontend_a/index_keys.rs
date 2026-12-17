//! SAFE-21: array index (or random value) used as a React key.

use tree_sitter::Node;

use super::common::{JSX_LANGUAGES, JSX_OPENING_KINDS, ScriptContext, callee_text, is_eligible, jsx_attr};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "SAFE-21";
const MIN_MAP_PARAMS: usize = 2;
const KEY_FIX: &str = "use a stable unique identifier from the item instead of the array index";
const RANDOM_KEY_CALLEES: &[&str] = &[
    "Math.random",
    "crypto.randomUUID",
    "randomUUID",
    "uuid",
    "uuidv4",
    "uuidv1",
    "nanoid",
    "Date.now",
];
const RANDOM_KEY_PREFIX: &str = "uses unstable random/timestamp React key '";
const RANDOM_KEY_SUFFIX: &str =
    "()'; this destroys and remounts the component on every render — use a stable unique item id";

fn parameter_name<'a>(parsed: &'a ParsedFile, parameter: Node<'_>) -> Option<&'a str> {
    match parameter.kind() {
        "identifier" => Some(parsed.node_text(parameter)),
        "assignment_pattern" => parameter
            .child_by_field_name("left")
            .filter(|left| left.kind() == "identifier")
            .map(|left| parsed.node_text(left)),
        "required_parameter" | "optional_parameter" => parameter
            .child_by_field_name("pattern")
            .filter(|pattern| pattern.kind() == "identifier")
            .map(|pattern| parsed.node_text(pattern)),
        _ => None,
    }
}

fn second_param_name<'a>(parsed: &'a ParsedFile, callback: Node<'_>) -> Option<&'a str> {
    let params = callback.child_by_field_name("parameters")?;
    if params.named_child_count() < MIN_MAP_PARAMS {
        return None;
    }
    parameter_name(parsed, params.named_child(1)?)
}

fn map_callback<'a>(parsed: &ParsedFile, call: Node<'a>) -> Option<Node<'a>> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "member_expression" {
        return None;
    }
    if parsed.text_of(function.child_by_field_name("property")) != Some("map") {
        return None;
    }
    let args = call.child_by_field_name("arguments")?;
    if args.named_child_count() == 0 {
        return None;
    }
    let first = args.named_child(0)?;
    matches!(first.kind(), "arrow_function" | "function_expression").then_some(first)
}

fn expr_uses_index_only(parsed: &ParsedFile, inner: Node<'_>, index_name: &str) -> bool {
    match inner.kind() {
        "identifier" => parsed.node_text(inner) == index_name,
        "template_string" => {
            let substitutions: Vec<Node<'_>> = named_children(inner)
                .into_iter()
                .filter(|child| child.kind() == "template_substitution")
                .collect();
            !substitutions.is_empty()
                && substitutions.iter().all(|substitution| {
                    substitution.named_child_count() == 1
                        && substitution
                            .named_child(0)
                            .is_some_and(|sub| sub.kind() == "identifier" && parsed.node_text(sub) == index_name)
                })
        }
        "call_expression" => {
            if parsed.text_of(inner.child_by_field_name("function")) != Some("String") {
                return false;
            }
            inner.child_by_field_name("arguments").is_some_and(|args| {
                args.named_child_count() == 1
                    && args
                        .named_child(0)
                        .is_some_and(|first| first.kind() == "identifier" && parsed.node_text(first) == index_name)
            })
        }
        _ => false,
    }
}

fn index_key_value(parsed: &ParsedFile, value: Option<Node<'_>>, index_name: &str) -> bool {
    let Some(value) = value else {
        return false;
    };
    value.kind() == "jsx_expression"
        && value.named_child_count() == 1
        && value
            .named_child(0)
            .is_some_and(|inner| expr_uses_index_only(parsed, inner, index_name))
}

fn random_key_findings(parsed: &ParsedFile, context: &ScriptContext<'_>) -> Vec<Finding> {
    if !["random", "uuid", "nanoid", "Date.now"]
        .iter()
        .any(|token| parsed.text.contains(token))
    {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for element in context.jsx_openings() {
        let Some(value) = jsx_attr(parsed, *element, "key") else {
            continue;
        };
        if value.kind() != "jsx_expression" || value.named_child_count() != 1 {
            continue;
        }
        let inner = value.named_child(0);
        let Some(inner) = inner else {
            continue;
        };
        if inner.kind() != "call_expression" {
            continue;
        }
        let callee = callee_text(parsed, inner);
        if RANDOM_KEY_CALLEES.contains(&callee.as_ref()) {
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(*element),
                CHECK_ID,
                Severity::Error,
                format!("{RANDOM_KEY_PREFIX}{callee}{RANDOM_KEY_SUFFIX}"),
            ));
        }
    }
    findings
}

fn callback_jsx_elements<'a>(callback: Node<'a>) -> Vec<Node<'a>> {
    let Some(body) = callback.child_by_field_name("body") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut pending = vec![body];
    while let Some(current) = pending.pop() {
        if JSX_OPENING_KINDS.contains(&current.kind()) {
            out.push(current);
        }
        if current != body && FUNCTION_KINDS.contains(&current.kind()) {
            continue;
        }
        if current.named_child_count() > 0 {
            let mut children = named_children(current);
            children.reverse();
            pending.extend(children);
        }
    }
    out
}

fn callback_findings(parsed: &ParsedFile, callback: Node<'_>, index_name: &str) -> Vec<Finding> {
    let mut findings = Vec::new();
    for element in callback_jsx_elements(callback) {
        if index_key_value(parsed, jsx_attr(parsed, element, "key"), index_name) {
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(element),
                CHECK_ID,
                Severity::Error,
                format!("uses array index '{index_name}' as React key; {KEY_FIX}"),
            ));
        }
    }
    findings
}

fn index_key_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(callback) = map_callback(parsed, call) else {
            continue;
        };
        let Some(index_name) = second_param_name(parsed, callback) else {
            continue;
        };
        findings.extend(callback_findings(parsed, callback, index_name));
    }
    findings
}

pub fn check_index_keys(parsed: &ParsedFile) -> Vec<Finding> {
    let text = &parsed.text;
    let context = ScriptContext::new(parsed);
    if !is_eligible(parsed, JSX_LANGUAGES, false) || !text.contains("key") || !text.contains('<') || !context.has_jsx()
    {
        return Vec::new();
    }
    let mut findings = Vec::new();
    if text.contains(".map") {
        findings.extend(index_key_findings(parsed));
    }
    findings.extend(random_key_findings(parsed, &context));
    if findings.len() > 1 {
        findings.sort_by_key(|finding| finding.line);
    }
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Array Index as React Key",
    summary: "Passing the second .map() callback parameter (array index) directly as a JSX key prop in TSX/JSX.",
    languages: CheckLanguages::ScriptOnly,
    run: check_index_keys,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::boundaries::frontend_a::common::tests::parse;
    use crate::syntax::Language;

    fn lines(findings: &[Finding]) -> Vec<(usize, Severity)> {
        findings
            .iter()
            .map(|finding| (finding.line, finding.severity))
            .collect()
    }

    #[test]
    fn flags_array_index_as_react_key_and_allows_item_id() {
        let source = "interface Item { id: string; label: string }\nexport function List({ items }: { items: Item[] }) {\n  return (\n    <ul>\n      {items.map((item, idx) => <li key={idx}>{item.label}</li>)}\n      {items.map((item, idx) => <li key={item.id}>{idx}</li>)}\n    </ul>\n  );\n}\n";
        let findings = check_index_keys(&parse("List.tsx", Language::Tsx, source));
        assert_eq!(lines(&findings), [(5, Severity::Error)]);
        assert_eq!(
            findings[0].message,
            "uses array index 'idx' as React key; use a stable unique identifier from the item instead of the array index"
        );
    }

    #[test]
    fn flags_js_default_index_parameter_as_react_key() {
        let source = "export function List({ items }) {\n  return <ul>{items.map((item, i = 0) => <li key={i}>{item}</li>)}</ul>;\n}\n";
        assert_eq!(
            lines(&check_index_keys(&parse("List.js", Language::JavaScript, source))),
            [(2, Severity::Error)]
        );
    }

    #[test]
    fn flags_template_and_stringified_index_keys() {
        let source = "export const List = ({ items }: { items: string[] }) => (\n  <ul>\n    {items.map((item, index) => <li key={`i-${index}`}>{item}</li>)}\n    {items.map((item, index) => <li key={String(index)}>{item}</li>)}\n    {items.map((item, index) => <li key={`${index}-${item}`}>{item}</li>)}\n  </ul>\n);\n";
        assert_eq!(
            lines(&check_index_keys(&parse("List.tsx", Language::Tsx, source))),
            [(3, Severity::Error), (4, Severity::Error)]
        );
    }

    #[test]
    fn flags_random_timestamp_keys() {
        let source = "export const List = ({ items }: { items: string[] }) => (\n  <ul>\n    {items.map((item) => <li key={Math.random()}>{item}</li>)}\n    <li key={crypto.randomUUID()} />\n    <li key={Date.now()} />\n  </ul>\n);\n";
        let findings = check_index_keys(&parse("List.tsx", Language::Tsx, source));
        assert_eq!(
            lines(&findings),
            [(3, Severity::Error), (4, Severity::Error), (5, Severity::Error),]
        );
        assert!(
            findings[0]
                .message
                .contains("random/timestamp React key 'Math.random()'")
        );
    }

    #[test]
    fn ignores_typescript_without_jsx_and_non_map_keys() {
        let source = "export function keys(items: string[]): string[] {\n  return items.map((item) => item);\n}\n";
        assert!(check_index_keys(&parse("keys.ts", Language::TypeScript, source)).is_empty());
        let plain = "export const List = ({ items }: { items: string[] }) => (\n  <ul>{items.map((item) => <li key={item}>{item}</li>)}</ul>\n);\n";
        assert!(check_index_keys(&parse("List.tsx", Language::Tsx, plain)).is_empty());
    }
}
