use std::cell::OnceCell;
use std::collections::HashMap;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::checks::core::placement::cohesion::shared::Set;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{ANONYMOUS_FUNCTION_KINDS, CALL_KINDS, Language, ParsedFile, named_children};

use super::python::module_references;
use super::references::{collect_identifiers, script_references};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LanguageSpec {
    Script,
    Python,
}

impl LanguageSpec {
    pub(super) fn binding_kinds(self) -> &'static [&'static str] {
        match self {
            Self::Script => &["variable_declarator"],
            Self::Python => &["assignment"],
        }
    }

    pub(super) fn binding_containers(self) -> &'static [&'static str] {
        match self {
            Self::Script => &["lexical_declaration", "variable_declaration"],
            Self::Python => &[],
        }
    }

    pub(super) fn start_kinds(self) -> &'static [&'static str] {
        match self {
            Self::Script => &[
                "function_declaration",
                "generator_function_declaration",
                "class_declaration",
            ],
            Self::Python => &["function_definition", "class_definition"],
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum ReferenceKind {
    Indexed,
    Module,
    Script,
}

pub(super) struct Declaration<'tree> {
    pub(super) names: Set,
    node: Node<'tree>,
    pub(super) source_text: Option<&'tree str>,
    kind: ReferenceKind,
    cached_references: OnceCell<Set>,
}

impl Declaration<'_> {
    pub(super) fn peek_references(&self) -> Option<&Set> {
        self.cached_references.get()
    }

    pub(super) fn references(&self, parsed: &ParsedFile) -> &Set {
        self.cached_references.get_or_init(|| {
            let references = match self.kind {
                ReferenceKind::Indexed => collect_identifiers(self.node, parsed, None),
                ReferenceKind::Module => module_references(self.node, parsed, &Set::default()),
                ReferenceKind::Script => script_references(self.node, parsed, &Set::default()),
            };
            references.difference(&self.names).cloned().collect()
        })
    }
}

pub(super) struct ModuleState<'a> {
    pub(super) parsed: &'a ParsedFile,
    ascii: bool,
    pub(super) started: bool,
    pub(super) declarations: Vec<Declaration<'a>>,
    pub(super) last_declarations: FxHashMap<String, usize>,
    known: Set,
    pub(super) imports: Option<&'a HashMap<String, String>>,
}

impl<'a> ModuleState<'a> {
    pub(super) fn new(parsed: &'a ParsedFile) -> Self {
        let imports = (parsed.language == Language::Python).then(|| parsed.import_bindings_ref());
        Self {
            parsed,
            ascii: parsed.is_ascii(),
            started: false,
            declarations: Vec::new(),
            last_declarations: FxHashMap::default(),
            known: Set::default(),
            imports,
        }
    }

    pub(super) fn add_declaration(&mut self, node: Node<'a>, names: Set, kind: ReferenceKind) {
        let index = self.declarations.len();
        for name in &names {
            self.last_declarations.insert(name.clone(), index);
            self.known.insert(name.clone());
        }
        let parsed = self.parsed;
        let source_text = self.ascii.then(|| parsed.node_text(node));
        self.declarations.push(Declaration {
            names,
            node,
            source_text,
            kind,
            cached_references: OnceCell::new(),
        });
    }

    pub(super) fn known_names(&self) -> &Set {
        &self.known
    }
}

pub(super) fn bindings<'tree>(node: Node<'tree>, spec: LanguageSpec) -> Vec<Node<'tree>> {
    if spec.binding_kinds().contains(&node.kind()) {
        return vec![node];
    }
    if spec.binding_containers().contains(&node.kind()) {
        return named_children(node)
            .into_iter()
            .filter(|child| spec.binding_kinds().contains(&child.kind()))
            .collect();
    }
    Vec::new()
}

pub(super) fn value_of(binding: Node<'_>) -> Option<Node<'_>> {
    binding
        .child_by_field_name("value")
        .or_else(|| binding.child_by_field_name("right"))
        .and_then(unwrap_expression_list)
}

pub(super) fn value_of_in(binding: Node<'_>, lang: Language) -> Option<Node<'_>> {
    let fields = field_ids(lang);
    child_by_field_id(binding, fields.value)
        .or_else(|| child_by_field_id(binding, fields.right))
        .and_then(unwrap_expression_list)
}

fn unwrap_expression_list(value: Node<'_>) -> Option<Node<'_>> {
    match value.kind() == "expression_list" && value.named_child_count() == 1 {
        true => value.named_child(0),
        false => Some(value),
    }
}

pub(super) fn is_function_valued(value: Option<Node<'_>>) -> bool {
    let Some(value) = value else {
        return false;
    };
    if ANONYMOUS_FUNCTION_KINDS.contains(&value.kind()) {
        return true;
    }
    let Some(arguments) = CALL_KINDS
        .contains(&value.kind())
        .then(|| value.child_by_field_name("arguments"))
        .flatten()
    else {
        return false;
    };
    let mut cursor = arguments.walk();
    arguments
        .named_children(&mut cursor)
        .any(|child| ANONYMOUS_FUNCTION_KINDS.contains(&child.kind()))
}
