use super::utilities::{bracket_findings, conflict_group, split_variant, warn};
use super::{
    CLASS_CONTEXT_STOPS, CLASS_HELPER_NAMES, Finding, FxHashMap, FxHashSet, MIN_PAIR, Node, ParsedFile,
    SCRIPT_LANGUAGES_SET, STATIC_STYLE_PROPS, in_class_context, is_eligible, is_static_template, line_of,
    named_children,
};
fn token_parts(token: &str) -> (&str, &str) {
    if token.contains(':') && token.contains('[') {
        return split_variant(token);
    }
    match token.rsplit_once(':') {
        Some((head, tail)) => (&token[..head.len() + 1], tail),
        None => ("", token),
    }
}

fn important_finding(path: &str, line: usize, token: &str, utility: &str) -> Option<Finding> {
    let has_bang = utility.contains('!');
    (has_bang && utility.len() > 1 && (utility.starts_with('!') || utility.ends_with('!'))).then(|| {
        warn(
            path,
            line,
            format!("Tailwind !important override '{token}'; fix specificity or variants"),
        )
    })
}

fn conflict_finding<'a>(
    path: &str,
    line: usize,
    token: &'a str,
    variant: &'a str,
    utility: &'a str,
    seen: &mut FxHashMap<(&'a str, &'static str), &'a str>,
    reported: &mut FxHashSet<(&'a str, &'static str)>,
) -> Option<Finding> {
    let group = conflict_group(utility)?;
    let key = (variant, group);
    match seen.entry(key) {
        std::collections::hash_map::Entry::Vacant(entry) => {
            entry.insert(token);
            None
        }
        std::collections::hash_map::Entry::Occupied(entry) => {
            let first = *entry.get();
            reported.insert(key).then(|| {
                warn(
                    path,
                    line,
                    format!("conflicting Tailwind utilities '{first}' and '{token}' in same literal"),
                )
            })
        }
    }
}

fn token_findings(path: &str, line: usize, tokens: &[&str]) -> Vec<Finding> {
    let mut seen: FxHashMap<(&str, &'static str), &str> = FxHashMap::default();
    let mut reported: FxHashSet<(&str, &'static str)> = FxHashSet::default();
    let check_conflicts = tokens.len() >= MIN_PAIR;
    let mut out = Vec::new();
    for &token in tokens {
        let (variant, utility) = token_parts(token);
        if token.contains('[') {
            bracket_findings(path, line, token, utility, &mut out);
        }
        if let Some(finding) = important_finding(path, line, token, utility) {
            out.push(finding);
        }
        if !check_conflicts {
            continue;
        }
        let clean = if utility.contains('!') {
            utility.trim_matches('!')
        } else {
            utility
        };
        if let Some(finding) = conflict_finding(path, line, token, variant, clean, &mut seen, &mut reported) {
            out.push(finding);
        }
    }
    out
}

fn class_literal_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut out = Vec::new();
    for node in parsed.nodes_of(&["string", "template_string"]) {
        if node.kind() == "template_string" && !is_static_template(node) {
            continue;
        }
        let raw = parsed.node_text(node);
        if raw.len() < MIN_PAIR {
            continue;
        }
        let Some(inner) = raw.get(1..raw.len().saturating_sub(1)) else {
            continue;
        };
        let tokens: Vec<&str> = inner.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        if tokens.len() == 1 && !tokens[0].contains('[') && !tokens[0].contains('!') {
            continue;
        }
        if in_class_context(parsed, node, CLASS_CONTEXT_STOPS) {
            out.extend(token_findings(&parsed.path, line_of(node), &tokens));
        }
    }
    out
}
fn is_static_style_value(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    if node.kind() == "string" || (node.kind() == "template_string" && is_static_template(node)) {
        let text = parsed.node_text(node);
        let inner = text.get(1..text.len().saturating_sub(1)).unwrap_or("");
        return !inner.trim().to_lowercase().starts_with("var(--");
    }
    let argument = if node.kind() == "unary_expression" {
        node.child_by_field_name("argument")
    } else {
        None
    };
    let is_number = argument.is_some_and(|arg| arg.kind() == "number")
        && node
            .child_by_field_name("operator")
            .map(|operator| parsed.node_text(operator))
            .is_some_and(|operator| operator == "-" || operator == "+");
    node.kind() == "number" || is_number
}

fn style_pair_finding(parsed: &ParsedFile, pair: Node<'_>) -> Option<Finding> {
    let key = if pair.kind() == "pair" {
        pair.child_by_field_name("key")
            .map(|key| parsed.node_text(key).trim_matches(['"', '\'']))
            .unwrap_or("")
    } else {
        ""
    };
    if STATIC_STYLE_PROPS.contains(key) && is_static_style_value(parsed, pair.child_by_field_name("value")) {
        return Some(warn(
            &parsed.path,
            line_of(pair),
            format!("static inline style '{key}'; use Tailwind utilities or CSS variables"),
        ));
    }
    None
}

fn inline_style_object<'a>(parsed: &ParsedFile, attribute: Node<'a>) -> Option<Node<'a>> {
    if attribute.named_child_count() < MIN_PAIR {
        return None;
    }
    let name = attribute.named_child(0)?;
    if parsed.node_text(name) != "style" {
        return None;
    }
    let expression = attribute.named_child(1)?;
    if expression.kind() != "jsx_expression" || expression.named_child_count() == 0 {
        return None;
    }
    let object = expression.named_child(0)?;
    (object.kind() == "object").then_some(object)
}

fn inline_style_findings(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["jsx_attribute"])
        .into_iter()
        .filter_map(|attribute| inline_style_object(parsed, attribute))
        .flat_map(|object| named_children(object))
        .filter_map(|pair| style_pair_finding(parsed, pair))
        .collect()
}

pub fn check_tailwind_tokens(parsed: &ParsedFile) -> Vec<Finding> {
    if !is_eligible(parsed, SCRIPT_LANGUAGES_SET, true) {
        return Vec::new();
    }
    let text = &parsed.text;
    let mut findings = Vec::new();
    if text.contains("className") || CLASS_HELPER_NAMES.iter().any(|name| text.contains(name)) {
        findings.extend(class_literal_findings(parsed));
    }
    if parsed.has_kind("jsx_attribute") && text.contains("style") {
        findings.extend(inline_style_findings(parsed));
    }
    findings
}
