use crate::syntax::parsing::{is_async, subtree_nodes};
use crate::syntax::python_scopes::ancestors;

use super::scopes::ScopeCache;
use crate::checks::boundaries::backend::common::{
    Bindings, CALL, FxHashSet, LazyLock, Node, ParsedFile, Targets, callee, children, head, mentions, qualified_callee,
    tail, token_set,
};

pub static SA_METHODS: LazyLock<Targets> = LazyLock::new(|| token_set("execute scalar scalars"));
pub static FETCH_METHODS: LazyLock<Targets> = LazyLock::new(|| token_set("fetch fetchrow fetchval"));
pub static REDIS_METHODS: LazyLock<Targets> = LazyLock::new(|| token_set("get hget hgetall exists smembers"));
static BATCH_CALLS: LazyLock<Targets> =
    LazyLock::new(|| token_set("range batched chunked itertools.batched more_itertools.chunked"));
static DB_IMPORT_ROOTS: LazyLock<Targets> = LazyLock::new(|| token_set("asyncpg psycopg psycopg2 databases aiosqlite"));
static DB_TEXT: &[&str] = &[
    "asyncpg",
    "psycopg",
    "databases",
    "aiosqlite",
    "Connection",
    "Pool",
    "Database",
    "Cursor",
];
static REDIS_TEXT: &[&str] = &["Redis", "redis", "from_url"];
static REDIS_METHOD_TEXT: &[&str] = &["get", "exists", "smembers"];

pub struct ScanCtx<'a> {
    pub parsed: &'a ParsedFile,
    pub bindings: &'a Bindings,
    pub scopes: ScopeCache<'a>,
    pub active: FxHashSet<&'static str>,
    pub can_sa: bool,
    pub has_db: bool,
    pub has_pipe: bool,
}

impl<'a> ScanCtx<'a> {
    pub fn new(parsed: &'a ParsedFile, bindings: &'a Bindings, active: FxHashSet<&'static str>) -> Self {
        let db_import = bindings.values().any(|target| DB_IMPORT_ROOTS.contains(head(target)));
        Self {
            parsed,
            bindings,
            scopes: ScopeCache::new(parsed, bindings),
            active,
            can_sa: parses_select(parsed),
            has_db: uses_db(parsed) && db_import,
            has_pipe: parsed.text.contains("pipeline"),
        }
    }

    pub fn skips(&self, loop_node: Node<'a>, body: Node<'a>) -> bool {
        if is_async(loop_node) || is_exempt_iterable(self.parsed, loop_node, self.bindings) {
            return true;
        }
        let body_text = self.parsed.node_text(body);
        if !self.active.iter().any(|method| body_text.contains(method)) {
            return true;
        }
        if !self.has_pipe {
            return false;
        }
        ancestors(loop_node)
            .into_iter()
            .any(|ancestor| ancestor.kind() == "with_statement" && is_pipeline_with(self.parsed, ancestor))
    }
}

pub fn parses_select(parsed: &ParsedFile) -> bool {
    parsed.text.contains("select") && (parsed.text.contains("execute") || parsed.text.contains("scalar"))
}

fn uses_db(parsed: &ParsedFile) -> bool {
    parsed.text.contains("fetch") && mentions(&parsed.text, DB_TEXT)
}

fn uses_redis(parsed: &ParsedFile) -> bool {
    mentions(&parsed.text, REDIS_TEXT) && mentions(&parsed.text, REDIS_METHOD_TEXT)
}

pub fn active_methods(parsed: &ParsedFile) -> FxHashSet<&'static str> {
    let mut active = FxHashSet::default();
    if parses_select(parsed) {
        active.extend(SA_METHODS.iter().copied());
    }
    if parsed.text.contains("Session") && parsed.text.contains("get") {
        active.insert("get");
    }
    if uses_db(parsed) {
        active.extend(FETCH_METHODS.iter().copied());
    }
    if uses_redis(parsed) {
        active.extend(REDIS_METHODS.iter().copied());
    }
    active
}

pub(super) fn is_pipeline_with(parsed: &ParsedFile, with_node: Node<'_>) -> bool {
    let clause = children(with_node)
        .into_iter()
        .find(|child| child.kind() == "with_clause");
    clause.is_some_and(|clause| {
        subtree_nodes(clause)
            .into_iter()
            .any(|node| node.kind() == CALL && tail(&callee(parsed, node)) == "pipeline")
    })
}

pub(super) fn is_exempt_iterable(parsed: &ParsedFile, loop_node: Node<'_>, bindings: &Bindings) -> bool {
    let Some(iterable) = loop_node.child_by_field_name("right") else {
        return true;
    };
    if iterable.kind() == "subscript" {
        return children(iterable).into_iter().any(|child| child.kind() == "slice");
    }
    if iterable.kind() != CALL {
        return false;
    }
    let raw = callee(parsed, iterable);
    BATCH_CALLS.contains(raw.as_ref())
        || qualified_callee(&raw, bindings).is_some_and(|qualified| BATCH_CALLS.contains(qualified.as_str()))
}
