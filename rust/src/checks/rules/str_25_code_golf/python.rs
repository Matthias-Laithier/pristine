use memchr::memmem;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::definitions::FileVisitor;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, kind_id_for};

use super::python_checks::{body_error, check_helper_params, collect_same_line, has_inline_code, literal_line_counts};
use super::{
    Errors, MAX_ELEMENTS, MAX_LENGTH, check_nested_ternary, for_each_line, line_finding, long_line_length,
    ordered_findings, record_element_count, scan_line_flags,
};

pub(super) const PYTHON_KINDS: &[&str] = &[
    "list",
    "tuple",
    "set",
    "dictionary",
    "module",
    "block",
    "conditional_expression",
    "function_definition",
];

#[derive(Clone, Copy)]
struct PyKindIds {
    list: u16,
    tuple: u16,
    set: u16,
    dictionary: u16,
    module: u16,
    block: u16,
    conditional: u16,
    function: u16,
}

impl PyKindIds {
    fn new() -> Self {
        let lang = Language::Python;
        Self {
            list: kind_id_for(lang, "list"),
            tuple: kind_id_for(lang, "tuple"),
            set: kind_id_for(lang, "set"),
            dictionary: kind_id_for(lang, "dictionary"),
            module: kind_id_for(lang, "module"),
            block: kind_id_for(lang, "block"),
            conditional: kind_id_for(lang, "conditional_expression"),
            function: kind_id_for(lang, "function_definition"),
        }
    }

    fn is_literal(self, id: u16) -> bool {
        id == self.list || id == self.tuple || id == self.set || id == self.dictionary
    }
}

struct PythonVisitor {
    ids: PyKindIds,
    dense: bool,
    check_blocks: bool,
    has_semicolon: bool,
    has_ellipsis: bool,
    stub_file: bool,
    check_ternary: bool,
    check_helpers: bool,
    errors: Errors,
    reported_packed: FxHashSet<usize>,
    reported_ternary: FxHashSet<usize>,
    packed: Vec<Finding>,
    ternaries: Vec<Finding>,
    helpers: Vec<Finding>,
}

fn py_ternary_in_branch(parent: Node<'_>, child: Node<'_>) -> Option<bool> {
    (parent.named_child_count() >= 3).then(|| parent.named_child(2) != Some(child))
}

impl PythonVisitor {
    fn visit_literal(&mut self, node: Node<'_>) {
        if node.named_child_count() <= MAX_ELEMENTS {
            return;
        }
        for (line, count) in literal_line_counts(node) {
            record_element_count(&mut self.errors, line, count);
        }
    }

    fn visit_block(&mut self, parsed: &ParsedFile, node: Node<'_>) {
        if let Some((line, message)) = body_error(parsed, node, self.has_ellipsis, self.stub_file) {
            self.reported_packed.insert(line);
            self.packed.push(line_finding(parsed, line, Severity::Error, message));
        }
        if self.has_semicolon {
            collect_same_line(parsed, node, &mut self.reported_packed, &mut self.packed);
        }
    }
}

impl<'a> FileVisitor<'a> for PythonVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let id = node.kind_id();
        if self.dense && self.ids.is_literal(id) {
            self.visit_literal(node);
        } else if self.check_blocks && (id == self.ids.module || id == self.ids.block) {
            self.visit_block(parsed, node);
        } else if self.check_ternary && id == self.ids.conditional {
            check_nested_ternary(
                parsed,
                node,
                "conditional_expression",
                py_ternary_in_branch,
                &mut self.reported_ternary,
                &mut self.ternaries,
            );
        } else if self.check_helpers && id == self.ids.function {
            self.helpers.extend(check_helper_params(parsed, node));
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(ordered_findings(parsed, self.errors));
        out.extend(self.packed);
        out.extend(self.ternaries);
        out.extend(self.helpers);
    }
}

fn collect_long_lines(text: &str, long_line: bool) -> Errors {
    let mut errors = Errors::default();
    if !long_line {
        return errors;
    }
    for_each_line(text, |line, _, line_text| {
        if let Some(length) = long_line_length(line_text) {
            errors.insert(
                line,
                format!("Python line has {length} characters (limit {MAX_LENGTH}); split it across lines"),
            );
        }
    });
    errors
}

pub(super) fn start_python<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let (long_line, dense) = scan_line_flags(&parsed.text);
    let bytes = parsed.bytes();
    let has_semicolon = memchr::memchr(b';', bytes).is_some();
    let has_ellipsis = memmem::find(bytes, b"...").is_some();
    let check_blocks = has_semicolon || has_ellipsis || has_inline_code(bytes);
    let check_ternary = memmem::find(bytes, b"if").is_some() && memmem::find(bytes, b"else").is_some();
    let check_helpers = memmem::find(bytes, b"def").is_some() && memchr::memchr(b'_', bytes).is_some();
    if !long_line && !dense && !check_blocks && !check_ternary && !check_helpers {
        return None;
    }
    Some(Box::new(PythonVisitor {
        ids: PyKindIds::new(),
        dense,
        check_blocks,
        has_semicolon,
        has_ellipsis,
        stub_file: parsed.path.ends_with(".pyi"),
        check_ternary,
        check_helpers,
        errors: collect_long_lines(&parsed.text, long_line),
        reported_packed: FxHashSet::default(),
        reported_ternary: FxHashSet::default(),
        packed: Vec::new(),
        ternaries: Vec::new(),
        helpers: Vec::new(),
    }))
}
