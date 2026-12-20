use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::types::NumType;
use crate::syntax::{ParsedFile, named_children};

pub(super) struct LexicalScopes<'a> {
    frames: Vec<FxHashMap<&'a str, Option<(NumType, bool)>>>,
}

impl<'a> LexicalScopes<'a> {
    pub(super) fn new() -> Self {
        Self {
            frames: vec![FxHashMap::default()],
        }
    }

    pub(super) fn push(&mut self) {
        self.frames.push(FxHashMap::default());
    }

    pub(super) fn pop(&mut self) {
        if self.frames.len() > 1 {
            self.frames.pop();
        }
    }

    pub(super) fn bind(&mut self, name: &'a str, value: Option<(NumType, bool)>) {
        if let Some(top) = self.frames.last_mut() {
            top.insert(name, value);
        }
    }

    pub(super) fn lookup(&self, name: &str) -> Option<(NumType, bool)> {
        for frame in self.frames.iter().rev() {
            if let Some(entry) = frame.get(name) {
                return *entry;
            }
        }
        None
    }
}

pub(super) fn bind_fn_params<'a>(parsed: &'a ParsedFile, func: Node<'a>, scopes: &mut LexicalScopes<'a>) {
    let Some(params) = func.child_by_field_name("parameters") else {
        return;
    };
    for param in named_children(params).into_iter().filter(|n| n.kind() == "parameter") {
        bind_typed_param(parsed, param, scopes);
    }
}

pub(super) fn bind_closure_params<'a>(parsed: &'a ParsedFile, closure: Node<'a>, scopes: &mut LexicalScopes<'a>) {
    let Some(params) = closure.child_by_field_name("parameters") else {
        return;
    };
    for param in named_children(params) {
        if param.kind() == "parameter" {
            bind_typed_param(parsed, param, scopes);
        } else {
            bind_pattern_shadow(parsed, param, scopes);
        }
    }
}

fn bind_typed_param<'a>(parsed: &'a ParsedFile, param: Node<'a>, scopes: &mut LexicalScopes<'a>) {
    let Some(pattern) = param.child_by_field_name("pattern") else {
        return;
    };
    if pattern.kind() != "identifier" {
        bind_pattern_shadow(parsed, pattern, scopes);
        return;
    }
    let ty = param
        .child_by_field_name("type")
        .and_then(|n| NumType::parse(parsed.node_text(n)));
    scopes.bind(parsed.node_text(pattern), ty.map(|t| (t, false)));
}

pub(super) fn bind_pattern_shadow<'a>(parsed: &'a ParsedFile, node: Node<'a>, scopes: &mut LexicalScopes<'a>) {
    if matches!(node.kind(), "identifier" | "shorthand_field_identifier") {
        scopes.bind(parsed.node_text(node), None);
        return;
    }
    let guard = node.child_by_field_name("condition");
    for child in named_children(node).into_iter().filter(|child| Some(*child) != guard) {
        bind_pattern_shadow(parsed, child, scopes);
    }
}
