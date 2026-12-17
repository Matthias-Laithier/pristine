//! SAFE-14: type checker escape hatches.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::{Language, ParsedFile, line_of};

pub const CHECK_ID: &str = "SAFE-14";
pub const SCRIPT_LANGUAGES: &[Language] = &[Language::TypeScript, Language::Tsx];
pub const TYPING_MODULES: &[&str] = &["typing", "typing_extensions"];
pub const ANY_NAMES: &[&str] = &["typing.Any", "typing_extensions.Any"];
pub const CAST_NAMES: &[&str] = &["typing.cast", "typing_extensions.cast"];
pub const REFERENCE_KINDS: &[&str] = &["identifier", "attribute"];
pub const ASSERTION_KINDS: &[&str] = &["as_expression", "type_assertion"];
pub const ASSERTION_PART_COUNT: usize = 2;
pub const UNKNOWN_COMPOSITES: &[&str] = &["parenthesized_type", "union_type", "intersection_type"];
pub const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
pub const ANY_FIX: &str = "annotate the real type, or 'object'/'unknown' narrowed by parsing — do NOT trade Any/any for cast, 'as unknown as T', or ignore pragmas";
pub const CAST_FIX: &str = "narrow with a runtime check, or parse the value";
pub const SUPPRESSION_FIX: &str =
    "fix the type error, or name its error code inside the service wrapping the untyped dependency";
pub const ASSERTION_FIX: &str = "narrow with an explicit check that handles the missing value";

pub const SUMMARY: &str = "Type checker escape hatches: Python Any in annotations and bare type: ignore or pyright: ignore (error), typing.cast (warning); TypeScript any, @ts-ignore, and @ts-nocheck (error), and non-null assertions and double assertions through unknown (warning). Declaration files are skipped.";

static SCRIPT_SUPPRESSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|//|/\*)\s*(?P<directive>@ts-(?:ignore|nocheck))\b").expect("valid script suppression regex")
});
static PYTHON_SUPPRESSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|#)\s*(?P<directive>(?:type|pyright):\s*ignore)\b").expect("valid python suppression regex")
});

fn is_declaration_file(path: &str) -> bool {
    DECLARATION_SUFFIXES.iter().any(|suffix| path.ends_with(suffix))
}

fn bound_targets(bindings: &HashMap<String, String>, names: &[&str], attr: &str) -> FxHashSet<String> {
    bindings
        .iter()
        .filter(|(_, target)| {
            let target = target.as_str();
            names.contains(&target) || TYPING_MODULES.contains(&target)
        })
        .map(|(local, target)| {
            if TYPING_MODULES.contains(&target.as_str()) {
                format!("{local}.{attr}")
            } else {
                local.clone()
            }
        })
        .collect()
}

fn is_target_ref(parsed: &ParsedFile, node: Option<Node<'_>>, targets: &FxHashSet<String>) -> bool {
    let Some(node) = node else {
        return false;
    };
    if !REFERENCE_KINDS.contains(&node.kind()) {
        return false;
    }
    if node.parent().is_some_and(|parent| parent.kind() == "attribute") {
        return false;
    }
    targets.contains(parsed.node_text(node))
}

fn python_any_findings(parsed: &ParsedFile, any_targets: &FxHashSet<String>) -> Vec<Finding> {
    let mut seen: FxHashSet<usize> = FxHashSet::default();
    let mut findings = Vec::new();
    for annotation in parsed.nodes_of(&["type"]) {
        let annotation_text = parsed.node_text(annotation);
        if !any_targets
            .iter()
            .any(|target| annotation_text.contains(target.as_str()))
        {
            continue;
        }
        for inner in subtree_nodes(annotation) {
            if !is_target_ref(parsed, Some(inner), any_targets) || !seen.insert(inner.start_byte()) {
                continue;
            }
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(inner),
                CHECK_ID,
                Severity::Error,
                format!("'{}' in an annotation; {ANY_FIX}", parsed.node_text(inner)),
            ));
        }
    }
    findings
}

fn python_cast_findings(parsed: &ParsedFile, cast_targets: &FxHashSet<String>) -> Vec<Finding> {
    parsed
        .nodes_of(&["call"])
        .into_iter()
        .filter(|node| is_target_ref(parsed, node.child_by_field_name("function"), cast_targets))
        .map(|node| {
            Finding::code(
                parsed.path.clone(),
                line_of(node),
                CHECK_ID,
                Severity::Warning,
                format!("'cast' asserts a type the checker cannot verify; {CAST_FIX}"),
            )
        })
        .collect()
}

pub fn python_escapes(parsed: &ParsedFile) -> Vec<Finding> {
    let text = parsed.text.as_str();
    if parsed.is_ascii() && (!text.contains("typing") || (!text.contains("Any") && !text.contains("cast"))) {
        return Vec::new();
    }
    let bindings = parsed.import_bindings();
    let mut findings = Vec::new();
    let any_targets = bound_targets(&bindings, ANY_NAMES, "Any");
    if !any_targets.is_empty()
        && (!parsed.is_ascii() || any_targets.iter().any(|target| text.contains(target.as_str())))
    {
        findings.extend(python_any_findings(parsed, &any_targets));
    }
    let cast_targets = bound_targets(&bindings, CAST_NAMES, "cast");
    if !cast_targets.is_empty()
        && (!parsed.is_ascii() || cast_targets.iter().any(|target| text.contains(target.as_str())))
    {
        findings.extend(python_cast_findings(parsed, &cast_targets));
    }
    findings
}

fn assertion_parts<'a>(node: Node<'a>) -> (Node<'a>, Node<'a>) {
    let first = node.named_child(0);
    let last = crate::checks::core::values::support::last_named_child(node);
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
    (
        expression.expect("assertion expression"),
        target.expect("assertion target"),
    )
}

fn remains_unknown(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let nodes = subtree_nodes(node);
    let mut results: FxHashMap<usize, bool> = FxHashMap::default();
    for &current in nodes.iter().rev() {
        let combined = if UNKNOWN_COMPOSITES.contains(&current.kind()) {
            let mut cursor = current.walk();
            let values: Vec<bool> = current
                .named_children(&mut cursor)
                .map(|child| results.get(&child.id()).copied().unwrap_or(false))
                .collect();
            if current.kind() == "union_type" {
                values.iter().any(|value| *value)
            } else {
                !values.is_empty() && values.iter().all(|value| *value)
            }
        } else {
            false
        };
        let unknown = combined || (current.kind() == "predefined_type" && parsed.node_text(current) == "unknown");
        results.insert(current.id(), unknown);
    }
    results.get(&node.id()).copied().unwrap_or(false)
}

fn double_assertion_through_unknown(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if !ASSERTION_KINDS.contains(&node.kind()) || node.named_child_count() < ASSERTION_PART_COUNT {
        return false;
    }
    let (expression, target) = assertion_parts(node);
    if !ASSERTION_KINDS.contains(&expression.kind()) || expression.named_child_count() < ASSERTION_PART_COUNT {
        return false;
    }
    let (_, intermediate) = assertion_parts(expression);
    remains_unknown(parsed, intermediate) && !remains_unknown(parsed, target)
}

pub fn script_escapes(parsed: &ParsedFile) -> Vec<Finding> {
    let text = parsed.text.as_str();
    let mut findings = Vec::new();
    if text.contains("any") {
        for node in parsed.nodes_of(&["predefined_type"]) {
            if parsed.node_text(node) == "any" {
                findings.push(Finding::code(
                    parsed.path.clone(),
                    line_of(node),
                    CHECK_ID,
                    Severity::Error,
                    format!("'any' type; {ANY_FIX}"),
                ));
            }
        }
    }
    if text.contains('!') {
        for node in parsed.nodes_of(&["non_null_expression"]) {
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(node),
                CHECK_ID,
                Severity::Warning,
                format!("non-null assertion '{}'; {ASSERTION_FIX}", parsed.node_text(node)),
            ));
        }
    }
    if text.contains("unknown") {
        for node in parsed.nodes_of(ASSERTION_KINDS) {
            if double_assertion_through_unknown(parsed, node) {
                findings.push(Finding::code(
                    parsed.path.clone(),
                    line_of(node),
                    CHECK_ID,
                    Severity::Warning,
                    format!("double assertion through 'unknown' asserts a type the checker cannot verify; {CAST_FIX}"),
                ));
            }
        }
    }
    findings
}

fn script_directive(comment: &str) -> Option<&str> {
    SCRIPT_SUPPRESSION
        .captures(comment)
        .and_then(|captures| captures.name("directive"))
        .map(|directive| directive.as_str())
}

fn python_directive(comment: &str) -> Option<&str> {
    PYTHON_SUPPRESSION.captures_iter(comment).find_map(|captures| {
        let whole = captures.get(0)?;
        if comment[whole.end()..].starts_with('[') {
            return None;
        }
        captures.name("directive").map(|directive| directive.as_str())
    })
}

fn suppression_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let python = parsed.language == Language::Python;
    let hint = if python { "ignore" } else { "@ts-" };
    if !parsed.text.contains(hint) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for comment in parsed.comments() {
        let directive = if python {
            python_directive(&comment.text)
        } else {
            script_directive(&comment.text)
        };
        if let Some(directive) = directive {
            findings.push(Finding::code(
                parsed.path.clone(),
                comment.line,
                CHECK_ID,
                Severity::Error,
                format!("'{directive}' without an error code; {SUPPRESSION_FIX}"),
            ));
        }
    }
    findings
}

pub fn check_type_escapes(parsed: &ParsedFile) -> Vec<Finding> {
    let supported = parsed.language == Language::Python || SCRIPT_LANGUAGES.contains(&parsed.language);
    if !supported || is_declaration_file(&parsed.path) {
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

pub fn may_escape_types(parsed: &ParsedFile) -> bool {
    let text = parsed.text.as_str();
    if parsed.language == Language::Python {
        return !parsed.is_ascii()
            || text.contains("ignore")
            || (text.contains("typing") && (text.contains("Any") || text.contains("cast")));
    }
    if SCRIPT_LANGUAGES.contains(&parsed.language) && !is_declaration_file(&parsed.path) {
        return text.contains("any") || text.contains('!') || text.contains("unknown") || text.contains("@ts-");
    }
    false
}

pub fn run(parsed: &ParsedFile) -> Vec<Finding> {
    if may_escape_types(parsed) {
        check_type_escapes(parsed)
    } else {
        Vec::new()
    }
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Type Checker Escapes",
    summary: SUMMARY,
    languages: CheckLanguages::All,
    run,
};
