use memchr::memmem;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::{SEMICOLON_MSG, check_nested_ternary, line_finding};
use crate::checks::core::readability_python::contract::{SCRIPT_FUNCTION_KINDS, finding};
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, kind_id_for, line_of};

const IIFE_MSG: &str = "synchronous inline IIFE inside a function body; extract a named helper or use clear control flow instead of wrapping blocks to flatten nesting";

pub(super) const SCRIPT_KINDS: &[&str] = &["program", "statement_block", "ternary_expression", "call_expression"];

#[derive(Clone, Copy)]
struct ScriptKindIds {
    program: u16,
    statement_block: u16,
    ternary: u16,
    call: u16,
    comment: u16,
    empty_statement: u16,
}

impl ScriptKindIds {
    fn for_language(language: Language) -> Self {
        Self {
            program: kind_id_for(language, "program"),
            statement_block: kind_id_for(language, "statement_block"),
            ternary: kind_id_for(language, "ternary_expression"),
            call: kind_id_for(language, "call_expression"),
            comment: kind_id_for(language, "comment"),
            empty_statement: kind_id_for(language, "empty_statement"),
        }
    }
}

fn iife_function<'a>(call: Node<'a>) -> Option<Node<'a>> {
    let mut function = call.child_by_field_name("function")?;
    while function.kind() == "parenthesized_expression" && function.named_child_count() == 1 {
        function = function.named_child(0)?;
    }
    Some(function)
}

fn has_enclosing_function(node: Node<'_>) -> bool {
    std::iter::successors(node.parent(), |current| current.parent())
        .any(|ancestor| SCRIPT_FUNCTION_KINDS.contains(&ancestor.kind()))
}

fn check_iife(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    if !matches!(parsed.bytes().get(call.start_byte()), Some(b'(' | b'f')) {
        return None;
    }
    let function = iife_function(call)?;
    if !matches!(function.kind(), "arrow_function" | "function_expression") {
        return None;
    }
    if parsed.node_text(function).trim_start().starts_with("async") {
        return None;
    }
    let block_body = function
        .child_by_field_name("body")
        .is_some_and(|body| body.kind() == "statement_block");
    (block_body && has_enclosing_function(call)).then(|| finding(parsed, call, "STR-25", Severity::Warning, IIFE_MSG))
}

struct ScriptVisitor {
    ids: ScriptKindIds,
    has_semi: bool,
    has_question: bool,
    has_fn: bool,
    reported_semi: FxHashSet<usize>,
    reported_ternary: FxHashSet<usize>,
    packed: Vec<Finding>,
    nested: Vec<Finding>,
    iifes: Vec<Finding>,
}

impl ScriptVisitor {
    fn check_block(&mut self, parsed: &ParsedFile, block: Node<'_>) {
        if block.kind_id() == self.ids.statement_block && block.start_position().row == block.end_position().row {
            return;
        }
        let mut previous = None;
        let mut cursor = block.walk();
        for child in block.named_children(&mut cursor) {
            let kind_id = child.kind_id();
            if kind_id == self.ids.comment || kind_id == self.ids.empty_statement {
                continue;
            }
            let current = line_of(child);
            if previous == Some(current) && self.reported_semi.insert(current) {
                self.packed
                    .push(line_finding(parsed, current, Severity::Error, SEMICOLON_MSG));
            }
            previous = Some(current);
        }
    }
}

impl<'a> FileVisitor<'a> for ScriptVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let id = node.kind_id();
        if self.has_semi && (id == self.ids.program || id == self.ids.statement_block) {
            self.check_block(parsed, node);
        } else if self.has_question && id == self.ids.ternary {
            check_nested_ternary(
                parsed,
                node,
                "ternary_expression",
                |parent, child| Some(parent.child_by_field_name("consequence") == Some(child)),
                &mut self.reported_ternary,
                &mut self.nested,
            );
        } else if self.has_fn
            && id == self.ids.call
            && let Some(hit) = check_iife(parsed, node)
        {
            self.iifes.push(hit);
        }
    }

    fn finish(mut self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if self.packed.len() > 1 {
            self.packed.sort_by_key(|item| item.line);
        }
        out.extend(self.packed);
        out.extend(self.nested);
        out.extend(self.iifes);
    }
}

pub(super) fn start_script<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let bytes = parsed.bytes();
    let has_semi = memchr::memchr(b';', bytes).is_some();
    let has_question = memchr::memchr_iter(b'?', bytes).nth(2).is_some();
    let has_fn = memchr::memchr(b'(', bytes).is_some()
        && memchr::memchr(b'{', bytes).is_some()
        && (memmem::find(bytes, b"=>").is_some() || memmem::find(bytes, b"function").is_some());
    if !has_semi && !has_question && !has_fn {
        return None;
    }
    Some(Box::new(ScriptVisitor {
        ids: ScriptKindIds::for_language(parsed.language),
        has_semi,
        has_question,
        has_fn,
        reported_semi: FxHashSet::default(),
        reported_ternary: FxHashSet::default(),
        packed: Vec::new(),
        nested: Vec::new(),
        iifes: Vec::new(),
    }))
}
