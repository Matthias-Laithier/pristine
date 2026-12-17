use std::rc::Rc;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::syntax::parsing::{owned_nodes, subtree_nodes};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{COMPREHENSION_KINDS, ParsedFile};

use super::common::{
    Bindings, CALL, Names, PY_SCOPE_BREAK, callee, children, head, is_attr_name, param_name, qualified_callee, tail,
    type_names,
};

const SESSION_TYPES: &[&str] = &["AsyncSession", "Session"];
const REDIS_TYPES: &[&str] = &["Redis", "AsyncRedis"];
const DB_RECEIVER_TYPES: &[&str] = &[
    "AsyncConnection",
    "Connection",
    "Pool",
    "Database",
    "Cursor",
    "AsyncCursor",
];
const REDIS_ROOTS: &[&str] = &["redis", "aioredis"];

#[derive(Clone, Default)]
pub struct ScopeVars<'a> {
    pub sessions: Names<'a>,
    pub redises: Names<'a>,
    pub dbs: Names<'a>,
}

impl ScopeVars<'_> {
    fn extend(&mut self, other: &Self) {
        self.sessions.extend(other.sessions.iter().copied());
        self.redises.extend(other.redises.iter().copied());
        self.dbs.extend(other.dbs.iter().copied());
    }
}

pub fn is_var_ref(node: Node<'_>) -> bool {
    if node.kind() != "identifier" || is_attr_name(node) {
        return false;
    }
    node.parent()
        .is_none_or(|parent| parent.kind() != "keyword_argument" || parent.child_by_field_name("name") != Some(node))
}

pub fn target_names<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> Names<'a> {
    let Some(node) = node else {
        return Names::default();
    };
    subtree_nodes(node)
        .into_iter()
        .filter(|node| node.kind() == "identifier" && !is_attr_name(*node) && parsed.node_text(*node) != "_")
        .map(|node| parsed.node_text(node))
        .collect()
}

fn add_factory<'a>(
    parsed: &'a ParsedFile,
    name: &'a str,
    node: Option<Node<'a>>,
    bindings: &Bindings,
    found: &mut ScopeVars<'a>,
) {
    let Some(node) = node else {
        return;
    };
    let expr = if node.kind() == "await" && node.named_child_count() > 0 {
        node.named_child(0).unwrap_or(node)
    } else {
        node
    };
    if expr.kind() != CALL {
        return;
    }
    let raw = callee(parsed, expr);
    let qualified = qualified_callee(&raw, bindings).unwrap_or_else(|| raw.to_string());
    let raw_tail = tail(&raw);
    if SESSION_TYPES.contains(&raw_tail) || qualified.ends_with(".Session") || qualified.ends_with(".AsyncSession") {
        found.sessions.insert(name);
    }
    if REDIS_ROOTS.contains(&head(&qualified))
        || REDIS_TYPES.contains(&raw_tail)
        || (raw_tail == "from_url" && (raw.as_ref() == "from_url" || qualified.to_lowercase().contains("redis")))
    {
        found.redises.insert(name);
    }
}

fn add_typed<'a>(name: &'a str, types: &Names<'a>, found: &mut ScopeVars<'a>) {
    if types.iter().any(|name| SESSION_TYPES.contains(name)) {
        found.sessions.insert(name);
    }
    if types.iter().any(|name| REDIS_TYPES.contains(name)) {
        found.redises.insert(name);
    }
    if types.iter().any(|name| DB_RECEIVER_TYPES.contains(name)) {
        found.dbs.insert(name);
    }
}

fn record_binding<'a>(parsed: &'a ParsedFile, node: Node<'a>, bindings: &Bindings, found: &mut ScopeVars<'a>) {
    if node.kind() == "assignment" {
        let Some(left) = node
            .child_by_field_name("left")
            .filter(|left| left.kind() == "identifier")
        else {
            return;
        };
        let name = parsed.node_text(left);
        add_typed(name, &type_names(parsed, node.child_by_field_name("type")), found);
        add_factory(parsed, name, node.child_by_field_name("right"), bindings, found);
    } else if node.kind() == "with_item" {
        let Some(value) = node.child_by_field_name("value") else {
            return;
        };
        if value.kind() != "as_pattern" || value.named_child_count() == 0 {
            return;
        }
        let Some(expr) = value.named_child(0) else {
            return;
        };
        let Some(alias) = value.child_by_field_name("alias") else {
            return;
        };
        add_factory(parsed, parsed.node_text(alias), Some(expr), bindings, found);
    }
}

fn collect_scope<'a>(parsed: &'a ParsedFile, scope: Node<'a>, bindings: &Bindings) -> ScopeVars<'a> {
    let mut found = ScopeVars::default();
    if let Some(parameters) = scope.child_by_field_name("parameters") {
        for param in children(parameters) {
            let name = param_name(parsed, param);
            add_typed(name, &type_names(parsed, param.child_by_field_name("type")), &mut found);
        }
    }
    let body = if scope.kind() == "function_definition" {
        scope.child_by_field_name("body")
    } else {
        Some(scope)
    };
    if let Some(body) = body {
        for node in owned_nodes(body, PY_SCOPE_BREAK) {
            if matches!(node.kind(), "assignment" | "with_item") {
                record_binding(parsed, node, bindings, &mut found);
            }
        }
    }
    found
}

pub struct ScopeCache<'a> {
    parsed: &'a ParsedFile,
    bindings: &'a Bindings,
    module: Option<ScopeVars<'a>>,
    functions: FxHashMap<usize, ScopeVars<'a>>,
    loops: FxHashMap<usize, ScopeVars<'a>>,
}

impl<'a> ScopeCache<'a> {
    pub fn new(parsed: &'a ParsedFile, bindings: &'a Bindings) -> Self {
        Self {
            parsed,
            bindings,
            module: None,
            functions: FxHashMap::default(),
            loops: FxHashMap::default(),
        }
    }

    pub fn for_loop(&mut self, loop_node: Node<'a>) -> ScopeVars<'a> {
        if let Some(cached) = self.loops.get(&loop_node.start_byte()) {
            return cached.clone();
        }
        if self.module.is_none() {
            self.module = Some(collect_scope(self.parsed, self.parsed.root(), self.bindings));
        }
        let module = self.module.clone().unwrap_or_default();
        let functions: Vec<_> = ancestors(loop_node)
            .into_iter()
            .filter(|node| node.kind() == "function_definition")
            .collect();
        if functions.is_empty() {
            self.loops.insert(loop_node.start_byte(), module.clone());
            return module;
        }
        let mut combined = module;
        for function in functions {
            let key = function.start_byte();
            if !self.functions.contains_key(&key) {
                self.functions
                    .insert(key, collect_scope(self.parsed, function, self.bindings));
            }
            if let Some(found) = self.functions.get(&key) {
                combined.extend(found);
            }
        }
        self.loops.insert(loop_node.start_byte(), combined.clone());
        combined
    }
}

fn comprehension_children<'a, 'tree>(
    parsed: &'a ParsedFile,
    comprehension: Node<'tree>,
    active: &Rc<Names<'a>>,
    pending: &mut Vec<(Node<'tree>, Rc<Names<'a>>)>,
) {
    let clauses: Vec<_> = children(comprehension)
        .into_iter()
        .filter(|child| child.kind() == "for_in_clause")
        .collect();
    let first = clauses.first().copied();
    let mut inner = (*active.clone()).clone();
    for clause in clauses {
        for name in target_names(parsed, clause.child_by_field_name("left")) {
            inner.remove(name);
        }
    }
    let inner = Rc::new(inner);
    for child in children(comprehension) {
        if Some(child) == first {
            if let Some(right) = child.child_by_field_name("right") {
                pending.push((right, Rc::clone(active)));
            }
        } else if !inner.is_empty() {
            pending.push((child, Rc::clone(&inner)));
        }
    }
}

pub fn expr_refs_targets<'a>(parsed: &'a ParsedFile, root: Node<'a>, targets: &Names<'a>) -> bool {
    let root_text = parsed.node_text(root);
    if !targets.iter().any(|target| root_text.contains(target)) {
        return false;
    }
    let mut pending = vec![(root, Rc::new(targets.clone()))];
    while let Some((node, active)) = pending.pop() {
        if PY_SCOPE_BREAK.contains(&node.kind()) {
            continue;
        }
        if COMPREHENSION_KINDS.contains(&node.kind()) {
            comprehension_children(parsed, node, &active, &mut pending);
            continue;
        }
        if is_var_ref(node) && active.contains(parsed.node_text(node)) {
            return true;
        }
        for child in children(node) {
            pending.push((child, Rc::clone(&active)));
        }
    }
    false
}
