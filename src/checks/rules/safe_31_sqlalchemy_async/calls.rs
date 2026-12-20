use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_strings::is_constant_string;

use crate::checks::boundaries::backend::common::{
    Bindings, Keywords, LazyLock, Node, ParsedFile, Targets, children, positional_arguments, prefixes,
    qualified_callee, string_content, tail, token_set,
};

pub static ASYNC_SESSIONMAKERS: LazyLock<Targets> = LazyLock::new(|| {
    token_set("sqlalchemy.ext.asyncio.async_sessionmaker sqlalchemy.ext.asyncio.session.async_sessionmaker")
});
pub static SESSIONMAKERS: LazyLock<Targets> =
    LazyLock::new(|| token_set("sqlalchemy.orm.sessionmaker sqlalchemy.orm.session.sessionmaker"));
pub static ENGINES: LazyLock<Targets> = LazyLock::new(|| {
    token_set(
        "sqlalchemy.create_engine sqlalchemy.engine.create_engine \
         sqlalchemy.ext.asyncio.create_async_engine sqlalchemy.ext.asyncio.engine.create_async_engine",
    )
});
pub static RELATIONSHIPS: LazyLock<Targets> =
    LazyLock::new(|| token_set("sqlalchemy.orm.relationship sqlalchemy.orm.relationships.relationship"));
static NON_POOLED: LazyLock<Targets> = LazyLock::new(|| token_set("NullPool StaticPool"));
pub static SA_TEXT: &[&str] = &["sessionmaker", "create_engine", "create_async_engine", "relationship"];

static ALL_SA_CALLS: LazyLock<Targets> = LazyLock::new(|| {
    let mut calls = Targets::default();
    for group in [&*ASYNC_SESSIONMAKERS, &*SESSIONMAKERS, &*ENGINES, &*RELATIONSHIPS] {
        calls.extend(group.iter().copied());
    }
    calls
});
static SA_PREFIXES: LazyLock<Targets> =
    LazyLock::new(|| ALL_SA_CALLS.iter().flat_map(|target| prefixes(target)).collect());

pub fn is_sa_call(qualified: &str) -> bool {
    ALL_SA_CALLS.contains(qualified)
}

pub fn is_sa_import(target: &str) -> bool {
    SA_PREFIXES.contains(target)
}

pub fn is_non_pooled(parsed: &ParsedFile, poolclass: Node<'_>, bindings: &Bindings) -> bool {
    NON_POOLED.contains(resolved_tail(parsed, poolclass, bindings).as_str())
}

pub fn resolved_tail(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings) -> String {
    let raw = parsed.node_text(node);
    let qualified = qualified_callee(raw, bindings);
    qualified.map_or_else(|| tail(raw).to_string(), |qualified| tail(&qualified).to_string())
}

pub fn is_sqlite_url(parsed: &ParsedFile, arguments: &[Node<'_>], keywords: &Keywords<'_, '_>) -> bool {
    let url = positional_arguments(arguments)
        .first()
        .copied()
        .or_else(|| keywords.get("url").copied());
    let Some(url) = url.filter(|url| url.kind() == "string") else {
        return false;
    };
    let content = children(url).into_iter().find(|child| child.kind() == "string_content");
    content.is_some_and(|content| parsed.node_text(content).to_lowercase().starts_with("sqlite"))
}

pub fn is_implicit_lazy(parsed: &ParsedFile, lazy: Option<Node<'_>>) -> bool {
    let Some(lazy) = lazy else {
        return true;
    };
    if lazy.kind() == "true" {
        return true;
    }
    lazy.kind() == "string" && is_constant_string(lazy) && string_content(parsed, lazy) == "select"
}

pub fn is_write_only_relationship(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> bool {
    let assignment = call
        .parent()
        .filter(|parent| parent.kind() == "assignment" && parent.child_by_field_name("right") == Some(call));
    let Some(annotation) = assignment.and_then(|parent| parent.child_by_field_name("type")) else {
        return false;
    };
    if !parsed.text.contains("WriteOnlyMapped") {
        return false;
    }
    subtree_nodes(annotation).into_iter().any(|node| {
        matches!(node.kind(), "identifier" | "attribute") && resolved_tail(parsed, node, bindings) == "WriteOnlyMapped"
    })
}
