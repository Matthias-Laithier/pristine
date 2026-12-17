use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{owned_nodes, subtree_nodes};
use crate::syntax::{ParsedFile, line_of};

use super::common::{
    CALL, Names, SCOPE_BREAK, callee, children, finding, keyword_values, positional_arguments, tail, text, unwrap_expr,
};
use super::fastapi_routes::ParamInfo;

pub const ORM_RETURN_TOKENS: &[&str] = &[".get(", ".scalar(", ".scalars(", ".scalar_one(", ".scalar_one_or_none("];
const ORM_SCALAR_METHODS: &[&str] = &["scalar", "scalar_one", "scalar_one_or_none"];
const SESSION_NAMES: &[&str] = &["session", "db", "db_session", "async_session"];
const SESSION_TYPES: &[&str] = &["Session", "AsyncSession"];
const SA_BASES: &[&str] = &["Base", "DeclarativeBase", "AsyncAttrs", "SQLModel"];
const ORM_MSG: &str = "returning ORM models directly without response_model risks MissingGreenlet lazy loads and leaking internal columns; serialize via a Pydantic response model";

fn has_response_model(parsed: &ParsedFile, route_decorators: &[Node<'_>]) -> bool {
    route_decorators.iter().any(|expr| {
        let Some(arguments) = expr.child_by_field_name("arguments") else {
            return false;
        };
        keyword_values(parsed, &children(arguments))
            .get("response_model")
            .is_some_and(|model| model.kind() != "none")
    })
}

fn orm_model_names<'a>(parsed: &'a ParsedFile, body: Node<'_>) -> Names<'a> {
    let mut names: Names<'a> = parsed
        .nodes_of(&["class_definition"])
        .into_iter()
        .filter(|definition| {
            definition
                .child_by_field_name("superclasses")
                .map(children)
                .unwrap_or_default()
                .into_iter()
                .any(|base| SA_BASES.contains(&tail(parsed.node_text(base))))
        })
        .map(|definition| text(parsed, definition.child_by_field_name("name")))
        .collect();
    for node in owned_nodes(body, SCOPE_BREAK) {
        if node.kind() != CALL {
            continue;
        }
        let Some(arguments) = node.child_by_field_name("arguments") else {
            continue;
        };
        let raw = callee(parsed, node);
        let method = tail(&raw);
        if !matches!(method, "get" | "select") {
            continue;
        }
        let positional = positional_arguments(&children(arguments));
        if let Some(model) = positional.first().filter(|model| model.kind() == "identifier") {
            names.insert(parsed.node_text(*model));
        }
    }
    names
}

fn is_unsafe_return_type(parsed: &ParsedFile, function: Node<'_>, body: Node<'_>) -> bool {
    let Some(return_type) = function.child_by_field_name("return_type") else {
        return true;
    };
    let return_names: Names<'_> = subtree_nodes(return_type)
        .into_iter()
        .filter(|node| node.kind() == "identifier")
        .map(|node| parsed.node_text(node))
        .collect();
    if return_names.contains("Any") {
        return true;
    }
    let model_names = orm_model_names(parsed, body);
    return_names.iter().any(|name| model_names.contains(name))
}

fn is_orm_result_call(parsed: &ParsedFile, expr: Option<Node<'_>>, session_vars: &Names<'_>) -> bool {
    let Some(call) = unwrap_expr(expr).filter(|call| call.kind() == CALL) else {
        return false;
    };
    let Some(function) = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "attribute")
    else {
        return false;
    };
    let method = text(parsed, function.child_by_field_name("attribute"));
    if ORM_SCALAR_METHODS.contains(&method) {
        return true;
    }
    let object = unwrap_expr(function.child_by_field_name("object"));
    if method == "all"
        && let Some(object) = object.filter(|object| object.kind() == CALL)
    {
        return tail(&callee(parsed, object)) == "scalars";
    }
    method == "get" && object.is_some_and(|object| session_vars.contains(tail(parsed.node_text(object))))
}

fn update_orm_vars<'a>(parsed: &'a ParsedFile, node: Node<'_>, session_vars: &Names<'a>, orm_vars: &mut Names<'a>) {
    let Some(left) = node
        .child_by_field_name("left")
        .filter(|left| left.kind() == "identifier")
    else {
        return;
    };
    let name = parsed.node_text(left);
    if is_orm_result_call(parsed, node.child_by_field_name("right"), session_vars) {
        orm_vars.insert(name);
    } else {
        orm_vars.remove(name);
    }
}

pub fn orm_return_findings<'a, 'tree>(
    parsed: &'a ParsedFile,
    function: Node<'tree>,
    body: Node<'tree>,
    route_decorators: &[Node<'tree>],
    params: &[ParamInfo<'a, 'tree>],
) -> Vec<Finding> {
    if !parsed.text.contains("sqlalchemy")
        || has_response_model(parsed, route_decorators)
        || !is_unsafe_return_type(parsed, function, body)
    {
        return Vec::new();
    }
    let mut session_vars: Names<'a> = SESSION_NAMES.iter().copied().collect();
    session_vars.extend(
        params
            .iter()
            .filter(|param| !param.name.is_empty() && param.types.iter().any(|name| SESSION_TYPES.contains(name)))
            .map(|param| param.name),
    );
    let mut orm_vars = Names::default();
    let mut findings = Vec::new();
    for node in owned_nodes(body, SCOPE_BREAK) {
        if node.kind() == "assignment" {
            update_orm_vars(parsed, node, &session_vars, &mut orm_vars);
            continue;
        }
        if node.kind() != "return_statement" {
            continue;
        }
        let Some(value) = node.named_child(0) else {
            continue;
        };
        let value = unwrap_expr(Some(value));
        let is_orm = is_orm_result_call(parsed, value, &session_vars)
            || value.is_some_and(|value| value.kind() == "identifier" && orm_vars.contains(parsed.node_text(value)));
        if is_orm {
            findings.push(finding(
                parsed,
                line_of(node),
                super::fastapi_lifecycle::CHECK_ID,
                Severity::Warning,
                ORM_MSG,
            ));
        }
    }
    findings
}
