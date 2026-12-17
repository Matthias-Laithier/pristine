use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{owned_nodes, subtree_nodes};
use crate::syntax::{ParsedFile, line_of};

use super::common::{
    Bindings, CALL, Names, SCOPE_BREAK, callee, children, finding, param_name, qualified_callee, tail, text,
    trim_parens_space, type_names,
};

pub const LEGACY_PARAM_FUNCS: &[&str] = &["Depends", "Query", "Body", "Path", "Header", "Cookie", "Form", "File"];
const BROAD_EXCEPTS: &[&str] = &["Exception", "BaseException"];
const HTTP_EXC_MSG: &str = "broad except Exception catches HTTPException raised in the try block and turns 4xx responses into 500s; re-raise HTTPException first or catch specific exceptions";
const LEGACY_MSG: &str = "legacy FastAPI default-argument syntax '= {name}(...)'; use Annotated[T, {name}(...)]";
const NO_CONTENT_MSG: &str = "FastAPI 204 No Content route returns a body, which raises a runtime error; return None or Response(status_code=204)";
const UPLOAD_GUARDS: &[&str] = &["max_size", "content-length", "content_length"];

pub struct ParamInfo<'a, 'tree> {
    pub name: &'a str,
    pub types: Names<'a>,
    pub default: Option<Node<'tree>>,
}

pub fn param_info<'a, 'tree>(parsed: &'a ParsedFile, param: Node<'tree>) -> ParamInfo<'a, 'tree> {
    ParamInfo {
        name: param_name(parsed, param),
        types: type_names(parsed, param.child_by_field_name("type")),
        default: param.child_by_field_name("value"),
    }
}

pub fn parameter_info<'a, 'tree>(parsed: &'a ParsedFile, function: Node<'tree>) -> Vec<ParamInfo<'a, 'tree>> {
    function
        .child_by_field_name("parameters")
        .map(children)
        .unwrap_or_default()
        .into_iter()
        .map(|param| param_info(parsed, param))
        .collect()
}

fn raises_http_exception(parsed: &ParsedFile, try_body: Option<Node<'_>>) -> bool {
    let Some(body) = try_body else {
        return false;
    };
    owned_nodes(body, SCOPE_BREAK).into_iter().any(|node| {
        if node.kind() != "raise_statement" {
            return false;
        }
        let Some(expr) = node.named_child(0) else {
            return false;
        };
        let target = if expr.kind() == CALL {
            callee(parsed, expr)
        } else {
            std::borrow::Cow::Borrowed(parsed.node_text(expr))
        };
        tail(&target) == "HTTPException"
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
        .filter(|node| node.kind() == "identifier")
        .map(|node| parsed.node_text(node))
        .collect();
    (false, names)
}

fn block_has_raise(clause: Node<'_>) -> bool {
    children(clause)
        .into_iter()
        .find(|child| child.kind() == "block")
        .is_some_and(|block| {
            owned_nodes(block, SCOPE_BREAK)
                .into_iter()
                .any(|node| node.kind() == "raise_statement")
        })
}

fn try_http_exc_finding(parsed: &ParsedFile, statement: Node<'_>) -> Option<Finding> {
    if statement.kind() != "try_statement" || !raises_http_exception(parsed, statement.child_by_field_name("body")) {
        return None;
    }
    let mut reraised = false;
    for clause in children(statement) {
        if clause.kind() != "except_clause" {
            continue;
        }
        let (bare, names) = except_names(parsed, clause);
        if names.contains("HTTPException") && block_has_raise(clause) {
            reraised = true;
        } else if (bare || names.iter().any(|name| BROAD_EXCEPTS.contains(name))) && !reraised {
            return Some(finding(
                parsed,
                line_of(clause),
                super::fastapi_lifecycle::CHECK_ID,
                Severity::Error,
                HTTP_EXC_MSG,
            ));
        }
    }
    None
}

pub fn http_exception_findings(parsed: &ParsedFile, body: Node<'_>) -> Vec<Finding> {
    if !parsed.text.contains("HTTPException") || !parsed.text.contains("except") {
        return Vec::new();
    }
    owned_nodes(body, SCOPE_BREAK)
        .into_iter()
        .filter_map(|statement| try_http_exc_finding(parsed, statement))
        .collect()
}

pub fn legacy_param_findings(parsed: &ParsedFile, params: &[ParamInfo<'_, '_>], bindings: &Bindings) -> Vec<Finding> {
    let mut findings = Vec::new();
    for param in params {
        let Some(default) = param.default.filter(|default| default.kind() == CALL) else {
            continue;
        };
        let qualified = qualified_callee(&callee(parsed, default), bindings).unwrap_or_default();
        let name = tail(&qualified);
        if qualified.starts_with("fastapi.") && LEGACY_PARAM_FUNCS.contains(&name) {
            findings.push(finding(
                parsed,
                line_of(default),
                super::fastapi_lifecycle::CHECK_ID,
                Severity::Warning,
                LEGACY_MSG.replace("{name}", name),
            ));
        }
    }
    findings
}

fn is_depends_helper(params: &[ParamInfo<'_, '_>], bindings: &Bindings, parsed: &ParsedFile) -> bool {
    params.iter().any(|param| {
        let qualified = param
            .default
            .filter(|default| default.kind() == CALL)
            .map(|default| qualified_callee(&callee(parsed, default), bindings).unwrap_or_default())
            .unwrap_or_default();
        param.types.contains("Depends") || (qualified.starts_with("fastapi.") && tail(&qualified) == "Depends")
    })
}

pub fn depends_helper_findings(parsed: &ParsedFile, bindings: &Bindings, route_ids: &FxHashSet<usize>) -> Vec<Finding> {
    if !parsed.text.contains("Depends") {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for function in parsed.nodes_of(&["function_definition"]) {
        if route_ids.contains(&function.start_byte()) {
            continue;
        }
        let params = parameter_info(parsed, function);
        if is_depends_helper(&params, bindings, parsed) {
            findings.extend(legacy_param_findings(parsed, &params, bindings));
        }
    }
    findings
}

pub fn is_unbounded_upload_read(parsed: &ParsedFile, args: Option<Node<'_>>) -> bool {
    let Some(args) = args else {
        return false;
    };
    let items: Vec<_> = children(args)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .collect();
    if items.is_empty() {
        return true;
    }
    let value = if items[0].kind() == "keyword_argument" {
        items[0].child_by_field_name("value").unwrap_or(items[0])
    } else {
        items[0]
    };
    items.len() == 1 && trim_parens_space(parsed.node_text(value)) == "-1"
}

fn is_upload_guard_node(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node.kind() == "identifier" {
        let name = parsed.node_text(node);
        return name.starts_with("MAX_") || UPLOAD_GUARDS.iter().any(|guard| name.to_lowercase().contains(guard));
    }
    if node.kind() == "string" {
        let value = parsed.node_text(node).to_lowercase();
        return UPLOAD_GUARDS.iter().any(|guard| value.contains(guard));
    }
    false
}

pub fn has_upload_guard(parsed: &ParsedFile, body: Node<'_>) -> bool {
    owned_nodes(body, SCOPE_BREAK)
        .into_iter()
        .any(|node| is_upload_guard_node(parsed, node))
}

fn dec_has_204_status(parsed: &ParsedFile, decorator: Node<'_>) -> bool {
    let Some(arguments) = decorator.child_by_field_name("arguments") else {
        return false;
    };
    children(arguments).into_iter().any(|child| {
        if child.kind() != "keyword_argument" || text(parsed, child.child_by_field_name("name")) != "status_code" {
            return false;
        }
        let value = text(parsed, child.child_by_field_name("value")).trim();
        value == "204" || value.ends_with("HTTP_204_NO_CONTENT") || value.ends_with(".NO_CONTENT")
    })
}

fn is_204_route(parsed: &ParsedFile, route_decorators: &[Node<'_>]) -> bool {
    route_decorators
        .iter()
        .any(|decorator| dec_has_204_status(parsed, *decorator))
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

pub fn no_content_return_findings(parsed: &ParsedFile, body: Node<'_>, route_decorators: &[Node<'_>]) -> Vec<Finding> {
    if !is_204_route(parsed, route_decorators) {
        return Vec::new();
    }
    owned_nodes(body, SCOPE_BREAK)
        .into_iter()
        .filter(|node| node.kind() == "return_statement" && returns_non_none_body(parsed, *node))
        .map(|node| {
            finding(
                parsed,
                line_of(node),
                super::fastapi_lifecycle::CHECK_ID,
                Severity::Error,
                NO_CONTENT_MSG,
            )
        })
        .collect()
}
