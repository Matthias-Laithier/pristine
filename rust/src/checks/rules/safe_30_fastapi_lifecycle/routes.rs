use crate::syntax::parsing::{owned_nodes, subtree_nodes};
use crate::syntax::python_strings::is_constant_string;

use crate::checks::boundaries::backend::common::{
    Bindings, CALL, FASTAPI_CHECK_ID, Finding, LazyLock, Names, Node, ParsedFile, SCOPE_BREAK, Targets, attribute_call,
    callee, children, decorator_expr, error, expr_callee, imports_under, keyword_values, line_of, positional_arguments,
    qualified_callee, string_content, tail, text, token_set,
};

static BROAD_EXCEPTS: LazyLock<Targets> = LazyLock::new(|| token_set("Exception BaseException"));

const EV_MESSAGE: &str =
    "deprecated '@on_event' hook (silently ignored when lifespan is set); use an '@asynccontextmanager' lifespan";
const CORS_MESSAGE: &str =
    "CORSMiddleware sets allow_credentials=True with wildcard allow_origins '*'; list explicit origins";
const HTTP_EXC_MESSAGE: &str = "broad except Exception catches HTTPException raised in the try block and turns 4xx responses into 500s; re-raise HTTPException first or catch specific exceptions";
const NO_CONTENT_MESSAGE: &str = "FastAPI 204 No Content route returns a body, which raises a runtime error; return None or Response(status_code=204)";

pub fn cors_and_events(parsed: &ParsedFile, bindings: &Bindings, has_events: bool, has_cors: bool) -> Vec<Finding> {
    let mut findings = Vec::new();
    if has_events && imports_under(bindings, "fastapi") {
        findings.extend(event_findings(parsed));
    }
    if has_cors {
        findings.extend(cors_findings(parsed, bindings));
    }
    findings
}

fn event_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let decorators = parsed.nodes_of(&["decorator"]);
    decorators
        .into_iter()
        .filter(|decorator| is_event_decorator(parsed, *decorator))
        .map(|decorator| error(parsed, line_of(decorator), FASTAPI_CHECK_ID, EV_MESSAGE))
        .collect()
}

fn is_event_decorator(parsed: &ParsedFile, decorator: Node<'_>) -> bool {
    let Some(expr) = decorator_expr(decorator).filter(|expr| expr.kind() == CALL) else {
        return false;
    };
    let raw = callee(parsed, expr);
    raw.contains('.') && tail(&raw) == "on_event"
}

fn cors_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    let calls = parsed.nodes_of(&[CALL]);
    calls
        .into_iter()
        .filter(|call| is_wildcard_credentials_cors(parsed, *call, bindings))
        .map(|call| error(parsed, line_of(call), FASTAPI_CHECK_ID, CORS_MESSAGE))
        .collect()
}

fn is_wildcard_credentials_cors(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> bool {
    let Some((_, method)) = attribute_call(parsed, call) else {
        return false;
    };
    if method != "add_middleware" {
        return false;
    }
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return false;
    };
    let args = children(arguments);
    let keywords = keyword_values(parsed, &args);
    let middleware = positional_arguments(&args).first().copied();
    let middleware = text(parsed, middleware.or_else(|| keywords.get("middleware_class").copied()));
    let target = qualified_callee(middleware, bindings);
    if tail(target.as_deref().unwrap_or(middleware)) != "CORSMiddleware" {
        return false;
    }
    let credentials = keywords
        .get("allow_credentials")
        .is_some_and(|node| node.kind() == "true");
    credentials
        && keywords
            .get("allow_origins")
            .is_some_and(|origins| is_wildcard(parsed, *origins))
}

fn is_wildcard(parsed: &ParsedFile, origins: Node<'_>) -> bool {
    subtree_nodes(origins)
        .into_iter()
        .any(|node| node.kind() == "string" && is_constant_string(node) && string_content(parsed, node) == "*")
}

pub fn http_exception_findings(parsed: &ParsedFile, body: Node<'_>) -> Vec<Finding> {
    if !parsed.text.contains("HTTPException") || !parsed.text.contains("except") {
        return Vec::new();
    }
    owned_nodes(body, SCOPE_BREAK)
        .into_iter()
        .filter_map(|node| try_http_exc_finding(parsed, node))
        .collect()
}

fn try_http_exc_finding(parsed: &ParsedFile, statement: Node<'_>) -> Option<Finding> {
    if statement.kind() != "try_statement" || !raises_http_exception(parsed, statement.child_by_field_name("body")) {
        return None;
    }
    let mut reraised = false;
    let clauses = children(statement)
        .into_iter()
        .filter(|clause| clause.kind() == "except_clause");
    for clause in clauses {
        let (bare, names) = except_names(parsed, clause);
        if names.contains("HTTPException") && block_has_raise(clause) {
            reraised = true;
            continue;
        }
        let broad = bare || names.iter().any(|name| BROAD_EXCEPTS.contains(*name));
        if broad && !reraised {
            return Some(error(parsed, line_of(clause), FASTAPI_CHECK_ID, HTTP_EXC_MESSAGE));
        }
    }
    None
}

fn raises_http_exception(parsed: &ParsedFile, try_body: Option<Node<'_>>) -> bool {
    let Some(body) = try_body else {
        return false;
    };
    owned_nodes(body, SCOPE_BREAK).into_iter().any(|node| {
        if node.kind() != "raise_statement" {
            return false;
        }
        node.named_child(0)
            .is_some_and(|expr| tail(&expr_callee(parsed, expr)) == "HTTPException")
    })
}

fn except_names<'a>(parsed: &'a ParsedFile, clause: Node<'_>) -> (bool, Names<'a>) {
    let targets: Vec<_> = children(clause)
        .into_iter()
        .filter(|child| child.kind() != "block")
        .collect();
    if targets.is_empty() {
        return (true, Names::default());
    }
    let names = targets
        .into_iter()
        .flat_map(subtree_nodes)
        .filter(|node| node.kind() == "identifier");
    (false, names.map(|node| parsed.node_text(node)).collect())
}

fn block_has_raise(clause: Node<'_>) -> bool {
    let block = children(clause).into_iter().find(|child| child.kind() == "block");
    block.is_some_and(|block| {
        owned_nodes(block, SCOPE_BREAK)
            .into_iter()
            .any(|node| node.kind() == "raise_statement")
    })
}

pub fn no_content_return_findings(parsed: &ParsedFile, body: Node<'_>, route_decorators: &[Node<'_>]) -> Vec<Finding> {
    if !route_decorators
        .iter()
        .any(|decorator| dec_has_204_status(parsed, *decorator))
    {
        return Vec::new();
    }
    let returns = owned_nodes(body, SCOPE_BREAK)
        .into_iter()
        .filter(|node| node.kind() == "return_statement");
    returns
        .filter(|node| returns_non_none_body(parsed, *node))
        .map(|node| error(parsed, line_of(node), FASTAPI_CHECK_ID, NO_CONTENT_MESSAGE))
        .collect()
}

fn dec_has_204_status(parsed: &ParsedFile, decorator: Node<'_>) -> bool {
    let Some(arguments) = decorator.child_by_field_name("arguments") else {
        return false;
    };
    let keywords = keyword_values(parsed, &children(arguments));
    keywords.get("status_code").is_some_and(|value| {
        let value = parsed.node_text(*value).trim();
        value == "204" || value.ends_with("HTTP_204_NO_CONTENT") || value.ends_with(".NO_CONTENT")
    })
}

fn returns_non_none_body(parsed: &ParsedFile, statement: Node<'_>) -> bool {
    let Some(value) = statement.named_child(0) else {
        return false;
    };
    if value.kind() == "none" {
        return false;
    }
    !(value.kind() == CALL && tail(&callee(parsed, value)).ends_with("Response"))
}
