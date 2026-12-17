//! SAFE-24: deprecated Pydantic v1 APIs, including receiver-proven methods,
//! contradictory `Field(default=None)` on non-optional types, and
//! `model_construct()` validation bypasses.

use std::collections::HashMap;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::owned_nodes;
use crate::syntax::python_calls::{import_bindings, keyword_values, positional_arguments, qualified_callee};
use crate::syntax::{Language, ParsedFile, line_of, named_children};

pub const CHECK_ID: &str = "SAFE-24";

const JSON_ENCODERS_MSG: &str =
    "json_encoders is deprecated in Pydantic v2; use @field_serializer or Annotated[..., PlainSerializer(...)]";
const CONSTRUCT_MSG: &str = "model_construct() bypasses Pydantic validation; use model_validate() for untrusted data";
const MODEL_BASES: &[&str] = &["pydantic.BaseModel", "pydantic_settings.BaseSettings"];
const SCOPE_BREAK: &[&str] = &["function_definition", "class_definition", "lambda"];
const MODEL_FACTORIES: &[&str] = &["model_validate", "model_validate_json", "model_construct"];
const FIELD_NONE_MSG: &str = "Field(default=None) contradicts non-optional type annotation; make the type optional \
                              (T | None) or provide a valid default";
const V1_TOKENS: &[&str] = &[
    "pydantic.v1",
    "validator",
    "Config",
    "json_encoders",
    "Field",
    "model_construct",
    "parse_obj",
    "parse_raw",
    "parse_file",
    "from_orm",
    "update_forward_refs",
    "dict",
    "json",
    "copy",
    "schema",
    "schema_json",
];

pub const RECEIVER_V1_METHODS: &[(&str, &str)] = &[
    ("dict", "use 'model_dump()' in Pydantic v2"),
    ("json", "use 'model_dump_json()' in Pydantic v2"),
    ("copy", "use 'model_copy()' in Pydantic v2"),
    ("schema", "use 'model_json_schema()' in Pydantic v2"),
    (
        "schema_json",
        "use 'json.dumps(Model.model_json_schema())' in Pydantic v2",
    ),
];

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

fn method_fix(table: &'static [(&'static str, &'static str)], name: &str) -> Option<&'static str> {
    table.iter().find_map(|(method, fix)| (*method == name).then_some(*fix))
}

fn imports_pydantic(bindings: &HashMap<String, String>) -> bool {
    bindings.values().any(|target| {
        target == "pydantic" || target.starts_with("pydantic.") || target.starts_with("pydantic_settings.")
    })
}

fn is_model_base(
    parsed: &ParsedFile,
    node: Node<'_>,
    names: &FxHashSet<String>,
    bindings: &HashMap<String, String>,
) -> bool {
    let raw = parsed.node_text(node);
    names.contains(raw)
        || qualified_callee(raw, bindings).is_some_and(|qualified| MODEL_BASES.contains(&qualified.as_str()))
}

fn inherits_known_model(
    parsed: &ParsedFile,
    definition: Node<'_>,
    names: &FxHashSet<String>,
    bindings: &HashMap<String, String>,
) -> bool {
    definition
        .child_by_field_name("superclasses")
        .map(named_children)
        .unwrap_or_default()
        .into_iter()
        .any(|base| is_model_base(parsed, base, names, bindings))
}

fn collect_model_classes(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
) -> (FxHashSet<String>, FxHashSet<usize>) {
    let classes = parsed.nodes_of(&["class_definition"]);
    let mut names: FxHashSet<String> = FxHashSet::default();
    let mut node_ids: FxHashSet<usize> = FxHashSet::default();
    loop {
        let added: Vec<Node<'_>> = classes
            .iter()
            .copied()
            .filter(|class| {
                !node_ids.contains(&class.start_byte()) && inherits_known_model(parsed, *class, &names, bindings)
            })
            .collect();
        if added.is_empty() {
            return (names, node_ids);
        }
        for class in &added {
            node_ids.insert(class.start_byte());
            if let Some(name) = parsed.text_of(class.child_by_field_name("name")) {
                if !name.is_empty() {
                    names.insert(name.to_string());
                }
            }
        }
    }
}

fn unwrap_type(mut node: Option<Node<'_>>) -> Option<Node<'_>> {
    while let Some(current) = node {
        if matches!(current.kind(), "type" | "parenthesized_expression") && current.named_child_count() > 0 {
            node = current.named_child(0);
        } else {
            return Some(current);
        }
    }
    None
}

fn generic_parts<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> (String, Vec<Node<'a>>) {
    if node.kind() == "generic_type" && node.named_child_count() > 1 {
        let children = named_children(node);
        let head = parsed
            .text_of(children.first().copied())
            .unwrap_or("")
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_string();
        let args = named_children(children[1]);
        return (head, args);
    }
    if node.kind() == "subscript" {
        if let Some(base) = node.child_by_field_name("value") {
            let raw_args: Vec<Node<'a>> = parsed.child_nodes_by_field(node, "subscript");
            let args = if raw_args.len() == 1 && raw_args[0].kind() == "tuple" {
                named_children(raw_args[0])
            } else {
                raw_args
            };
            let head = parsed
                .text_of(Some(base))
                .unwrap_or("")
                .rsplit('.')
                .next()
                .unwrap_or("")
                .to_string();
            return (head, args);
        }
    }
    (String::new(), Vec::new())
}

fn annotation_model_name(
    parsed: &ParsedFile,
    type_node: Option<Node<'_>>,
    model_names: &FxHashSet<String>,
) -> Option<String> {
    let inner = unwrap_type(type_node)?;
    if inner.kind() == "identifier" {
        let name = parsed.text_of(Some(inner)).unwrap_or("");
        return model_names.contains(name).then(|| name.to_string());
    }
    if matches!(inner.kind(), "union_type" | "binary_operator") {
        return named_children(inner)
            .into_iter()
            .find_map(|child| annotation_model_name(parsed, Some(child), model_names));
    }
    let (base, args) = generic_parts(parsed, inner);
    if matches!(base.as_str(), "Optional" | "Annotated") && !args.is_empty() {
        return annotation_model_name(parsed, args.first().copied(), model_names);
    }
    None
}

fn is_optional_type(parsed: &ParsedFile, type_node: Option<Node<'_>>) -> bool {
    let Some(inner) = unwrap_type(type_node) else {
        return true;
    };
    if inner.kind() == "none" {
        return true;
    }
    if matches!(inner.kind(), "identifier" | "attribute") {
        let name = parsed.text_of(Some(inner)).unwrap_or("");
        if matches!(name.rsplit('.').next().unwrap_or(""), "Any" | "object" | "None") {
            return true;
        }
    }
    if matches!(inner.kind(), "union_type" | "binary_operator") {
        return named_children(inner)
            .into_iter()
            .any(|child| is_optional_type(parsed, Some(child)));
    }
    let (base, args) = generic_parts(parsed, inner);
    if base == "Optional" {
        return true;
    }
    if base == "Union" {
        return args.into_iter().any(|arg| is_optional_type(parsed, Some(arg)));
    }
    base == "Annotated" && args.first().is_some_and(|arg| is_optional_type(parsed, Some(*arg)))
}

fn is_model_construction(parsed: &ParsedFile, node: Option<Node<'_>>, model_names: &FxHashSet<String>) -> bool {
    let Some(node) = node.filter(|node| node.kind() == "call") else {
        return false;
    };
    let callee = callee_of(&parsed.text, node);
    if model_names.contains(callee.as_ref()) {
        return true;
    }
    match callee.rsplit_once('.') {
        Some((receiver, method)) => model_names.contains(receiver) && MODEL_FACTORIES.contains(&method),
        None => false,
    }
}

fn parameter_name<'a>(parsed: &'a ParsedFile, param: Node<'_>) -> Option<&'a str> {
    let mut node = param.child_by_field_name("name");
    if node.is_none() && param.kind() == "typed_parameter" {
        node = named_children(param)
            .into_iter()
            .find(|child| child.kind() == "identifier");
    }
    parsed.text_of(node)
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
        for param in named_children(params) {
            if annotation_model_name(parsed, param.child_by_field_name("type"), model_names).is_none() {
                continue;
            }
            if let Some(name) = parameter_name(parsed, param) {
                result.insert(name.to_string());
            }
        }
    }
    let body = scope.child_by_field_name("body").unwrap_or(scope);
    for node in owned_nodes(body, SCOPE_BREAK) {
        if node.kind() != "assignment" {
            continue;
        }
        let Some(left) = node
            .child_by_field_name("left")
            .filter(|left| left.kind() == "identifier")
        else {
            continue;
        };
        let var = parsed.node_text(left);
        if var.is_empty() {
            continue;
        }
        if annotation_model_name(parsed, node.child_by_field_name("type"), model_names).is_some()
            || is_model_construction(parsed, node.child_by_field_name("right"), model_names)
        {
            result.insert(var.to_string());
        }
    }
    result
}

fn enclosing_class_id(node: Node<'_>) -> Option<usize> {
    let mut parent = node.parent();
    while let Some(current) = parent {
        if current.kind() == "class_definition" {
            return Some(current.start_byte());
        }
        parent = current.parent();
    }
    None
}

fn receiver_findings(
    parsed: &ParsedFile,
    scope: Node<'_>,
    model_names: &FxHashSet<String>,
    model_vars: &FxHashSet<String>,
    findings: &mut Vec<Finding>,
) {
    let body = scope.child_by_field_name("body").unwrap_or(scope);
    for node in owned_nodes(body, SCOPE_BREAK) {
        if node.kind() != "call" {
            continue;
        }
        let Some(function) = node
            .child_by_field_name("function")
            .filter(|fn_node| fn_node.kind() == "attribute")
        else {
            continue;
        };
        let method = parsed.text_of(function.child_by_field_name("attribute")).unwrap_or("");
        let Some(fix) = method_fix(RECEIVER_V1_METHODS, method) else {
            continue;
        };
        let object = function.child_by_field_name("object");
        let object_text = parsed.text_of(object).unwrap_or("");
        if model_names.contains(object_text)
            || model_vars.contains(object_text)
            || is_model_construction(parsed, object, model_names)
        {
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(node),
                CHECK_ID,
                Severity::Error,
                format!("deprecated Pydantic v1 method '.{method}()'; {fix}"),
            ));
        }
    }
}

fn receiver_v1_findings(
    parsed: &ParsedFile,
    model_names: &FxHashSet<String>,
    model_ids: &FxHashSet<usize>,
    findings: &mut Vec<Finding>,
) {
    if model_names.is_empty() {
        return;
    }
    let module_vars = scope_model_vars(parsed, parsed.root(), model_names, false);
    receiver_findings(parsed, parsed.root(), model_names, &module_vars, findings);
    for function in parsed.nodes_of(&["function_definition"]) {
        let mut fn_vars = module_vars.clone();
        let in_model_class = enclosing_class_id(function).is_some_and(|id| model_ids.contains(&id));
        fn_vars.extend(scope_model_vars(parsed, function, model_names, in_model_class));
        receiver_findings(parsed, function, model_names, &fn_vars, findings);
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

fn field_none_finding(parsed: &ParsedFile, stmt: Node<'_>, bindings: &HashMap<String, String>) -> Option<Finding> {
    let assign = if stmt.kind() == "expression_statement" && stmt.named_child_count() > 0 {
        stmt.named_child(0)?
    } else {
        stmt
    };
    if assign.kind() != "assignment" {
        return None;
    }
    let right = assign
        .child_by_field_name("right")
        .filter(|right| right.kind() == "call")?;
    let callee = callee_of(&parsed.text, right);
    let qualified = qualified_callee(&callee, bindings).unwrap_or_else(|| callee.to_string());
    if qualified.rsplit('.').next().unwrap_or("") != "Field"
        || !field_has_none_default(parsed, right.child_by_field_name("arguments"))
    {
        return None;
    }
    if is_optional_type(parsed, assign.child_by_field_name("type")) {
        return None;
    }
    Some(Finding::code(
        parsed.path.clone(),
        line_of(right),
        CHECK_ID,
        Severity::Error,
        FIELD_NONE_MSG,
    ))
}

fn field_none_findings(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    model_ids: &FxHashSet<usize>,
    findings: &mut Vec<Finding>,
) {
    for definition in parsed.nodes_of(&["class_definition"]) {
        if !model_ids.contains(&definition.start_byte()) {
            continue;
        }
        let Some(body) = definition.child_by_field_name("body") else {
            continue;
        };
        for stmt in named_children(body) {
            if let Some(finding) = field_none_finding(parsed, stmt, bindings) {
                findings.push(finding);
            }
        }
    }
}

fn v1_import_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    for node in parsed.nodes_of(&["import_from_statement", "import_statement"]) {
        if parsed
            .text_of(Some(node))
            .is_some_and(|text| text.contains("pydantic.v1"))
        {
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(node),
                CHECK_ID,
                Severity::Error,
                "imports deprecated 'pydantic.v1' compatibility layer; migrate directly to Pydantic v2",
            ));
        }
    }
}

fn decorator_findings(parsed: &ParsedFile, bindings: &HashMap<String, String>, findings: &mut Vec<Finding>) {
    for decorator in parsed.nodes_of(&["decorator"]) {
        let Some(expression) = named_children(decorator).into_iter().next() else {
            continue;
        };
        let raw = if expression.kind() == "call" {
            callee_of(&parsed.text, expression).to_string()
        } else {
            parsed.text_of(Some(expression)).unwrap_or("").to_string()
        };
        let qualified = qualified_callee(&raw, bindings).unwrap_or_default();
        if let Some(fix) = method_fix(V1_DECORATORS, &qualified) {
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(decorator),
                CHECK_ID,
                Severity::Error,
                format!("deprecated Pydantic v1 decorator '@{raw}'; {fix}"),
            ));
        }
    }
}

fn config_class_findings(parsed: &ParsedFile, model_ids: &FxHashSet<usize>, findings: &mut Vec<Finding>) {
    for definition in parsed.nodes_of(&["class_definition"]) {
        if !model_ids.contains(&definition.start_byte()) {
            continue;
        }
        let Some(body) = definition.child_by_field_name("body") else {
            continue;
        };
        for child in named_children(body) {
            if child.kind() == "class_definition" && parsed.text_of(child.child_by_field_name("name")) == Some("Config")
            {
                findings.push(Finding::code(
                    parsed.path.clone(),
                    line_of(child),
                    CHECK_ID,
                    Severity::Error,
                    "deprecated Pydantic v1 inner 'class Config'; use 'model_config = ConfigDict(...)'",
                ));
            }
        }
    }
}

fn v1_method_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    for call in parsed.nodes_of(&["call"]) {
        let Some(function) = call
            .child_by_field_name("function")
            .filter(|fun| fun.kind() == "attribute")
        else {
            continue;
        };
        let method = parsed.text_of(function.child_by_field_name("attribute")).unwrap_or("");
        if let Some(fix) = method_fix(V1_METHODS, method) {
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(call),
                CHECK_ID,
                Severity::Error,
                format!("deprecated Pydantic v1 method '.{method}()'; {fix}"),
            ));
        }
    }
}

fn json_encoders_findings(parsed: &ParsedFile, bindings: &HashMap<String, String>, findings: &mut Vec<Finding>) {
    for call in parsed.nodes_of(&["call"]) {
        let callee = callee_of(&parsed.text, call);
        let qualified = qualified_callee(&callee, bindings).unwrap_or_else(|| callee.to_string());
        if qualified.rsplit('.').next().unwrap_or("") != "ConfigDict" {
            continue;
        }
        let Some(args) = call.child_by_field_name("arguments") else {
            continue;
        };
        if keyword_values(&parsed.text, &named_children(args)).contains_key("json_encoders") {
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(call),
                CHECK_ID,
                Severity::Warning,
                JSON_ENCODERS_MSG,
            ));
        }
    }
}

fn model_construct_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    for call in parsed.nodes_of(&["call"]) {
        let Some(function) = call
            .child_by_field_name("function")
            .filter(|fun| fun.kind() == "attribute")
        else {
            continue;
        };
        if parsed.text_of(function.child_by_field_name("attribute")) == Some("model_construct") {
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(call),
                CHECK_ID,
                Severity::Warning,
                CONSTRUCT_MSG,
            ));
        }
    }
}

fn may_use_pydantic_v1(parsed: &ParsedFile) -> bool {
    if parsed.language != Language::Python {
        return false;
    }
    let text = &parsed.text;
    if text.contains("model_construct") && !parsed.is_test {
        return true;
    }
    text.contains("pydantic") && V1_TOKENS.iter().any(|token| text.contains(token))
}

fn check_pydantic_v1(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_use_pydantic_v1(parsed) {
        return Vec::new();
    }
    let text = &parsed.text;
    let mut findings = Vec::new();
    if text.contains("pydantic.v1") {
        v1_import_findings(parsed, &mut findings);
    }
    if !parsed.is_test && text.contains("model_construct") {
        model_construct_findings(parsed, &mut findings);
    }
    let bindings = import_bindings(parsed);
    if !imports_pydantic(&bindings) {
        findings.sort_by_key(|finding| finding.line);
        return findings;
    }
    if V1_METHODS.iter().any(|(method, _)| text.contains(method)) {
        v1_method_findings(parsed, &mut findings);
    }
    if text.contains("validator") && parsed.has_kind("decorator") {
        decorator_findings(parsed, &bindings, &mut findings);
    }
    if text.contains("json_encoders") {
        json_encoders_findings(parsed, &bindings, &mut findings);
    }
    let (model_names, model_ids) = if parsed.has_kind("class_definition") {
        collect_model_classes(parsed, &bindings)
    } else {
        (FxHashSet::default(), FxHashSet::default())
    };
    if text.contains("Config") && !model_ids.is_empty() {
        config_class_findings(parsed, &model_ids, &mut findings);
    }
    if !model_names.is_empty() && RECEIVER_V1_METHODS.iter().any(|(method, _)| text.contains(method)) {
        receiver_v1_findings(parsed, &model_names, &model_ids, &mut findings);
    }
    if text.contains("Field") && !model_ids.is_empty() {
        field_none_findings(parsed, &bindings, &model_ids, &mut findings);
    }
    findings.sort_by_key(|finding| finding.line);
    findings
}

pub const PYDANTIC_V1: FileCheck = FileCheck {
    check_id: CHECK_ID,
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
mod tests {
    use super::*;

    fn parse(name: &str, text: &str) -> ParsedFile {
        ParsedFile::parse(name.to_string(), Language::Python, text.to_string(), false).expect("parse")
    }

    fn found(parsed: &ParsedFile) -> Vec<(usize, Severity)> {
        check_pydantic_v1(parsed)
            .into_iter()
            .map(|finding| (finding.line, finding.severity))
            .collect()
    }

    #[test]
    fn flags_decorators_config_and_methods() {
        let source = "from pydantic import BaseModel, ConfigDict, field_validator, validator\n\
                      class Legacy(BaseModel):\n\
                      \x20   name: str\n\
                      \x20   class Config:\n\
                      \x20       frozen = True\n\
                      \x20   @validator('name')\n\
                      \x20   def check_name(cls, value: str) -> str:\n\
                      \x20       return value\n\
                      class Modern(BaseModel):\n\
                      \x20   model_config = ConfigDict(frozen=True)\n\
                      \x20   name: str\n\
                      \x20   @field_validator('name')\n\
                      \x20   @classmethod\n\
                      \x20   def check_name(cls, value: str) -> str:\n\
                      \x20       return value\n\
                      def load(raw: dict[str, object]) -> Legacy:\n\
                      \x20   return Legacy.parse_obj(raw)\n";
        let parsed = parse("models.py", source);
        assert_eq!(
            found(&parsed),
            vec![(4, Severity::Error), (6, Severity::Error), (17, Severity::Error)]
        );
    }

    #[test]
    fn flags_v1_shim_without_local_import() {
        let source = "from pydantic.v1 import BaseModel\n\
                      from app.schemas import User\n\
                      def load(raw: dict[str, object]) -> User:\n\
                      \x20   return User.parse_obj(raw)\n";
        let parsed = parse("service.py", source);
        assert_eq!(found(&parsed), vec![(1, Severity::Error), (4, Severity::Error)]);
    }

    #[test]
    fn receiver_proven_methods_ignore_http_and_dict() {
        let source = "from pydantic import BaseModel\n\
                      class User(BaseModel):\n\
                      \x20   name: str\n\
                      \x20   def dump(self) -> dict[str, object]:\n\
                      \x20       return self.dict()\n\
                      \x20   def serialize(self) -> str:\n\
                      \x20       return self.json()\n\
                      def process(user: User, response, raw: dict[str, int]) -> object:\n\
                      \x20   cloned = user.copy()\n\
                      \x20   created = User(name='a')\n\
                      \x20   raw_json = response.json()\n\
                      \x20   raw_copy = raw.copy()\n\
                      \x20   return (User.schema(), User.schema_json(), created.dict(), cloned, raw_json, raw_copy)\n";
        let parsed = parse("models.py", source);
        assert_eq!(
            found(&parsed),
            vec![
                (5, Severity::Error),
                (7, Severity::Error),
                (9, Severity::Error),
                (13, Severity::Error),
                (13, Severity::Error),
                (13, Severity::Error),
            ]
        );
    }

    #[test]
    fn flags_json_encoders_and_field_default_none() {
        let source = "from typing import Optional\n\
                      from pydantic import BaseModel, ConfigDict, Field\n\
                      class Item(BaseModel):\n\
                      \x20   model_config = ConfigDict(json_encoders={int: str})\n\
                      \x20   count: int = Field(default=None, ge=0)\n\
                      \x20   label: str = Field(default=None)\n\
                      \x20   ok_union: int | None = Field(default=None, ge=0)\n\
                      \x20   ok_opt: Optional[str] = Field(default=None, min_length=1)\n\
                      \x20   ok_val: int = Field(default=0, ge=0)\n";
        let parsed = parse("items.py", source);
        assert_eq!(
            found(&parsed),
            vec![(4, Severity::Warning), (5, Severity::Error), (6, Severity::Error)]
        );
    }

    #[test]
    fn flags_model_construct_outside_tests() {
        let source = "from pydantic import BaseModel\n\
                      class User(BaseModel):\n\
                      \x20   name: str\n\
                      def build(payload: dict[str, object]) -> User:\n\
                      \x20   return User.model_construct(**payload)\n";
        assert_eq!(found(&parse("service.py", source)), vec![(5, Severity::Warning)]);
        let test = ParsedFile::parse(
            "tests/test_service.py".to_string(),
            Language::Python,
            source.to_string(),
            true,
        )
        .expect("parse");
        assert!(check_pydantic_v1(&test).is_empty());
    }

    #[test]
    fn ignores_parse_file_without_pydantic_import() {
        let parsed = parse(
            "parser.py",
            "def load(parser, path: str) -> object:\n    return parser.parse_file(path)\n",
        );
        assert!(check_pydantic_v1(&parsed).is_empty());
    }
}
