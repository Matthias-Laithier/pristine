use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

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
pub const SUMMARY: &str = concat!(
    "Type checker escape hatches: Python Any in annotations and bare type: ignore or pyright: ignore (error), ",
    "typing.cast (warning); TypeScript any, @ts-ignore, and @ts-nocheck (error), and non-null assertions and ",
    "double assertions through unknown (warning). Declaration files are skipped."
);

static SCRIPT_SUPPRESSION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:^|//|/\*)\s*(?P<directive>@ts-(?:ignore|nocheck))\b").ok());
static PYTHON_SUPPRESSION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:^|#)\s*(?P<directive>(?:type|pyright):\s*ignore)\b").ok());

pub(super) fn escape_finding(
    parsed: &ParsedFile,
    node: Node<'_>,
    severity: Severity,
    message: impl Into<String>,
) -> Finding {
    Finding::code(parsed.path.clone(), line_of(node), CHECK_ID, severity, message)
}

fn directive<'a>(regex: &LazyLock<Option<Regex>>, comment: &'a str, skip_coded: bool) -> Option<&'a str> {
    regex.as_ref()?.captures_iter(comment).find_map(|captures| {
        let whole = captures.get(0)?;
        if skip_coded && comment[whole.end()..].starts_with('[') {
            return None;
        }
        captures.name("directive").map(|directive| directive.as_str())
    })
}

pub(super) fn suppression_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let python = parsed.language == Language::Python;
    let may_suppress = if python {
        parsed.text.contains("ignore")
    } else {
        parsed.text.contains("@ts-ignore") || parsed.text.contains("@ts-nocheck")
    };
    if !may_suppress {
        return Vec::new();
    }
    parsed
        .comments()
        .into_iter()
        .filter_map(|comment| {
            let regex = if python {
                &PYTHON_SUPPRESSION
            } else {
                &SCRIPT_SUPPRESSION
            };
            let directive = directive(regex, &comment.text, python)?;
            Some(Finding::code(
                parsed.path.clone(),
                comment.line,
                CHECK_ID,
                Severity::Error,
                format!("'{directive}' without an error code; {SUPPRESSION_FIX}"),
            ))
        })
        .collect()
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
    node.is_some_and(|node| {
        REFERENCE_KINDS.contains(&node.kind())
            && !node.parent().is_some_and(|parent| parent.kind() == "attribute")
            && targets.contains(parsed.node_text(node))
    })
}

fn annotation_findings(
    parsed: &ParsedFile,
    annotation: Node<'_>,
    targets: &FxHashSet<String>,
    seen: &mut FxHashSet<usize>,
) -> Vec<Finding> {
    subtree_nodes(annotation)
        .into_iter()
        .filter(|inner| is_target_ref(parsed, Some(*inner), targets) && seen.insert(inner.start_byte()))
        .map(|inner| {
            escape_finding(
                parsed,
                inner,
                Severity::Error,
                format!("'{}' in an annotation; {ANY_FIX}", parsed.node_text(inner)),
            )
        })
        .collect()
}

fn python_any_findings(parsed: &ParsedFile, targets: &FxHashSet<String>) -> Vec<Finding> {
    let mut seen = FxHashSet::default();
    parsed
        .nodes_of(&["type"])
        .into_iter()
        .filter(|annotation| {
            let text = parsed.node_text(*annotation);
            targets.iter().any(|target| text.contains(target.as_str()))
        })
        .flat_map(|annotation| annotation_findings(parsed, annotation, targets, &mut seen))
        .collect()
}

fn python_cast_findings(parsed: &ParsedFile, targets: &FxHashSet<String>) -> Vec<Finding> {
    parsed
        .nodes_of(&["call"])
        .into_iter()
        .filter(|node| is_target_ref(parsed, node.child_by_field_name("function"), targets))
        .map(|node| {
            escape_finding(
                parsed,
                node,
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
    let any_targets = bound_targets(&bindings, ANY_NAMES, "Any");
    let cast_targets = bound_targets(&bindings, CAST_NAMES, "cast");
    let mut findings = if any_targets.is_empty() {
        Vec::new()
    } else {
        python_any_findings(parsed, &any_targets)
    };
    if !cast_targets.is_empty() {
        findings.extend(python_cast_findings(parsed, &cast_targets));
    }
    findings
}
