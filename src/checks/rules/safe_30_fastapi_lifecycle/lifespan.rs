use crate::syntax::parsing::owned_nodes;

use crate::checks::boundaries::backend::common::{
    Bindings, CALL, FASTAPI_CHECK_ID, Finding, FxHashMap, Heads, LazyLock, Node, ParsedFile, SCOPE_BREAK, Targets,
    arg_targets, callee, error, line_of, qualified_callee, tail, token_set,
};

static CLOSEABLE: LazyLock<Targets> =
    LazyLock::new(|| token_set("httpx.AsyncClient httpx.Client aiohttp.ClientSession asyncpg.create_pool"));
static CLOSEABLE_TAILS: LazyLock<Targets> =
    LazyLock::new(|| token_set("create_async_engine create_engine AsyncOpenAI AsyncAnthropic Mistral"));
static ASYNC_CLEANUP: LazyLock<Targets> = LazyLock::new(|| token_set("aclose __aexit__"));
static CLEANUP: LazyLock<Targets> = LazyLock::new(|| token_set("close dispose aclose __aexit__"));
static ENTER: LazyLock<Targets> = LazyLock::new(|| token_set("enter_context enter_async_context"));
static IDENT_ATTR: LazyLock<Targets> = LazyLock::new(|| token_set("identifier attribute"));

const LIFE_MESSAGE: &str =
    "lifespan creates '{callee}()' before yield without .close()/.aclose()/.dispose() after yield";

#[derive(Default)]
struct Managed {
    names: Heads,
    aliases: FxHashMap<String, Heads>,
}

impl Managed {
    fn record(&mut self, parsed: &ParsedFile, node: Node<'_>, yield_byte: usize) {
        if node.start_byte() > yield_byte {
            self.cleanup(parsed, node);
            return;
        }
        match node.kind() {
            "assignment" => self.alias(parsed, node),
            "with_item" => self.with_item(parsed, node),
            CALL => self.enter_context(parsed, node),
            _ => {}
        }
    }

    fn cleanup(&mut self, parsed: &ParsedFile, node: Node<'_>) {
        if node.kind() != CALL {
            return;
        }
        let raw = callee(parsed, node);
        let Some((receiver, method)) = raw.rsplit_once('.') else {
            return;
        };
        if CLEANUP.contains(method) && (!ASYNC_CLEANUP.contains(method) || is_awaited(node)) {
            self.names.insert(receiver.to_string());
        }
    }

    fn alias(&mut self, parsed: &ParsedFile, node: Node<'_>) {
        let (Some(left), Some(right)) = (node.child_by_field_name("left"), node.child_by_field_name("right")) else {
            return;
        };
        if !IDENT_ATTR.contains(left.kind()) || !IDENT_ATTR.contains(right.kind()) {
            return;
        }
        let left = parsed.node_text(left).to_string();
        let right = parsed.node_text(right).to_string();
        self.aliases.entry(left.clone()).or_default().insert(right.clone());
        self.aliases.entry(right).or_default().insert(left);
    }

    fn with_item(&mut self, parsed: &ParsedFile, node: Node<'_>) {
        let Some(mut value) = node.child_by_field_name("value") else {
            return;
        };
        if value.kind() == "as_pattern" && value.named_child_count() > 0 {
            value = value.named_child(0).unwrap_or(value);
        }
        if IDENT_ATTR.contains(value.kind()) {
            self.names.insert(parsed.node_text(value).to_string());
        }
    }

    fn enter_context(&mut self, parsed: &ParsedFile, node: Node<'_>) {
        if !ENTER.contains(tail(&callee(parsed, node))) {
            return;
        }
        let targets = arg_targets(parsed, node, &["identifier", "attribute"], None);
        self.names.extend(targets.into_iter().map(str::to_string));
    }

    fn is_cleaned(&self, parsed: &ParsedFile, call: Node<'_>) -> bool {
        let parent = call.parent();
        let holder = match parent.filter(|parent| parent.kind() == "await") {
            Some(awaited) => awaited.parent(),
            None => parent,
        };
        let target = holder
            .filter(|holder| holder.kind() == "assignment")
            .and_then(|holder| holder.child_by_field_name("left"));
        let Some(target) = target.filter(|left| IDENT_ATTR.contains(left.kind())) else {
            return false;
        };
        let target = parsed.node_text(target);
        self.names.contains(target)
            || self
                .aliases
                .get(target)
                .is_some_and(|aliases| aliases.iter().any(|alias| self.names.contains(alias)))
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
    let mut managed = Managed::default();
    for &node in &nodes {
        managed.record(parsed, node, yield_byte);
    }
    let unclosed = nodes
        .iter()
        .filter(|node| node.start_byte() < yield_byte && node.kind() == CALL);
    unclosed
        .filter(|node| is_closeable(parsed, **node, bindings) && !managed.is_cleaned(parsed, **node))
        .map(|node| {
            let message = LIFE_MESSAGE.replace("{callee}", &callee(parsed, *node));
            error(parsed, line_of(*node), FASTAPI_CHECK_ID, message)
        })
        .collect()
}

fn is_awaited(node: Node<'_>) -> bool {
    std::iter::successors(node.parent(), |current| current.parent())
        .find(|current| current.kind() != "parenthesized_expression")
        .is_some_and(|current| current.kind() == "await")
}

fn is_closeable(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> bool {
    let raw = callee(parsed, call);
    let qualified = qualified_callee(&raw, bindings).unwrap_or_else(|| raw.to_string());
    let closeable = CLOSEABLE.contains(qualified.as_str())
        || matches!(raw.as_ref(), "Redis" | "Redis.from_url")
        || CLOSEABLE_TAILS.contains(tail(&qualified))
        || qualified.ends_with(".Redis")
        || qualified.ends_with(".Redis.from_url")
        || (qualified.starts_with("redis.") && tail(&qualified) == "from_url");
    if !closeable {
        return false;
    }
    let mut holder = call.parent();
    while let Some(current) = holder {
        let entering = current.kind() == CALL && ENTER.contains(tail(&callee(parsed, current)));
        if current.kind() == "with_item" || entering {
            return false;
        }
        if SCOPE_BREAK.contains(&current.kind()) {
            return true;
        }
        holder = current.parent();
    }
    true
}
