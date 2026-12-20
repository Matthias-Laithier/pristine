use std::collections::HashMap;

use tree_sitter::Node;

use super::receivers::{mentions_receiver_method, receiver_v1_findings};
use super::types::qualified_or_raw;
use super::{CHECK_ID, CONSTRUCT_MSG, JSON_ENCODERS_MSG};
use super::{field_none_finding, model_state};
use crate::checks::boundaries::data_flow::common::{class_findings, extend_findings, finding_at, method_fix};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::python_calls::keyword_values;
use crate::syntax::{ParsedFile, named_children};
use rustc_hash::FxHashSet;

const V1_METHODS: &[(&str, &str)] = &[
    ("parse_obj", "use 'model_validate(...)' in Pydantic v2"),
    ("parse_raw", "use 'model_validate_json(...)' in Pydantic v2"),
    (
        "parse_file",
        "read the file and call 'model_validate_json(...)' in Pydantic v2",
    ),
    (
        "from_orm",
        "use 'model_validate(..., from_attributes=True)' in Pydantic v2",
    ),
    ("update_forward_refs", "use 'model_rebuild()' in Pydantic v2"),
];
const V1_DECORATORS: &[(&str, &str)] = &[
    ("pydantic.validator", "use '@field_validator' in Pydantic v2"),
    ("pydantic.root_validator", "use '@model_validator' in Pydantic v2"),
];

pub(super) fn v1_import_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    extend_findings(
        parsed.nodes_of(&["import_from_statement", "import_statement"]),
        findings,
        |node| {
            parsed
                .text_of(Some(node))
                .is_some_and(|text| text.contains("pydantic.v1"))
                .then(|| {
                    let message =
                        "imports deprecated 'pydantic.v1' compatibility layer; migrate directly to Pydantic v2";
                    finding_at(parsed, node, CHECK_ID, Severity::Error, message)
                })
        },
    );
}

fn decorator_name(parsed: &ParsedFile, expression: Node<'_>) -> String {
    if expression.kind() == "call" {
        return callee_of(&parsed.text, expression).to_string();
    }
    parsed.text_of(Some(expression)).unwrap_or("").to_string()
}

pub(super) fn decorator_findings(parsed: &ParsedFile, bindings: &HashMap<String, String>, findings: &mut Vec<Finding>) {
    extend_findings(parsed.nodes_of(&["decorator"]), findings, |decorator| {
        let expression = named_children(decorator).into_iter().next()?;
        let raw = decorator_name(parsed, expression);
        let fix = method_fix(V1_DECORATORS, &qualified_or_raw(&raw, bindings))?;
        let message = format!("deprecated Pydantic v1 decorator '@{raw}'; {fix}");
        Some(finding_at(parsed, decorator, CHECK_ID, Severity::Error, message))
    });
}

fn is_inner_config(parsed: &ParsedFile, child: Node<'_>) -> bool {
    child.kind() == "class_definition" && parsed.text_of(child.child_by_field_name("name")) == Some("Config")
}

fn config_findings_of(parsed: &ParsedFile, definition: Node<'_>, findings: &mut Vec<Finding>) {
    let Some(body) = definition.child_by_field_name("body") else {
        return;
    };
    extend_findings(named_children(body), findings, |child| {
        is_inner_config(parsed, child).then(|| {
            let message = "deprecated Pydantic v1 inner 'class Config'; use 'model_config = ConfigDict(...)'";
            finding_at(parsed, child, CHECK_ID, Severity::Error, message)
        })
    });
}

fn attribute_method<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    let function = call
        .child_by_field_name("function")
        .filter(|fun| fun.kind() == "attribute")?;
    parsed.text_of(function.child_by_field_name("attribute"))
}

pub(super) fn v1_method_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    extend_findings(parsed.nodes_of(&["call"]), findings, |call| {
        let method = attribute_method(parsed, call)?;
        let fix = method_fix(V1_METHODS, method)?;
        let message = format!("deprecated Pydantic v1 method '.{method}()'; {fix}");
        Some(finding_at(parsed, call, CHECK_ID, Severity::Error, message))
    });
}

pub(super) fn json_encoders_findings(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    findings: &mut Vec<Finding>,
) {
    extend_findings(parsed.nodes_of(&["call"]), findings, |call| {
        let callee = callee_of(&parsed.text, call);
        let is_config = qualified_or_raw(&callee, bindings).rsplit('.').next().unwrap_or("") == "ConfigDict";
        let args = is_config.then(|| call.child_by_field_name("arguments")).flatten()?;
        keyword_values(&parsed.text, &named_children(args))
            .contains_key("json_encoders")
            .then(|| finding_at(parsed, call, CHECK_ID, Severity::Warning, JSON_ENCODERS_MSG))
    });
}

pub(super) fn model_construct_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    extend_findings(parsed.nodes_of(&["call"]), findings, |call| {
        (attribute_method(parsed, call)? == "model_construct")
            .then(|| finding_at(parsed, call, CHECK_ID, Severity::Warning, CONSTRUCT_MSG))
    });
}

fn model_config_and_field_findings(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    text: &str,
    model_ids: &FxHashSet<usize>,
) -> (Vec<Finding>, Vec<Finding>) {
    let mut config_findings = Vec::new();
    let mut field_findings = Vec::new();
    let find_field = |stmt| field_none_finding(parsed, stmt, bindings);
    for definition in parsed.nodes_of(&["class_definition"]) {
        if !model_ids.contains(&definition.start_byte()) {
            continue;
        }
        if text.contains("Config") {
            config_findings_of(parsed, definition, &mut config_findings);
        }
        if text.contains("Field") {
            class_findings(definition, &mut field_findings, &find_field);
        }
    }
    (config_findings, field_findings)
}

pub(super) fn binding_findings(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    text: &str,
    findings: &mut Vec<Finding>,
) {
    if V1_METHODS.iter().any(|(name, _)| text.contains(name)) {
        v1_method_findings(parsed, findings);
    }
    if text.contains("validator") && parsed.has_kind("decorator") {
        decorator_findings(parsed, bindings, findings);
    }
    if text.contains("json_encoders") {
        json_encoders_findings(parsed, bindings, findings);
    }
    let state = model_state(parsed, bindings);
    let (config_findings, field_findings) = model_config_and_field_findings(parsed, bindings, text, &state.1);
    findings.extend(config_findings);
    if !state.0.is_empty() && mentions_receiver_method(text) {
        receiver_v1_findings(parsed, &state, findings);
    }
    findings.extend(field_findings);
}
