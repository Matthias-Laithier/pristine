use std::sync::LazyLock;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{Language, ParsedFile, line_of};

use super::common::{
    Bindings, CALL, Keywords, callee, children, finding, head, keyword_values, positional_arguments, qualified_callee,
    sorted, tail,
};
use super::sqlalchemy_queries::{repository_commit_findings, unbounded_route_all_findings};

pub const CHECK_ID: &str = "SAFE-31";
const ASYNC_SESSIONMAKER_CALLS: &[&str] = &[
    "sqlalchemy.ext.asyncio.async_sessionmaker",
    "sqlalchemy.ext.asyncio.session.async_sessionmaker",
];
const SESSIONMAKER_CALLS: &[&str] = &["sqlalchemy.orm.sessionmaker", "sqlalchemy.orm.session.sessionmaker"];
const ENGINE_CALLS: &[&str] = &[
    "sqlalchemy.create_engine",
    "sqlalchemy.engine.create_engine",
    "sqlalchemy.ext.asyncio.create_async_engine",
    "sqlalchemy.ext.asyncio.engine.create_async_engine",
];
const RELATIONSHIP_CALLS: &[&str] = &[
    "sqlalchemy.orm.relationship",
    "sqlalchemy.orm.relationships.relationship",
];
const NON_POOLED_CLASSES: &[&str] = &["NullPool", "StaticPool"];
const SA_TOKENS: &[&str] = &["sessionmaker", "create_engine", "create_async_engine", "relationship"];

static ALL_SA_CALLS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    ASYNC_SESSIONMAKER_CALLS
        .iter()
        .chain(SESSIONMAKER_CALLS)
        .chain(ENGINE_CALLS)
        .chain(RELATIONSHIP_CALLS)
        .copied()
        .collect()
});
static SA_PREFIXES: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    let mut prefixes = FxHashSet::default();
    for &target in ALL_SA_CALLS.iter() {
        for (index, _) in target.match_indices('.') {
            prefixes.insert(&target[..index]);
        }
        prefixes.insert(target);
    }
    prefixes
});

fn resolved_tail(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings) -> String {
    let raw = parsed.node_text(node);
    qualified_callee(raw, bindings)
        .map(|qualified| tail(&qualified).to_string())
        .unwrap_or_else(|| tail(raw).to_string())
}

fn is_sqlite_url(parsed: &ParsedFile, arguments: &[Node<'_>], keywords: &Keywords<'_, '_>) -> bool {
    let positional = positional_arguments(arguments);
    let url = positional.first().copied().or_else(|| keywords.get("url").copied());
    let Some(url) = url.filter(|url| url.kind() == "string") else {
        return false;
    };
    children(url)
        .into_iter()
        .find(|child| child.kind() == "string_content")
        .is_some_and(|content| parsed.node_text(content).to_lowercase().starts_with("sqlite"))
}

fn is_implicit_lazy(parsed: &ParsedFile, lazy: Option<Node<'_>>) -> bool {
    let Some(lazy) = lazy else {
        return true;
    };
    if lazy.kind() == "true" {
        return true;
    }
    if lazy.kind() != "string" || !is_constant_string(lazy) {
        return false;
    }
    super::common::string_content(parsed, lazy) == "select"
}

fn is_write_only_relationship(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> bool {
    let annotation = call.parent().and_then(|parent| {
        (parent.kind() == "assignment" && parent.child_by_field_name("right") == Some(call))
            .then(|| parent.child_by_field_name("type"))
            .flatten()
    });
    let Some(annotation) = annotation else {
        return false;
    };
    if !parsed.text.contains("WriteOnlyMapped") {
        return false;
    }
    subtree_nodes(annotation).into_iter().any(|node| {
        matches!(node.kind(), "identifier" | "attribute") && resolved_tail(parsed, node, bindings) == "WriteOnlyMapped"
    })
}

fn sessionmaker_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    raw: &str,
    qualified: &str,
    keywords: &Keywords<'_, '_>,
    bindings: &Bindings,
) -> Option<Finding> {
    if !ASYNC_SESSIONMAKER_CALLS.contains(&qualified) {
        let Some(class) = keywords.get("class_").copied() else {
            return None;
        };
        if resolved_tail(parsed, class, bindings) != "AsyncSession" {
            return None;
        }
    }
    if keywords
        .get("expire_on_commit")
        .is_some_and(|expire| expire.kind() == "false")
    {
        return None;
    }
    Some(finding(
        parsed,
        line_of(call),
        CHECK_ID,
        Severity::Error,
        format!(
            "'{raw}()' without 'expire_on_commit=False' causes MissingGreenlet on post-commit attribute access; pass expire_on_commit=False"
        ),
    ))
}

fn engine_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    raw: &str,
    args: &[Node<'_>],
    keywords: &Keywords<'_, '_>,
    bindings: &Bindings,
) -> Option<Finding> {
    let poolclass = keywords.get("poolclass").copied();
    if is_sqlite_url(parsed, args, keywords)
        || poolclass.is_some_and(|pool| NON_POOLED_CLASSES.contains(&resolved_tail(parsed, pool, bindings).as_str()))
    {
        return None;
    }
    if keywords
        .get("pool_pre_ping")
        .is_some_and(|pre_ping| pre_ping.kind() == "true")
    {
        return None;
    }
    Some(finding(
        parsed,
        line_of(call),
        CHECK_ID,
        Severity::Warning,
        format!("'{raw}()' missing 'pool_pre_ping=True' can fail on stale pooled connections; pass pool_pre_ping=True"),
    ))
}

fn call_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    bindings: &Bindings,
    heads: &FxHashSet<String>,
    has_asyncio: bool,
) -> Option<Finding> {
    let raw = callee(parsed, call);
    if !heads.contains(head(&raw)) {
        return None;
    }
    let qualified = qualified_callee(&raw, bindings)?;
    if !ALL_SA_CALLS.contains(qualified.as_str()) {
        return None;
    }
    let args_node = call.child_by_field_name("arguments")?;
    let args = children(args_node);
    if args.iter().any(|arg| arg.kind() == "dictionary_splat") {
        return None;
    }
    let keywords = keyword_values(parsed, &args);
    if RELATIONSHIP_CALLS.contains(&qualified.as_str()) {
        if !is_implicit_lazy(parsed, keywords.get("lazy").copied())
            || is_write_only_relationship(parsed, call, bindings)
        {
            return None;
        }
        return Some(finding(
            parsed,
            line_of(call),
            CHECK_ID,
            if has_asyncio {
                Severity::Error
            } else {
                Severity::Warning
            },
            format!(
                "'{raw}()' uses implicit lazy loading; specify explicit lazy='raise', 'selectin', 'joined', or 'noload'"
            ),
        ));
    }
    if ENGINE_CALLS.contains(&qualified.as_str()) {
        return engine_finding(parsed, call, &raw, &args, &keywords, bindings);
    }
    sessionmaker_finding(parsed, call, &raw, &qualified, &keywords, bindings)
}

fn core_sa_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains("sqlalchemy")
        || !SA_TOKENS.iter().any(|token| parsed.text.contains(token))
        || !parsed.has_kind(CALL)
    {
        return Vec::new();
    }
    let bindings = super::common::import_bindings(parsed);
    let heads: FxHashSet<String> = bindings
        .iter()
        .filter(|(_, target)| SA_PREFIXES.contains(target.as_str()))
        .map(|(name, _)| name.clone())
        .collect();
    if heads.is_empty() {
        return Vec::new();
    }
    let has_asyncio = parsed.text.contains("relationship")
        && parsed.text.contains("sqlalchemy.ext.asyncio")
        && parsed
            .nodes_of(&["import_statement", "import_from_statement"])
            .into_iter()
            .any(|node| parsed.node_text(node).contains("sqlalchemy.ext.asyncio"));
    parsed
        .nodes_of(&[CALL])
        .into_iter()
        .filter_map(|call| call_finding(parsed, call, &bindings, &heads, has_asyncio))
        .collect()
}

pub fn check_sqlalchemy_async(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python || parsed.is_test {
        return Vec::new();
    }
    let mut findings = core_sa_findings(parsed);
    findings.extend(unbounded_route_all_findings(parsed, CHECK_ID));
    findings.extend(repository_commit_findings(parsed, CHECK_ID));
    sorted(findings)
}
