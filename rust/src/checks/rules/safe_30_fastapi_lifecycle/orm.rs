use crate::syntax::parsing::{owned_nodes, subtree_nodes};

use super::params::ParamInfo;
use crate::checks::boundaries::backend::common::{
    CALL, FASTAPI_CHECK_ID, Finding, LazyLock, Names, Node, ParsedFile, SCOPE_BREAK, Targets, attribute_call, callee,
    children, keyword_values, line_of, positional_arguments, tail, text, token_set, unwrap_expr, warning,
};

pub static ORM_TEXT: &[&str] = &[".get(", ".scalar(", ".scalars(", ".scalar_one(", ".scalar_one_or_none("];
static ORM_SCALAR_METHODS: LazyLock<Targets> = LazyLock::new(|| token_set("scalar scalar_one scalar_one_or_none"));
static SESSION_NAMES: LazyLock<Targets> = LazyLock::new(|| token_set("session db db_session async_session"));
static SESSION_TYPES: LazyLock<Targets> = LazyLock::new(|| token_set("Session AsyncSession"));
static SA_BASES: LazyLock<Targets> = LazyLock::new(|| token_set("Base DeclarativeBase AsyncAttrs SQLModel"));

const ORM_MESSAGE: &str = "returning ORM models directly without response_model risks MissingGreenlet lazy loads and leaking internal columns; serialize via a Pydantic response model";

pub fn orm_return_findings<'a, 'tree>(
    parsed: &'a ParsedFile,
    function: Node<'tree>,
    body: Node<'tree>,
    route_decorators: &[Node<'tree>],
    params: &[ParamInfo<'a, 'tree>],
) -> Vec<Finding> {
    if !parsed.text.contains("sqlalchemy") || has_response_model(parsed, route_decorators) {
        return Vec::new();
    }
    if !is_unsafe_return_type(parsed, function, body) {
        return Vec::new();
    }
    let session_vars = session_variables(params);
    let mut orm_vars = Names::default();
    let mut findings = Vec::new();
    for node in owned_nodes(body, SCOPE_BREAK) {
        match node.kind() {
            "assignment" => update_orm_vars(parsed, node, &session_vars, &mut orm_vars),
            "return_statement" => findings.extend(return_finding(parsed, node, &session_vars, &orm_vars)),
            _ => {}
        }
    }
    findings
}

fn has_response_model(parsed: &ParsedFile, route_decorators: &[Node<'_>]) -> bool {
    route_decorators.iter().any(|expr| {
        let Some(arguments) = expr.child_by_field_name("arguments") else {
            return false;
        };
        let keywords = keyword_values(parsed, &children(arguments));
        keywords
            .get("response_model")
            .is_some_and(|model| model.kind() != "none")
    })
}

fn session_variables<'a>(params: &[ParamInfo<'a, '_>]) -> Names<'a> {
    let mut names: Names<'a> = SESSION_NAMES.iter().copied().collect();
    let typed = params.iter().filter(|param| !param.name.is_empty());
    names.extend(
        typed
            .filter(|param| param.types.iter().any(|name| SESSION_TYPES.contains(*name)))
            .map(|p| p.name),
    );
    names
}

fn return_finding(
    parsed: &ParsedFile,
    statement: Node<'_>,
    session_vars: &Names<'_>,
    orm_vars: &Names<'_>,
) -> Option<Finding> {
    let value = unwrap_expr(statement.named_child(0))?;
    let orm = is_orm_result_call(parsed, Some(value), session_vars)
        || (value.kind() == "identifier" && orm_vars.contains(parsed.node_text(value)));
    orm.then(|| warning(parsed, line_of(statement), FASTAPI_CHECK_ID, ORM_MESSAGE))
}

fn orm_model_names<'a>(parsed: &'a ParsedFile, body: Node<'_>) -> Names<'a> {
    let definitions = parsed.nodes_of(&["class_definition"]);
    let mut names: Names<'a> = definitions
        .into_iter()
        .filter(|definition| {
            let bases = definition.child_by_field_name("superclasses").map(children);
            bases
                .unwrap_or_default()
                .into_iter()
                .any(|base| SA_BASES.contains(tail(parsed.node_text(base))))
        })
        .map(|definition| text(parsed, definition.child_by_field_name("name")))
        .collect();
    let calls = owned_nodes(body, SCOPE_BREAK)
        .into_iter()
        .filter(|node| node.kind() == CALL);
    names.extend(calls.filter_map(|node| queried_model(parsed, node)));
    names
}

fn queried_model<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    if !matches!(tail(&callee(parsed, call)), "get" | "select") {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let model = positional_arguments(&children(arguments)).first().copied();
    model
        .filter(|model| model.kind() == "identifier")
        .map(|model| parsed.node_text(model))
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
    let models = orm_model_names(parsed, body);
    return_names.iter().any(|name| models.contains(name))
}

fn is_orm_result_call(parsed: &ParsedFile, expr: Option<Node<'_>>, session_vars: &Names<'_>) -> bool {
    let Some(call) = unwrap_expr(expr).filter(|call| call.kind() == CALL) else {
        return false;
    };
    let Some((function, method)) = attribute_call(parsed, call) else {
        return false;
    };
    if ORM_SCALAR_METHODS.contains(method) {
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
