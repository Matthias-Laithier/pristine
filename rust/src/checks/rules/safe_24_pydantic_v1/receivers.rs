use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::CHECK_ID;
use super::types::{annotation_model_name, is_model_construction, parameter_name};
use crate::checks::boundaries::data_flow::common::{extend_findings, finding_at, method_fix};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::owned_nodes;
use crate::syntax::{ParsedFile, named_children};

const SCOPE_BREAK: &[&str] = &["function_definition", "class_definition", "lambda"];
const RECEIVER_V1_METHODS: &[(&str, &str)] = &[
    ("dict", "use 'model_dump()' in Pydantic v2"),
    ("json", "use 'model_dump_json()' in Pydantic v2"),
    ("copy", "use 'model_copy()' in Pydantic v2"),
    ("schema", "use 'model_json_schema()' in Pydantic v2"),
    (
        "schema_json",
        "use 'json.dumps(Model.model_json_schema())' in Pydantic v2",
    ),
];

pub(super) fn mentions_receiver_method(text: &str) -> bool {
    RECEIVER_V1_METHODS.iter().any(|(method, _)| text.contains(method))
}

fn add_typed_params(
    parsed: &ParsedFile,
    params: Node<'_>,
    model_names: &FxHashSet<String>,
    result: &mut FxHashSet<String>,
) {
    for param in named_children(params) {
        if annotation_model_name(parsed, param.child_by_field_name("type"), model_names).is_none() {
            continue;
        }
        if let Some(name) = parameter_name(parsed, param) {
            result.insert(name.to_string());
        }
    }
}

fn model_var_name(parsed: &ParsedFile, node: Node<'_>, model_names: &FxHashSet<String>) -> Option<String> {
    if node.kind() != "assignment" {
        return None;
    }
    let left = node
        .child_by_field_name("left")
        .filter(|left| left.kind() == "identifier")?;
    let var = parsed.node_text(left);
    if var.is_empty() {
        return None;
    }
    let annotated = annotation_model_name(parsed, node.child_by_field_name("type"), model_names).is_some();
    let constructed = is_model_construction(parsed, node.child_by_field_name("right"), model_names);
    (annotated || constructed).then(|| var.to_string())
}

fn add_model_vars(
    parsed: &ParsedFile,
    scope: Node<'_>,
    model_names: &FxHashSet<String>,
    result: &mut FxHashSet<String>,
) {
    let body = scope.child_by_field_name("body").unwrap_or(scope);
    for node in owned_nodes(body, SCOPE_BREAK) {
        if let Some(var) = model_var_name(parsed, node, model_names) {
            result.insert(var);
        }
    }
}

fn scope_model_vars(
    parsed: &ParsedFile,
    scope: Node<'_>,
    model_names: &FxHashSet<String>,
    in_model_class: bool,
) -> FxHashSet<String> {
    let mut result: FxHashSet<String> = FxHashSet::default();
    if in_model_class {
        result.insert("self".to_string());
        result.insert("cls".to_string());
    }
    if let Some(params) = scope.child_by_field_name("parameters") {
        add_typed_params(parsed, params, model_names, &mut result);
    }
    add_model_vars(parsed, scope, model_names, &mut result);
    result
}

fn receiver_method_finding(
    parsed: &ParsedFile,
    node: Node<'_>,
    model_names: &FxHashSet<String>,
    model_vars: &FxHashSet<String>,
) -> Option<Finding> {
    if node.kind() != "call" {
        return None;
    }
    let function = node
        .child_by_field_name("function")
        .filter(|fun| fun.kind() == "attribute")?;
    let method = parsed.text_of(function.child_by_field_name("attribute")).unwrap_or("");
    let fix = method_fix(RECEIVER_V1_METHODS, method)?;
    let object = function.child_by_field_name("object");
    let object_text = parsed.text_of(object).unwrap_or("");
    let proven = model_names.contains(object_text)
        || model_vars.contains(object_text)
        || is_model_construction(parsed, object, model_names);
    proven.then(|| {
        finding_at(
            parsed,
            node,
            CHECK_ID,
            Severity::Error,
            format!("deprecated Pydantic v1 method '.{method}()'; {fix}"),
        )
    })
}

fn receiver_findings(
    parsed: &ParsedFile,
    scope: Node<'_>,
    model_names: &FxHashSet<String>,
    model_vars: &FxHashSet<String>,
    findings: &mut Vec<Finding>,
) {
    let body = scope.child_by_field_name("body").unwrap_or(scope);
    extend_findings(owned_nodes(body, SCOPE_BREAK), findings, |node| {
        receiver_method_finding(parsed, node, model_names, model_vars)
    });
}

pub(super) fn receiver_v1_findings(
    parsed: &ParsedFile,
    names: &(FxHashSet<String>, FxHashSet<usize>),
    findings: &mut Vec<Finding>,
) {
    let (model_names, model_ids) = names;
    if model_names.is_empty() {
        return;
    }
    let module_vars = scope_model_vars(parsed, parsed.root(), model_names, false);
    receiver_findings(parsed, parsed.root(), model_names, &module_vars, findings);
    for function in parsed.nodes_of(&["function_definition"]) {
        let mut fn_vars = module_vars.clone();
        let in_model_class = std::iter::successors(function.parent(), |ancestor| ancestor.parent())
            .find(|ancestor| ancestor.kind() == "class_definition")
            .map(|class| class.start_byte())
            .is_some_and(|id| model_ids.contains(&id));
        fn_vars.extend(scope_model_vars(parsed, function, model_names, in_model_class));
        receiver_findings(parsed, function, model_names, &fn_vars, findings);
    }
}
