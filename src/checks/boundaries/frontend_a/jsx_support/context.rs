use std::cell::RefCell;
use std::sync::OnceLock;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::syntax::ParsedFile;
use crate::syntax::parsing::JSX_KINDS;

use super::consts::{DEFAULT_EXPORT_LABEL, JSX_OPENING_KINDS, SCRIPT_FN_KINDS};
use super::jsx::{enclosing_body_function, is_hook_name, text_of, unwrap_hoc_holder};
#[derive(Debug, Clone, Copy, Default)]
pub struct ScopeRole<'a> {
    pub label: Option<&'a str>,
    pub component: bool,
    pub hook: bool,
}

impl ScopeRole<'_> {
    pub fn identified(&self) -> bool {
        self.label.is_some()
    }
}

pub struct ScriptContext<'a> {
    pub parsed: &'a ParsedFile,
    jsx_owners: OnceLock<FxHashSet<usize>>,
    jsx_openings: OnceLock<Vec<Node<'a>>>,
    has_jsx: OnceLock<bool>,
    roles: RefCell<FxHashMap<(usize, bool), ScopeRole<'a>>>,
}

fn jsx_root(node: &Node<'_>) -> bool {
    node.parent().is_none_or(|parent| !JSX_KINDS.contains(&parent.kind()))
}

fn jsx_owner_ids(parsed: &ParsedFile) -> FxHashSet<usize> {
    parsed
        .nodes_of(JSX_KINDS)
        .into_iter()
        .filter(|node| jsx_root(node))
        .filter_map(enclosing_body_function)
        .map(|node| node.id())
        .collect()
}

fn declared_name<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> &'a str {
    if matches!(node.kind(), "function_declaration" | "function_expression") {
        text_of(parsed, node.child_by_field_name("name"))
    } else {
        ""
    }
}

fn assigned_name<'a>(parsed: &'a ParsedFile, holder: Option<Node<'_>>) -> &'a str {
    holder
        .filter(|found| found.kind() == "variable_declarator")
        .and_then(|found| found.child_by_field_name("name"))
        .filter(|found| found.kind() == "identifier")
        .map(|found| parsed.node_text(found))
        .unwrap_or("")
}

fn named_role<'a>(
    name: &'a str,
    node: Node<'a>,
    require_jsx_for_named: bool,
    jsx_owners: &FxHashSet<usize>,
) -> ScopeRole<'a> {
    let hook = is_hook_name(name);
    let pascal = name.chars().next().is_some_and(char::is_uppercase) && name.chars().any(char::is_lowercase);
    let component = pascal && (!require_jsx_for_named || jsx_owners.contains(&node.id()));
    ScopeRole {
        label: (component || hook).then_some(name),
        component,
        hook,
    }
}

impl<'a> ScriptContext<'a> {
    pub fn new(parsed: &'a ParsedFile) -> Self {
        Self {
            parsed,
            jsx_owners: OnceLock::new(),
            jsx_openings: OnceLock::new(),
            has_jsx: OnceLock::new(),
            roles: RefCell::new(FxHashMap::default()),
        }
    }

    pub fn has_jsx(&self) -> bool {
        *self
            .has_jsx
            .get_or_init(|| JSX_KINDS.iter().any(|kind| self.parsed.has_kind(kind)))
    }

    pub fn jsx_openings(&self) -> &[Node<'a>] {
        self.jsx_openings
            .get_or_init(|| self.parsed.nodes_of(JSX_OPENING_KINDS))
    }

    fn jsx_owners(&self) -> &FxHashSet<usize> {
        self.jsx_owners.get_or_init(|| jsx_owner_ids(self.parsed))
    }

    pub fn scope_role(&self, node: Node<'a>, require_jsx_for_named: bool) -> ScopeRole<'a> {
        let key = (node.id(), require_jsx_for_named);
        if let Some(role) = self.roles.borrow().get(&key).copied() {
            return role;
        }
        let role = self.compute_scope_role(node, require_jsx_for_named);
        self.roles.borrow_mut().insert(key, role);
        role
    }

    pub fn enclosing_role(
        &self,
        node: Node<'a>,
        require_jsx_for_named: bool,
        predicate: impl Fn(ScopeRole<'a>) -> bool,
    ) -> Option<(Node<'a>, ScopeRole<'a>)> {
        let mut holder = node.parent();
        while let Some(current) = holder {
            if SCRIPT_FN_KINDS.contains(&current.kind()) && predicate(self.scope_role(current, require_jsx_for_named)) {
                return Some((current, self.scope_role(current, require_jsx_for_named)));
            }
            holder = current.parent();
        }
        None
    }

    fn compute_scope_role(&self, node: Node<'a>, require_jsx_for_named: bool) -> ScopeRole<'a> {
        let declared = declared_name(self.parsed, node);
        let holder = if declared.is_empty() {
            unwrap_hoc_holder(self.parsed, node)
        } else {
            None
        };
        let assigned = assigned_name(self.parsed, holder);
        let name = if declared.is_empty() { assigned } else { declared };
        if !name.is_empty() {
            return named_role(name, node, require_jsx_for_named, self.jsx_owners());
        }
        if holder.is_some_and(|found| found.kind() == "export_statement") && self.jsx_owners().contains(&node.id()) {
            return ScopeRole {
                label: Some(DEFAULT_EXPORT_LABEL),
                component: true,
                hook: false,
            };
        }
        ScopeRole::default()
    }
}
