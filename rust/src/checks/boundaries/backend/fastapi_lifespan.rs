use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::owned_nodes;
use crate::syntax::{ParsedFile, line_of};

use super::common::{Bindings, CALL, Names, SCOPE_BREAK, callee, children, finding, qualified_callee, tail};

const CLOSEABLE: &[&str] = &[
    "httpx.AsyncClient",
    "httpx.Client",
    "aiohttp.ClientSession",
    "asyncpg.create_pool",
];
const CLOSEABLE_TAILS: &[&str] = &[
    "create_async_engine",
    "create_engine",
    "AsyncOpenAI",
    "AsyncAnthropic",
    "Mistral",
];
const ASYNC_CLEANUP: &[&str] = &["aclose", "__aexit__"];
const CLEANUP: &[&str] = &["close", "dispose", "aclose", "__aexit__"];
const ENTER: &[&str] = &["enter_context", "enter_async_context"];
const IDENT_ATTR: &[&str] = &["identifier", "attribute"];
const LIFE_MSG: &str = "lifespan creates '{callee}()' before yield without .close()/.aclose()/.dispose() after yield";

pub fn arg_targets<'a>(
    parsed: &'a ParsedFile,
    call: Node<'_>,
    kinds: &[&str],
    allowed: Option<&Names<'a>>,
) -> Vec<&'a str> {
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return Vec::new();
    };
    children(arguments)
        .into_iter()
        .filter_map(|argument| {
            let value = if argument.kind() == "keyword_argument" {
                argument.child_by_field_name("value")
            } else {
                Some(argument)
            }?;
            if !kinds.contains(&value.kind()) {
                return None;
            }
            let name = parsed.node_text(value);
            allowed.is_none_or(|allowed| allowed.contains(name)).then_some(name)
        })
        .collect()
}

fn is_closeable_unmanaged(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> bool {
    let raw = callee(parsed, call);
    let qualified = qualified_callee(&raw, bindings).unwrap_or_else(|| raw.to_string());
    let qualified_tail = tail(&qualified);
    let is_redis = (qualified.ends_with(".Redis") || qualified.ends_with(".Redis.from_url"))
        || (qualified.starts_with("redis.") && qualified_tail == "from_url");
    if !CLOSEABLE.contains(&qualified.as_str())
        && !is_redis
        && !matches!(raw.as_ref(), "Redis" | "Redis.from_url")
        && !CLOSEABLE_TAILS.contains(&qualified_tail)
    {
        return false;
    }
    let mut holder = call.parent();
    while let Some(current) = holder {
        if SCOPE_BREAK.contains(&current.kind()) {
            break;
        }
        if current.kind() == "with_item" || (current.kind() == CALL && ENTER.contains(&tail(&callee(parsed, current))))
        {
            return false;
        }
        holder = current.parent();
    }
    true
}

fn is_awaited(node: Node<'_>) -> bool {
    let mut parent = node.parent();
    while let Some(current) = parent {
        if current.kind() != "parenthesized_expression" {
            return current.kind() == "await";
        }
        parent = current.parent();
    }
    false
}

fn record_lifespan(
    parsed: &ParsedFile,
    node: Node<'_>,
    yield_byte: usize,
    managed: &mut FxHashSet<String>,
    aliases: &mut FxHashMap<String, FxHashSet<String>>,
) {
    if node.start_byte() > yield_byte {
        let raw = if node.kind() == CALL {
            callee(parsed, node)
        } else {
            std::borrow::Cow::Borrowed("")
        };
        if let Some((receiver, method)) = raw.rsplit_once('.')
            && CLEANUP.contains(&method)
            && (!ASYNC_CLEANUP.contains(&method) || is_awaited(node))
        {
            managed.insert(receiver.to_string());
        }
        return;
    }
    if node.kind() == "assignment" {
        let left = node.child_by_field_name("left");
        let right = node.child_by_field_name("right");
        if let (Some(left), Some(right)) = (left, right)
            && IDENT_ATTR.contains(&left.kind())
            && IDENT_ATTR.contains(&right.kind())
        {
            let left = parsed.node_text(left).to_string();
            let right = parsed.node_text(right).to_string();
            aliases.entry(left.clone()).or_default().insert(right.clone());
            aliases.entry(right).or_default().insert(left);
        }
    } else if node.kind() == "with_item" {
        let value = node.child_by_field_name("value");
        let inner = value.map(|value| {
            if value.kind() == "as_pattern" && value.named_child_count() > 0 {
                value.named_child(0).unwrap_or(value)
            } else {
                value
            }
        });
        if let Some(inner) = inner.filter(|inner| IDENT_ATTR.contains(&inner.kind())) {
            managed.insert(parsed.node_text(inner).to_string());
        }
    } else if node.kind() == CALL && ENTER.contains(&tail(&callee(parsed, node))) {
        managed.extend(
            arg_targets(parsed, node, IDENT_ATTR, None)
                .into_iter()
                .map(str::to_string),
        );
    }
}

pub fn lifespan_findings(parsed: &ParsedFile, body: Node<'_>, bindings: &Bindings) -> Vec<Finding> {
    let nodes = owned_nodes(body, SCOPE_BREAK);
    let Some(yield_byte) = nodes
        .iter()
        .find(|node| node.kind() == "yield")
        .map(|node| node.start_byte())
    else {
        return Vec::new();
    };
    let mut managed = FxHashSet::default();
    let mut aliases = FxHashMap::default();
    for &node in &nodes {
        record_lifespan(parsed, node, yield_byte, &mut managed, &mut aliases);
    }
    let mut findings = Vec::new();
    for node in nodes {
        if node.start_byte() >= yield_byte || node.kind() != CALL || !is_closeable_unmanaged(parsed, node, bindings) {
            continue;
        }
        let holder = if node.parent().is_some_and(|parent| parent.kind() == "await") {
            node.parent().and_then(|parent| parent.parent())
        } else {
            node.parent()
        };
        let target = holder
            .filter(|holder| holder.kind() == "assignment")
            .and_then(|holder| holder.child_by_field_name("left"))
            .filter(|left| IDENT_ATTR.contains(&left.kind()))
            .map(|left| parsed.node_text(left));
        let cleaned = target.is_some_and(|target| {
            managed.contains(target)
                || aliases
                    .get(target)
                    .is_some_and(|aliases| aliases.iter().any(|alias| managed.contains(alias)))
        });
        if !cleaned {
            let raw = callee(parsed, node);
            findings.push(finding(
                parsed,
                line_of(node),
                super::fastapi_lifecycle::CHECK_ID,
                Severity::Error,
                LIFE_MSG.replace("{callee}", &raw),
            ));
        }
    }
    findings
}
