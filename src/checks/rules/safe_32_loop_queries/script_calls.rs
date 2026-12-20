use crate::checks::boundaries::backend::common::{
    Finding, LOOPS_CHECK_ID, LazyLock, Node, ParsedFile, Severity, Targets, callee, children, line_of, tail, text,
    token_set, warning,
};

static PRISMA_METHODS: LazyLock<Targets> =
    LazyLock::new(|| token_set("findUnique findUniqueOrThrow findFirst findFirstOrThrow findMany count aggregate"));
static SQL_RECEIVERS: LazyLock<Targets> = LazyLock::new(|| token_set("pool client db tx conn connection"));
static REDIS_METHODS: LazyLock<Targets> = LazyLock::new(|| token_set("get hget hgetall exists smembers mget"));
static FETCH_CALLEES: LazyLock<Targets> = LazyLock::new(|| token_set("fetch globalThis.fetch window.fetch"));
static ROUTE_PATH_PARTS: LazyLock<Targets> =
    LazyLock::new(|| token_set("api route routes controller controllers handler handlers endpoint endpoints"));
static HTTP_HANDLERS: LazyLock<Targets> = LazyLock::new(|| token_set("GET POST PUT PATCH DELETE HEAD OPTIONS"));
static ROUTER_METHODS: LazyLock<Targets> = LazyLock::new(|| token_set("get post put patch delete all use"));

const DRIZZLE_PREFIXES: &[&str] = &["db.select(", "tx.select(", "this.db.select(", "this.tx.select("];
const UNBOUNDED_FIND_MANY_MESSAGE: &str =
    "unbounded prisma.findMany() without 'take' limit in route handler; add a 'take' cap or pagination";

pub fn classify_awaited_call(parsed: &ParsedFile, call: Node<'_>) -> Option<(&'static str, Severity)> {
    let raw = callee(parsed, call);
    if FETCH_CALLEES.contains(raw.as_ref()) {
        return Some(("HTTP fetch() waterfall", Severity::Warning));
    }
    if DRIZZLE_PREFIXES.iter().any(|prefix| raw.starts_with(prefix)) {
        return Some(("Drizzle select query", Severity::Error));
    }
    if prisma_parts(&raw).is_some() {
        return Some(("Prisma query", Severity::Error));
    }
    classify_member_call(&raw)
}

fn classify_member_call(callee: &str) -> Option<(&'static str, Severity)> {
    let (receiver, method) = callee.rsplit_once('.')?;
    let base = tail(receiver).to_lowercase();
    if method == "query" && SQL_RECEIVERS.contains(base.as_str()) {
        return Some(("SQL query", Severity::Error));
    }
    let redis_base = base == "redis" || base.ends_with("redis") || base.ends_with("redisclient");
    if REDIS_METHODS.contains(method) && redis_base {
        return Some(("Redis single-key read", Severity::Error));
    }
    None
}

fn prisma_parts(callee: &str) -> Option<(&str, &str)> {
    let parts: Vec<_> = callee.split('.').collect();
    if parts.len() < 3 || !PRISMA_METHODS.contains(parts[parts.len() - 1]) {
        return None;
    }
    let root = parts[parts.len() - 3].to_lowercase();
    let prisma = matches!(root.as_str(), "prisma" | "tx" | "db") || root.ends_with("prisma");
    prisma.then_some((parts[parts.len() - 2], parts[parts.len() - 1]))
}

pub fn unbounded_find_many_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains("findMany") {
        return Vec::new();
    }
    let in_route_file = is_route_file(parsed);
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        if !is_find_many(parsed, call) || !(in_route_file || inside_route_handler(parsed, call)) {
            continue;
        }
        if lacks_take_limit(parsed, call) {
            findings.push(warning(
                parsed,
                line_of(call),
                LOOPS_CHECK_ID,
                UNBOUNDED_FIND_MANY_MESSAGE,
            ));
        }
    }
    findings
}

fn is_find_many(parsed: &ParsedFile, call: Node<'_>) -> bool {
    prisma_parts(&callee(parsed, call)).map(|parts| parts.1) == Some("findMany")
}

fn lacks_take_limit(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let first = call
        .child_by_field_name("arguments")
        .and_then(|arguments| arguments.named_child(0));
    first.is_none_or(|first| !has_take_or_spread(parsed, first))
}

fn has_take_or_spread(parsed: &ParsedFile, argument: Node<'_>) -> bool {
    if argument.kind() != "object" {
        return true;
    }
    children(argument).into_iter().any(|child| {
        if child.kind() == "spread_element" {
            return true;
        }
        let key = child.child_by_field_name("key");
        (child.kind() == "pair" && text(parsed, key) == "take")
            || (child.kind() == "shorthand_property_identifier" && parsed.node_text(child) == "take")
    })
}

fn is_route_file(parsed: &ParsedFile) -> bool {
    let path = parsed.pure_path();
    let parts = path.parent().into_iter().flat_map(|parent| parent.components());
    let named = parts.filter_map(|part| part.as_os_str().to_str());
    if named
        .into_iter()
        .any(|part| ROUTE_PATH_PARTS.contains(part.to_lowercase().as_str()))
    {
        return true;
    }
    let stem = path.file_stem().and_then(|stem| stem.to_str());
    let stem = stem.unwrap_or("").to_lowercase();
    ROUTE_PATH_PARTS.contains(stem.as_str()) || stem.ends_with(".route") || stem.ends_with(".controller")
}

fn inside_route_handler(parsed: &ParsedFile, node: Node<'_>) -> bool {
    std::iter::successors(node.parent(), |current| current.parent()).any(|current| is_route_ancestor(parsed, current))
}

fn is_route_ancestor(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node.kind() == "function_declaration" {
        let name = text(parsed, node.child_by_field_name("name"));
        let exported = node.parent().is_some_and(|parent| parent.kind() == "export_statement");
        return HTTP_HANDLERS.contains(name) && exported;
    }
    if node.kind() == "call_expression" {
        let raw = callee(parsed, node);
        return raw
            .rsplit_once('.')
            .is_some_and(|(_, method)| ROUTER_METHODS.contains(method));
    }
    false
}
