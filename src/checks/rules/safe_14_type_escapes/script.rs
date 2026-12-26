use tree_sitter::Node;

use super::contract::{ANY_FIX, ASSERTION_FIX, ASSERTION_PART_COUNT, CAST_FIX, escape_finding};
use super::suppressions::comment_suppression_finding;
use crate::checks::core::values::{has_keyword, last_named_child};
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, kind_id_for, named_children};

pub(super) const SCRIPT_VISITOR_KINDS: &[&str] = &[
    "predefined_type",
    "non_null_expression",
    "as_expression",
    "type_assertion",
    "comment",
];

#[derive(Clone, Copy)]
struct ScriptKindIds {
    predefined_type: u16,
    non_null: u16,
    as_expr: u16,
    type_assertion: u16,
    paren_expr: u16,
    paren_type: u16,
    union_type: u16,
    intersection_type: u16,
    comment: u16,
}

impl ScriptKindIds {
    fn for_language(language: Language) -> Self {
        Self {
            predefined_type: kind_id_for(language, "predefined_type"),
            non_null: kind_id_for(language, "non_null_expression"),
            as_expr: kind_id_for(language, "as_expression"),
            type_assertion: kind_id_for(language, "type_assertion"),
            paren_expr: kind_id_for(language, "parenthesized_expression"),
            paren_type: kind_id_for(language, "parenthesized_type"),
            union_type: kind_id_for(language, "union_type"),
            intersection_type: kind_id_for(language, "intersection_type"),
            comment: kind_id_for(language, "comment"),
        }
    }

    fn is_assertion(self, id: u16) -> bool {
        id == self.as_expr || id == self.type_assertion
    }

    fn is_unknown_composite(self, id: u16) -> bool {
        id == self.paren_type || id == self.union_type || id == self.intersection_type
    }
}

fn assertion_parts(ids: ScriptKindIds, node: Node<'_>) -> Option<(Node<'_>, Node<'_>)> {
    if node.named_child_count() < ASSERTION_PART_COUNT {
        return None;
    }
    let (first, last) = (node.named_child(0), last_named_child(node));
    let (mut expr, target) = if node.kind_id() == ids.type_assertion {
        (last, first.and_then(|type_node| type_node.named_child(0)))
    } else {
        (first, last)
    };
    while let Some(current) = expr
        && current.kind_id() == ids.paren_expr
    {
        expr = current.named_child(0);
    }
    Some((expr?, target?))
}

fn remains_unknown(parsed: &ParsedFile, ids: ScriptKindIds, node: Node<'_>) -> bool {
    let id = node.kind_id();
    if id == ids.predefined_type {
        return parsed.node_text(node) == "unknown";
    }
    if !ids.is_unknown_composite(id) {
        return false;
    }
    let children = named_children(node);
    if id == ids.union_type {
        children.into_iter().any(|child| remains_unknown(parsed, ids, child))
    } else {
        !children.is_empty() && children.into_iter().all(|child| remains_unknown(parsed, ids, child))
    }
}

fn double_assertion_through_unknown(parsed: &ParsedFile, ids: ScriptKindIds, node: Node<'_>) -> bool {
    let (Some((expr, target)), true) = (assertion_parts(ids, node), ids.is_assertion(node.kind_id())) else {
        return false;
    };
    let (Some((_, intermediate)), true) = (assertion_parts(ids, expr), ids.is_assertion(expr.kind_id())) else {
        return false;
    };
    remains_unknown(parsed, ids, intermediate) && !remains_unknown(parsed, ids, target)
}

pub(super) struct ScriptVisitor {
    ids: ScriptKindIds,
    check_any: bool,
    check_non_null: bool,
    check_as: bool,
    check_angle: bool,
    check_comments: bool,
    any_findings: Vec<Finding>,
    non_null_findings: Vec<Finding>,
    double_findings: Vec<Finding>,
    suppressions: Vec<Finding>,
}

impl ScriptVisitor {
    fn visit_assertion(&mut self, parsed: &ParsedFile, node: Node<'_>) {
        if double_assertion_through_unknown(parsed, self.ids, node) {
            let message =
                format!("double assertion through 'unknown' asserts a type the checker cannot verify; {CAST_FIX}");
            self.double_findings
                .push(escape_finding(parsed, node, Severity::Warning, message));
        }
    }

    fn visit_any(&mut self, parsed: &ParsedFile, node: Node<'_>) {
        if self.check_any && parsed.node_text(node) == "any" {
            let message = format!("'any' type; {ANY_FIX}");
            self.any_findings
                .push(escape_finding(parsed, node, Severity::Error, message));
        }
    }

    fn visit_non_null(&mut self, parsed: &ParsedFile, node: Node<'_>) {
        if self.check_non_null {
            let message = format!("non-null assertion '{}'; {ASSERTION_FIX}", parsed.node_text(node));
            self.non_null_findings
                .push(escape_finding(parsed, node, Severity::Warning, message));
        }
    }
}

impl<'a> FileVisitor<'a> for ScriptVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let id = node.kind_id();
        if id == self.ids.predefined_type {
            self.visit_any(parsed, node);
        } else if id == self.ids.non_null {
            self.visit_non_null(parsed, node);
        } else if (id == self.ids.as_expr && self.check_as) || (id == self.ids.type_assertion && self.check_angle) {
            self.visit_assertion(parsed, node);
        } else if id == self.ids.comment && self.check_comments {
            self.suppressions
                .extend(comment_suppression_finding(parsed, node, false));
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.any_findings);
        out.extend(self.non_null_findings);
        out.extend(self.double_findings);
        out.extend(self.suppressions);
    }
}

pub(super) fn start_script_visitor<'a>(
    parsed: &'a ParsedFile,
    include_comments: bool,
) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let text = parsed.text.as_str();
    let check_any = has_keyword(text, "any");
    let check_non_null = text.contains('!');
    let has_unknown = has_keyword(text, "unknown");
    let check_as = has_unknown && has_keyword(text, "as");
    let check_angle = has_unknown && text.contains('<');
    let check_comments = include_comments && (text.contains("@ts-ignore") || text.contains("@ts-nocheck"));
    if !(check_any || check_non_null || check_as || check_angle || check_comments) {
        return None;
    }
    Some(Box::new(ScriptVisitor {
        ids: ScriptKindIds::for_language(parsed.language),
        check_any,
        check_non_null,
        check_as,
        check_angle,
        check_comments,
        any_findings: Vec::new(),
        non_null_findings: Vec::new(),
        double_findings: Vec::new(),
        suppressions: Vec::new(),
    }))
}
