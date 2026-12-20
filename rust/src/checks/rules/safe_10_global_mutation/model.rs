use std::borrow::Cow;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::syntax::node_text;

pub(super) const SCOPE_KINDS: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "generator_function",
];
pub(super) const COMPARISON_KINDS: &[&str] = &["comparison_operator", "binary_expression"];
pub(super) const METHOD_CALLEE_KINDS: &[&str] = &["attribute", "member_expression"];
pub(super) const PYTHON_COLLECTION_METHODS: &[&str] = &[
    "append",
    "extend",
    "insert",
    "add",
    "update",
    "setdefault",
    "pop",
    "popitem",
    "clear",
    "remove",
    "discard",
];
pub(super) const ARRAY_METHODS: &[&str] = &[
    "push",
    "pop",
    "shift",
    "unshift",
    "splice",
    "sort",
    "reverse",
    "fill",
    "copyWithin",
];
pub(super) const COLLECTION_METHODS: &[&str] = &["set", "delete", "clear", "add"];
pub(super) const ALL_KINDS: [Kind; 5] = [
    Kind::Rebinds,
    Kind::PythonCollection,
    Kind::Array,
    Kind::Object,
    Kind::Collection,
];
pub(super) const CALLABLE_GLOBAL_KINDS: &[Kind] = &[Kind::PythonCollection, Kind::Array, Kind::Collection];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Kind {
    Rebinds,
    PythonCollection,
    Array,
    Object,
    Collection,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Kinds(u8);

impl Kinds {
    pub(super) const EMPTY: Self = Self(0);
    pub(super) const fn of(kind: Kind) -> Self {
        Self(1 << kind as u8)
    }
    pub(super) const fn with(self, kind: Kind) -> Self {
        Self(self.0 | 1 << kind as u8)
    }
    pub(super) const fn without(self, kind: Kind) -> Self {
        Self(self.0 & !(1 << kind as u8))
    }
    pub(super) const fn contains(self, kind: Kind) -> bool {
        self.0 & 1 << kind as u8 != 0
    }
    pub(super) const fn is_empty(self) -> bool {
        self.0 == 0
    }
    pub(super) fn iter(self) -> impl Iterator<Item = Kind> {
        ALL_KINDS.into_iter().filter(move |kind| self.contains(*kind))
    }
}

pub(super) fn has_callable_kind(kinds: Kinds) -> bool {
    CALLABLE_GLOBAL_KINDS.iter().any(|kind| kinds.contains(*kind))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action<'a> {
    Reassigns,
    ChangesItem,
    Calls(&'a str),
}

impl Action<'_> {
    pub(super) fn describe(&self) -> Cow<'_, str> {
        match self {
            Action::Reassigns => Cow::Borrowed("reassigns"),
            Action::ChangesItem => Cow::Borrowed("changes an item of"),
            Action::Calls(method) => Cow::Owned(format!("calls .{method}() on")),
        }
    }
    pub(super) fn rebinds(&self) -> bool {
        matches!(self, Action::Reassigns)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Mutation<'a> {
    pub(super) node: Node<'a>,
    pub(super) name: &'a str,
    pub(super) action: Action<'a>,
}

pub(super) type Globals<'a> = FxHashMap<&'a str, Kinds>;

pub(super) fn mutation_lookup<'a>(globals: &Globals<'a>, node: Node<'_>, text: &'a str) -> Option<(&'a str, Kinds)> {
    let key = (node.kind() == "identifier").then(|| node_text(text, node))?;
    globals.get_key_value(key).map(|(name, kinds)| (*name, *kinds))
}
