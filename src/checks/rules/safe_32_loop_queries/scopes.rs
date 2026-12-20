use crate::syntax::parsing::owned_nodes;
use crate::syntax::python_scopes::ancestors;

use crate::checks::boundaries::backend::common::{
    Bindings, CALL, FUNCTION, FxHashMap, LazyLock, Names, Node, PY_SCOPE_BREAK, ParsedFile, Targets, callee, children,
    head, param_name, qualified_callee, tail, token_set, type_names,
};

static SESSION_TYPES: LazyLock<Targets> = LazyLock::new(|| token_set("AsyncSession Session"));
static REDIS_TYPES: LazyLock<Targets> = LazyLock::new(|| token_set("Redis AsyncRedis"));
static DB_RECEIVER_TYPES: LazyLock<Targets> =
    LazyLock::new(|| token_set("AsyncConnection Connection Pool Database Cursor AsyncCursor"));
static REDIS_ROOTS: LazyLock<Targets> = LazyLock::new(|| token_set("redis aioredis"));

#[derive(Clone, Default)]
pub struct ScopeVars<'a> {
    pub sessions: Names<'a>,
    pub redises: Names<'a>,
    pub dbs: Names<'a>,
}

pub fn add_typed<'a>(name: &'a str, types: &Names<'a>, found: &mut ScopeVars<'a>) {
    let typed = |candidates: &Targets| types.iter().any(|name| candidates.contains(*name));
    found.sessions.extend(typed(&SESSION_TYPES).then_some(name));
    found.redises.extend(typed(&REDIS_TYPES).then_some(name));
    found.dbs.extend(typed(&DB_RECEIVER_TYPES).then_some(name));
}

fn add_factory<'a>(
    parsed: &'a ParsedFile,
    name: &'a str,
    node: Option<Node<'a>>,
    bindings: &Bindings,
    vars: &mut ScopeVars<'a>,
) {
    let node = node.map(|node| {
        if node.kind() == "await" {
            node.named_child(0).unwrap_or(node)
        } else {
            node
        }
    });
    let Some(expr) = node.filter(|node| node.kind() == CALL) else {
        return;
    };
    let raw = callee(parsed, expr);
    let qualified = qualified_callee(&raw, bindings).unwrap_or_else(|| raw.to_string());
    let session = SESSION_TYPES.contains(tail(&raw)) || qualified.ends_with(".Session");
    if session || qualified.ends_with(".AsyncSession") {
        vars.sessions.insert(name);
    }
    let redis = REDIS_ROOTS.contains(head(&qualified))
        || REDIS_TYPES.contains(tail(&raw))
        || (tail(&raw) == "from_url" && (raw == "from_url" || qualified.to_lowercase().contains("redis")));
    if redis {
        vars.redises.insert(name);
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
        return;
    }
    let Some(value) = node.child_by_field_name("value") else {
        return;
    };
    if value.kind() != "as_pattern" || value.named_child_count() == 0 {
        return;
    }
    let (Some(expr), Some(alias)) = (value.named_child(0), value.child_by_field_name("alias")) else {
        return;
    };
    add_factory(parsed, parsed.node_text(alias), Some(expr), bindings, found);
}

fn collect_scope<'a>(parsed: &'a ParsedFile, scope: Node<'a>, bindings: &Bindings) -> ScopeVars<'a> {
    let mut found = ScopeVars::default();
    let parameters = scope
        .child_by_field_name("parameters")
        .map(children)
        .unwrap_or_default();
    for param in parameters {
        add_typed(
            param_name(parsed, param),
            &type_names(parsed, param.child_by_field_name("type")),
            &mut found,
        );
    }
    let body = if scope.kind() == FUNCTION {
        scope.child_by_field_name("body")
    } else {
        Some(scope)
    };
    let nodes = body.map(|body| owned_nodes(body, PY_SCOPE_BREAK)).unwrap_or_default();
    let bindings_nodes = nodes
        .into_iter()
        .filter(|node| matches!(node.kind(), "assignment" | "with_item"));
    for node in bindings_nodes {
        record_binding(parsed, node, bindings, &mut found);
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
        let key = loop_node.start_byte();
        if let Some(cached) = self.loops.get(&key) {
            return cached.clone();
        }
        let (parsed, bindings) = (self.parsed, self.bindings);
        let mut scopes = vec![
            self.module
                .get_or_insert_with(|| collect_scope(parsed, parsed.root(), bindings))
                .clone(),
        ];
        let functions = ancestors(loop_node).into_iter().filter(|node| node.kind() == FUNCTION);
        for function in functions {
            let scope = self
                .functions
                .entry(function.start_byte())
                .or_insert_with(|| collect_scope(parsed, function, bindings));
            scopes.push(scope.clone());
        }
        let combined = scopes.into_iter().reduce(|mut combined, scope| {
            combined.sessions.extend(scope.sessions);
            combined.redises.extend(scope.redises);
            combined.dbs.extend(scope.dbs);
            combined
        });
        let combined = combined.unwrap_or_default();
        self.loops.insert(key, combined.clone());
        combined
    }
}
