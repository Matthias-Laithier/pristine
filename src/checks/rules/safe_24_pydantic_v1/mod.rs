mod receivers;
pub mod rules;
pub mod types;

#[cfg(test)]
mod tests;

use std::collections::HashMap;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::boundaries::data_flow::common::{assignment_statement, finding_at};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::python_calls::{import_bindings, keyword_values, positional_arguments};
use crate::syntax::{ParsedFile, named_children};
use types::{is_optional_type, qualified_or_raw};

pub const CHECK_ID: &str = "SAFE-24";
pub const JSON_ENCODERS_MSG: &str =
    "json_encoders is deprecated in Pydantic v2; use @field_serializer or Annotated[..., PlainSerializer(...)]";
pub const CONSTRUCT_MSG: &str =
    "model_construct() bypasses Pydantic validation; use model_validate() for untrusted data";
pub const FIELD_NONE_MSG: &str = "Field(default=None) contradicts non-optional type annotation; make the type optional \
                                  (T | None) or provide a valid default";
const V1_TOKENS: &str = "pydantic.v1 validator Config json_encoders Field model_construct parse_obj parse_raw \
                         parse_file from_orm update_forward_refs dict json copy schema schema_json";

const MODEL_BASES: &[&str] = &["pydantic.BaseModel", "pydantic_settings.BaseSettings"];

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Deprecated Pydantic v1 APIs",
    summary: "Deprecated Pydantic v1 imports (pydantic.v1), decorators (@validator, @root_validator), inner 'class \
              Config', v1 methods (.parse_obj, .parse_raw, .parse_file, .from_orm, .update_forward_refs, and \
              receiver-proven .dict, .json, .copy, .schema, .schema_json), ConfigDict(json_encoders=...), \
              contradictory Field(default=None) on non-optional types, and model_construct() validation bypasses in \
              non-test code.",
    languages: CheckLanguages::PythonOnly,
    run: check_pydantic_v1,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

fn may_use_pydantic_v1(parsed: &ParsedFile) -> bool {
    if parsed.language != crate::syntax::Language::Python {
        return false;
    }
    let text = &parsed.text;
    if text.contains("model_construct") && !parsed.is_test {
        return true;
    }
    text.contains("pydantic") && V1_TOKENS.split(' ').any(|token| text.contains(token))
}

fn check_pydantic_v1(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_use_pydantic_v1(parsed) {
        return Vec::new();
    }
    let text = &parsed.text;
    let mut findings = Vec::new();
    if text.contains("pydantic.v1") {
        rules::v1_import_findings(parsed, &mut findings);
    }
    if !parsed.is_test && text.contains("model_construct") {
        rules::model_construct_findings(parsed, &mut findings);
    }
    let bindings = import_bindings(parsed);
    if bindings.values().any(|target| {
        target == "pydantic" || target.starts_with("pydantic.") || target.starts_with("pydantic_settings.")
    }) {
        rules::binding_findings(parsed, &bindings, text, &mut findings);
    }
    findings.sort_by_key(|finding| finding.line);
    findings
}

fn is_model_base(
    parsed: &ParsedFile,
    node: Node<'_>,
    names: &FxHashSet<String>,
    bindings: &HashMap<String, String>,
) -> bool {
    let raw = parsed.node_text(node);
    names.contains(raw) || MODEL_BASES.contains(&qualified_or_raw(raw, bindings).as_str())
}

fn new_models<'tree>(
    parsed: &ParsedFile,
    classes: &[Node<'tree>],
    node_ids: &FxHashSet<usize>,
    names: &FxHashSet<String>,
    bindings: &HashMap<String, String>,
) -> Vec<Node<'tree>> {
    classes
        .iter()
        .copied()
        .filter(|class| !node_ids.contains(&class.start_byte()))
        .filter(|class| {
            class
                .child_by_field_name("superclasses")
                .map(named_children)
                .unwrap_or_default()
                .into_iter()
                .any(|base| is_model_base(parsed, base, names, bindings))
        })
        .collect()
}

fn register_model(
    parsed: &ParsedFile,
    class: Node<'_>,
    names: &mut FxHashSet<String>,
    node_ids: &mut FxHashSet<usize>,
) {
    node_ids.insert(class.start_byte());
    let name = parsed.text_of(class.child_by_field_name("name")).unwrap_or("");
    if !name.is_empty() {
        names.insert(name.to_string());
    }
}

pub(super) fn model_state(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
) -> (FxHashSet<String>, FxHashSet<usize>) {
    if !parsed.has_kind("class_definition") {
        return (FxHashSet::default(), FxHashSet::default());
    }
    let classes = parsed.nodes_of(&["class_definition"]);
    let mut names: FxHashSet<String> = FxHashSet::default();
    let mut node_ids: FxHashSet<usize> = FxHashSet::default();
    loop {
        let added = new_models(parsed, &classes, &node_ids, &names, bindings);
        if added.is_empty() {
            return (names, node_ids);
        }
        for class in &added {
            register_model(parsed, *class, &mut names, &mut node_ids);
        }
    }
}

fn field_has_none_default(parsed: &ParsedFile, args_node: Option<Node<'_>>) -> bool {
    let Some(args_node) = args_node else {
        return false;
    };
    let args = named_children(args_node);
    if let Some(default) = keyword_values(&parsed.text, &args).get("default") {
        return default.kind() == "none";
    }
    positional_arguments(&args)
        .first()
        .is_some_and(|first| first.kind() == "none")
}

pub(super) fn field_none_finding(
    parsed: &ParsedFile,
    stmt: Node<'_>,
    bindings: &HashMap<String, String>,
) -> Option<Finding> {
    let assign = assignment_statement(stmt)?;
    let right = assign
        .child_by_field_name("right")
        .filter(|right| right.kind() == "call")?;
    let callee = callee_of(&parsed.text, right);
    if qualified_or_raw(&callee, bindings).rsplit('.').next().unwrap_or("") != "Field" {
        return None;
    }
    if !field_has_none_default(parsed, right.child_by_field_name("arguments")) {
        return None;
    }
    if is_optional_type(parsed, assign.child_by_field_name("type")) {
        return None;
    }
    Some(finding_at(parsed, right, CHECK_ID, Severity::Error, FIELD_NONE_MSG))
}
