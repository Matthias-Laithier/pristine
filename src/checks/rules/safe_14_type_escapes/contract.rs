use std::collections::HashMap;
use std::num::NonZeroU16;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::fields::child_by_field_id;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::{ParsedFile, line_of};

pub const CHECK_ID: &str = "SAFE-14";
pub const TYPING_MODULES: &[&str] = &["typing", "typing_extensions"];
pub const ANY_NAMES: &[&str] = &["typing.Any", "typing_extensions.Any"];
pub const CAST_NAMES: &[&str] = &["typing.cast", "typing_extensions.cast"];
pub const REFERENCE_KINDS: &[&str] = &["identifier", "attribute"];
pub const ASSERTION_PART_COUNT: usize = 2;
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

pub(super) fn escape_finding(
    parsed: &ParsedFile,
    node: Node<'_>,
    severity: Severity,
    message: impl Into<String>,
) -> Finding {
    Finding::code(parsed.path.clone(), line_of(node), CHECK_ID, severity, message)
}

pub(super) fn bound_targets(bindings: &HashMap<String, String>, names: &[&str], attr: &str) -> FxHashSet<String> {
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
            && targets.contains(parsed.node_text(node))
            && !node.parent().is_some_and(|parent| parent.kind() == "attribute")
    })
}

pub(super) fn push_annotation_findings(
    parsed: &ParsedFile,
    annotation: Node<'_>,
    targets: &FxHashSet<String>,
    seen: &mut FxHashSet<usize>,
    out: &mut Vec<Finding>,
) {
    let text = parsed.node_text(annotation);
    if !targets.iter().any(|target| text.contains(target.as_str())) {
        return;
    }
    out.extend(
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
            }),
    );
}

pub(super) fn cast_finding(
    parsed: &ParsedFile,
    node: Node<'_>,
    targets: &FxHashSet<String>,
    func_field: Option<NonZeroU16>,
) -> Option<Finding> {
    if !is_target_ref(parsed, child_by_field_id(node, func_field), targets) {
        return None;
    }
    Some(escape_finding(
        parsed,
        node,
        Severity::Warning,
        format!("'cast' asserts a type the checker cannot verify; {CAST_FIX}"),
    ))
}
