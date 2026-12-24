mod contract;
#[cfg(test)]
mod tests;

pub use contract::{
    ANY_FIX, ASSERTION_FIX, ASSERTION_KINDS, ASSERTION_PART_COUNT, CAST_FIX, CHECK_ID, DECLARATION_SUFFIXES,
    SCRIPT_LANGUAGES, SUMMARY, UNKNOWN_COMPOSITES, python_escapes,
};

use tree_sitter::Node;

use crate::checks::core::values::last_named_child;
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, named_children};
use contract::{escape_finding, suppression_findings};

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Type Checker Escapes",
    summary: SUMMARY,
    languages: CheckLanguages::PythonAndTypeScript,
    run,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

fn assertion_parts(node: Node<'_>) -> Option<(Node<'_>, Node<'_>)> {
    if node.named_child_count() < ASSERTION_PART_COUNT {
        return None;
    }
    let first = node.named_child(0);
    let last = last_named_child(node);
    let (mut expression, target) = if node.kind() == "type_assertion" {
        (last, first.and_then(|type_node| type_node.named_child(0)))
    } else {
        (first, last)
    };
    while let Some(current) = expression
        && current.kind() == "parenthesized_expression"
    {
        expression = current.named_child(0);
    }
    Some((expression?, target?))
}

fn remains_unknown(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node.kind() == "predefined_type" {
        return parsed.node_text(node) == "unknown";
    }
    if !UNKNOWN_COMPOSITES.contains(&node.kind()) {
        return false;
    }
    let children = named_children(node);
    if node.kind() == "union_type" {
        children.into_iter().any(|child| remains_unknown(parsed, child))
    } else {
        !children.is_empty() && children.into_iter().all(|child| remains_unknown(parsed, child))
    }
}

fn double_assertion_through_unknown(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if !ASSERTION_KINDS.contains(&node.kind()) {
        return false;
    }
    let Some((expression, target)) = assertion_parts(node) else {
        return false;
    };
    if !ASSERTION_KINDS.contains(&expression.kind()) {
        return false;
    }
    let Some((_, intermediate)) = assertion_parts(expression) else {
        return false;
    };
    remains_unknown(parsed, intermediate) && !remains_unknown(parsed, target)
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$'
}

fn has_keyword(text: &str, keyword: &str) -> bool {
    let bytes = text.as_bytes();
    let len = keyword.len();
    text.match_indices(keyword).any(|(start, _)| {
        let before_ok = start == 0 || !is_ident_byte(bytes[start - 1]);
        let end = start + len;
        let after_ok = end == bytes.len() || !is_ident_byte(bytes[end]);
        before_ok && after_ok
    })
}

fn push_any_findings(parsed: &ParsedFile, out: &mut Vec<Finding>) {
    if !has_keyword(&parsed.text, "any") {
        return;
    }
    out.extend(
        parsed
            .nodes_of(&["predefined_type"])
            .into_iter()
            .filter(|node| parsed.node_text(*node) == "any")
            .map(|node| escape_finding(parsed, node, Severity::Error, format!("'any' type; {ANY_FIX}"))),
    );
}

fn push_non_null_findings(parsed: &ParsedFile, out: &mut Vec<Finding>) {
    if !parsed.text.contains('!') {
        return;
    }
    out.extend(parsed.nodes_of(&["non_null_expression"]).into_iter().map(|node| {
        escape_finding(
            parsed,
            node,
            Severity::Warning,
            format!("non-null assertion '{}'; {ASSERTION_FIX}", parsed.node_text(node)),
        )
    }));
}

fn push_double_assertion_findings(parsed: &ParsedFile, out: &mut Vec<Finding>) {
    let text = parsed.text.as_str();
    if !has_keyword(text, "unknown") {
        return;
    }
    let has_as = has_keyword(text, "as");
    let has_angle = text.contains('<');
    let kinds: &[&str] = match (has_as, has_angle) {
        (true, true) => ASSERTION_KINDS,
        (true, false) => &["as_expression"],
        (false, true) => &["type_assertion"],
        (false, false) => return,
    };
    out.extend(
        parsed
            .nodes_of(kinds)
            .into_iter()
            .filter(|node| double_assertion_through_unknown(parsed, *node))
            .map(|node| {
                escape_finding(
                    parsed,
                    node,
                    Severity::Warning,
                    format!("double assertion through 'unknown' asserts a type the checker cannot verify; {CAST_FIX}"),
                )
            }),
    );
}

pub fn script_escapes(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    push_any_findings(parsed, &mut findings);
    push_non_null_findings(parsed, &mut findings);
    push_double_assertion_findings(parsed, &mut findings);
    findings
}

fn is_declaration_file(path: &str) -> bool {
    DECLARATION_SUFFIXES.iter().any(|suffix| path.ends_with(suffix))
}

pub fn run(parsed: &ParsedFile) -> Vec<Finding> {
    if is_declaration_file(&parsed.path) {
        return Vec::new();
    }
    let text = parsed.text.as_str();
    let may_escape = if parsed.language == Language::Python {
        !parsed.is_ascii()
            || text.contains("ignore")
            || (text.contains("typing") && (text.contains("Any") || text.contains("cast")))
    } else {
        SCRIPT_LANGUAGES.contains(&parsed.language)
            && (has_keyword(text, "any")
                || text.contains('!')
                || has_keyword(text, "unknown")
                || text.contains("@ts-ignore")
                || text.contains("@ts-nocheck"))
    };
    if !may_escape {
        return Vec::new();
    }
    let mut findings = if parsed.language == Language::Python {
        python_escapes(parsed)
    } else {
        script_escapes(parsed)
    };
    findings.extend(suppression_findings(parsed));
    findings
}
