use memchr::memmem;
use tree_sitter::Node;

use super::{
    Errors, MAX_ELEMENTS, MAX_LENGTH, for_each_line, long_line_length, ordered_findings, record_element_count,
    scan_line_flags,
};
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::Finding;
use crate::syntax::{COMMENT_KINDS, Language, ParsedFile, is_rust_test_attribute, kind_id_for, line_of};

pub(super) const RUST_KINDS: &[&str] = &[
    "attribute_item",
    "inner_attribute_item",
    "raw_string_literal",
    "string_literal",
    "array_expression",
    "macro_invocation",
];

#[derive(Clone, Copy)]
struct RustKindIds {
    attr: u16,
    inner_attr: u16,
    raw_string: u16,
    string: u16,
    array: u16,
    macro_inv: u16,
}

impl RustKindIds {
    fn new() -> Self {
        let lang = Language::Rust;
        Self {
            attr: kind_id_for(lang, "attribute_item"),
            inner_attr: kind_id_for(lang, "inner_attribute_item"),
            raw_string: kind_id_for(lang, "raw_string_literal"),
            string: kind_id_for(lang, "string_literal"),
            array: kind_id_for(lang, "array_expression"),
            macro_inv: kind_id_for(lang, "macro_invocation"),
        }
    }
}

fn attribute_target(attribute: Node<'_>) -> Option<Node<'_>> {
    if attribute.kind() == "inner_attribute_item" {
        return attribute.parent();
    }
    std::iter::successors(attribute.next_named_sibling(), |next| next.next_named_sibling()).find(|next| {
        !matches!(
            next.kind(),
            "attribute_item" | "line_comment" | "block_comment" | "doc_comment"
        )
    })
}

fn overlaps(start: usize, end: usize, ranges: &[(usize, usize)]) -> bool {
    ranges
        .iter()
        .any(|(range_start, range_end)| start < *range_end && *range_start < end)
}

fn array_elements(literal: Node<'_>) -> usize {
    let mut cursor = literal.walk();
    literal
        .named_children(&mut cursor)
        .filter(|child| child.kind() != "attribute_item" && !COMMENT_KINDS.contains(&child.kind()))
        .count()
}

fn vec_macro<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    let name = parsed.text_of(call.child_by_field_name("macro"))?;
    (name == "vec" || name.ends_with("::vec")).then_some(name)
}

fn vec_elements(tree: Node<'_>) -> usize {
    let mut commas = 0usize;
    let mut trailing = false;
    let mut cursor = tree.walk();
    let count = usize::try_from(tree.child_count().saturating_sub(1)).unwrap_or(0);
    for child in tree.children(&mut cursor).take(count) {
        trailing = child.kind() == ",";
        commas += usize::from(trailing);
    }
    commas + usize::from(!trailing)
}

fn find_token_tree<'a>(call: Node<'a>) -> Option<Node<'a>> {
    let mut cursor = call.walk();
    call.named_children(&mut cursor)
        .find(|child| child.kind() == "token_tree")
}

struct RustVisitor {
    ids: RustKindIds,
    long_line: bool,
    check_tests: bool,
    check_strings: bool,
    check_arrays: bool,
    check_vecs: bool,
    test_ranges: Vec<(usize, usize)>,
    string_ranges: Vec<(usize, usize)>,
    dense_hits: Vec<(usize, usize, usize, usize)>,
}

impl RustVisitor {
    fn visit_vec_macro(&mut self, parsed: &ParsedFile, call: Node<'_>) {
        if vec_macro(parsed, call).is_none() {
            return;
        }
        let Some(tree) = find_token_tree(call) else {
            return;
        };
        let elements = vec_elements(tree);
        if elements > MAX_ELEMENTS {
            self.dense_hits
                .push((call.start_byte(), call.end_byte(), line_of(call), elements));
        }
    }
}

impl<'a> FileVisitor<'a> for RustVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let id = node.kind_id();
        if self.check_tests && (id == self.ids.attr || id == self.ids.inner_attr) {
            if is_rust_test_attribute(parsed.node_text(node))
                && let Some(target) = attribute_target(node)
            {
                self.test_ranges.push((target.start_byte(), target.end_byte()));
            }
        } else if self.check_strings
            && (id == self.ids.raw_string
                || (id == self.ids.string && node.start_position().row != node.end_position().row))
        {
            self.string_ranges.push((node.start_byte(), node.end_byte()));
        } else if self.check_arrays && id == self.ids.array && node.start_position().row == node.end_position().row {
            let elements = array_elements(node);
            if elements > MAX_ELEMENTS {
                self.dense_hits
                    .push((node.start_byte(), node.end_byte(), line_of(node), elements));
            }
        } else if self.check_vecs && id == self.ids.macro_inv && node.start_position().row == node.end_position().row {
            self.visit_vec_macro(parsed, node);
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        let mut errors = Errors::default();
        if self.long_line {
            let mut excluded = self.test_ranges.clone();
            excluded.extend(self.string_ranges);
            record_long_lines(parsed, &excluded, &mut errors);
        }
        for (start, end, line, elements) in self.dense_hits {
            if !overlaps(start, end, &self.test_ranges) {
                record_element_count(&mut errors, line, elements);
            }
        }
        out.extend(ordered_findings(parsed, errors));
    }
}

fn record_long_lines(parsed: &ParsedFile, excluded: &[(usize, usize)], errors: &mut Errors) {
    for_each_line(&parsed.text, |line, start, text| {
        if let Some(length) = long_line_length(text)
            && !overlaps(start, start + text.len(), excluded)
        {
            errors.insert(
                line,
                format!("Rust line has {length} characters (limit {MAX_LENGTH}); split it across lines"),
            );
        }
    });
}

pub(super) fn start_rust<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let (long_line, dense) = scan_line_flags(&parsed.text);
    if !long_line && !dense {
        return None;
    }
    let bytes = parsed.bytes();
    Some(Box::new(RustVisitor {
        ids: RustKindIds::new(),
        long_line,
        check_tests: memmem::find(bytes, b"test").is_some() || memmem::find(bytes, b"quickcheck").is_some(),
        check_strings: long_line && memchr::memchr(b'"', bytes).is_some(),
        check_arrays: dense && memchr::memchr(b'[', bytes).is_some(),
        check_vecs: dense && memmem::find(bytes, b"vec").is_some(),
        test_ranges: Vec::new(),
        string_ranges: Vec::new(),
        dense_hits: Vec::new(),
    }))
}
