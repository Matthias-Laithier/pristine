use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::{
    EFFECTIVELY_PUBLIC, OWN_RECEIVERS, PUBLIC_MODULE_PRIVATES, findings, is_private_name, starts_with_mock_or_fake,
};
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::fields::{FieldIds, child_by_field_id, field_ids};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::python_tests::is_python_test_module;
use crate::syntax::{Language, ParsedFile, kind_id_for, kind_name};

static PATCH_CALLEES: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\A(?:\w+\.)*(?:patch(?:\.object|\.multiple|\.dict)?|setattr|delattr|spy)\z").ok());

pub(super) const PYTHON_KINDS: &[&str] = &["attribute", "function_definition"];

pub(super) struct PythonKinds {
    pub(super) function_definition: u16,
    pub(super) fields: &'static FieldIds,
}

impl PythonKinds {
    pub(super) fn new() -> Self {
        Self {
            function_definition: kind_id_for(Language::Python, "function_definition"),
            fields: field_ids(Language::Python),
        }
    }
}

pub(super) fn is_private_attr(parsed: &ParsedFile, node: Node<'_>, fields: &FieldIds) -> bool {
    kind_name(Language::Python, node.kind_id()) == "attribute"
        && child_by_field_id(node, fields.attribute).is_some_and(|name| is_private_name(parsed.node_text(name)))
}

fn is_patched(parsed: &ParsedFile, access: Node<'_>) -> bool {
    ancestors(access)
        .into_iter()
        .find(|holder| kind_name(Language::Python, holder.kind_id()) == "call")
        .is_some_and(|holder| {
            PATCH_CALLEES
                .as_ref()
                .is_some_and(|pattern| pattern.is_match(&callee_of(&parsed.text, holder)))
        })
}

fn name_exempt(
    parsed: &ParsedFile,
    access: Node<'_>,
    receiver: Node<'_>,
    fields: &FieldIds,
    exempt: &FxHashSet<&str>,
) -> bool {
    let name = parsed
        .text_of(child_by_field_id(access, fields.attribute))
        .unwrap_or("");
    let receiver = parsed.node_text(receiver);
    exempt.contains(name)
        || EFFECTIVELY_PUBLIC.contains(&name)
        || PUBLIC_MODULE_PRIVATES
            .iter()
            .any(|full| full.strip_prefix(receiver).and_then(|rest| rest.strip_prefix('.')) == Some(name))
}

fn python_exempt(
    parsed: &ParsedFile,
    access: Node<'_>,
    receiver: Node<'_>,
    fields: &FieldIds,
    exempt: &FxHashSet<&str>,
) -> bool {
    let node = child_by_field_id(receiver, fields.attribute)
        .filter(|_| kind_name(Language::Python, receiver.kind_id()) == "attribute")
        .unwrap_or(receiver);
    let text = parsed.node_text(node).trim_start_matches('*');
    OWN_RECEIVERS.contains(&text)
        || starts_with_mock_or_fake(text)
        || child_by_field_id(receiver, fields.object)
            .filter(|_| is_private_attr(parsed, receiver, fields))
            .is_some_and(|inner| !python_exempt(parsed, receiver, inner, fields, exempt))
        || name_exempt(parsed, access, receiver, fields, exempt)
        || is_patched(parsed, access)
}

pub(super) fn filter_accesses<'a>(
    parsed: &'a ParsedFile,
    accesses: Vec<Node<'a>>,
    own_members: Vec<&'a str>,
) -> Vec<Node<'a>> {
    if accesses.is_empty() || !is_python_test_module(parsed) {
        return Vec::new();
    }
    let fields = field_ids(Language::Python);
    let exempt: FxHashSet<&'a str> = own_members.into_iter().collect();
    accesses
        .into_iter()
        .filter(|node| {
            child_by_field_id(*node, fields.object)
                .is_some_and(|receiver| !python_exempt(parsed, *node, receiver, fields, &exempt))
        })
        .collect()
}

pub(super) struct PythonPrivateVisitor<'a> {
    kinds: PythonKinds,
    accesses: Vec<Node<'a>>,
    own_members: Vec<&'a str>,
}

impl<'a> FileVisitor<'a> for PythonPrivateVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let id = node.kind_id();
        if id == self.kinds.function_definition {
            if let Some(name) = parsed.text_of(child_by_field_id(node, self.kinds.fields.name)) {
                self.own_members.push(name);
            }
            return;
        }
        let attr = child_by_field_id(node, self.kinds.fields.attribute);
        if let Some(name) = parsed.text_of(attr)
            && is_private_name(name)
        {
            self.accesses.push(node);
        }
        let obj = child_by_field_id(node, self.kinds.fields.object);
        if obj.is_some_and(|receiver| OWN_RECEIVERS.contains(&parsed.node_text(receiver)))
            && let Some(name) = parsed.text_of(attr)
        {
            self.own_members.push(name);
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(findings(
            parsed,
            filter_accesses(parsed, self.accesses, self.own_members),
        ));
    }
}

pub(super) fn start_python<'a>(_parsed: &'a ParsedFile) -> Box<dyn FileVisitor<'a> + 'a> {
    Box::new(PythonPrivateVisitor {
        kinds: PythonKinds::new(),
        accesses: Vec::new(),
        own_members: Vec::new(),
    })
}
