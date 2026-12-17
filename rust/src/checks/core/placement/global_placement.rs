use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::checks::core::placement::clusters::Set;
use crate::checks::core::placement::common::{finding, sorted_names};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::top_level_statements;
use crate::syntax::python_calls::{import_bindings, imported_names_in, qualified_callee};
use crate::syntax::python_scopes::{own_nodes, parameters};
use crate::syntax::{
    ANONYMOUS_FUNCTION_KINDS, CALL_KINDS, COMPREHENSION_KINDS, FUNCTION_KINDS, NESTED_SCOPE_KINDS, ParsedFile, line_of,
    named_children,
};

const CHECK_ID: &str = "STR-5";
const REFERENCE_FIELDS: &[&str] = &["value", "right", "type"];
const IMPORT_CALL_PREFIXES: &[&str] = &["require(", "import(", "await import("];
const IMPORT_PREFIX_LEN: usize = 13;
const MESSAGE: &str =
    "global '{names}' sits below a function or class; move it to the top of the file, right after the imports";
const LOCAL_BINDING_KINDS: &[&str] = &[
    "assignment",
    "augmented_assignment",
    "named_expression",
    "for_statement",
    "for_in_clause",
    "function_definition",
    "class_definition",
    "as_pattern",
];
const SCRIPT_LOCAL_KINDS: &[&str] = &["variable_declarator"];
const SCRIPT_REF_KINDS: &[&str] = &["identifier", "shorthand_property_identifier"];
const MUTATION_TARGET_KINDS: &[&str] = &["attribute", "subscript", "member_expression", "subscript_expression"];
const NAME_FIELDS: &[&str] = &["name", "left", "alias"];
const TYPING_MODULES: &[&str] = &["typing.", "typing_extensions.", "collections.abc."];
const BUILTIN_TYPES: &[&str] = &[
    "dict",
    "list",
    "set",
    "frozenset",
    "tuple",
    "type",
    "str",
    "int",
    "float",
    "bool",
    "bytes",
];
const TYPE_CONSTRUCTOR_NAMES: &[&str] = &[
    "TypeVar",
    "ParamSpec",
    "TypeVarTuple",
    "NewType",
    "TypedDict",
    "NamedTuple",
];

static SPECIAL_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A(?:_|__\w*)\z").expect("special global name regex"));

#[derive(Clone, Copy, PartialEq, Eq)]
enum LanguageSpec {
    Script,
    Python,
}

impl LanguageSpec {
    fn binding_kinds(self) -> &'static [&'static str] {
        match self {
            Self::Script => &["variable_declarator"],
            Self::Python => &["assignment"],
        }
    }

    fn binding_containers(self) -> &'static [&'static str] {
        match self {
            Self::Script => &["lexical_declaration", "variable_declaration"],
            Self::Python => &[],
        }
    }

    fn start_kinds(self) -> &'static [&'static str] {
        match self {
            Self::Script => &[
                "function_declaration",
                "generator_function_declaration",
                "class_declaration",
            ],
            Self::Python => &["function_definition", "class_definition"],
        }
    }
}

#[derive(Clone, Copy)]
enum ReferenceKind {
    Indexed,
    Module,
    Script,
}

struct Declaration<'tree> {
    names: Set,
    node: Node<'tree>,
    source_text: Option<String>,
    kind: ReferenceKind,
}

impl Declaration<'_> {
    fn references(&self, parsed: &ParsedFile) -> Set {
        let references = match self.kind {
            ReferenceKind::Indexed => indexed_identifiers(self.node, parsed, None),
            ReferenceKind::Module => module_references(self.node, parsed, &Set::default()),
            ReferenceKind::Script => script_references(self.node, parsed, &Set::default()),
        };
        references.difference(&self.names).cloned().collect()
    }
}

struct ModuleState<'a> {
    parsed: &'a ParsedFile,
    started: bool,
    declarations: Vec<Declaration<'a>>,
    last_declarations: FxHashMap<String, usize>,
    imports: HashMap<String, String>,
}

impl<'a> ModuleState<'a> {
    fn new(parsed: &'a ParsedFile) -> Self {
        let imports = if parsed.language == crate::syntax::Language::Python {
            import_bindings(parsed)
        } else {
            HashMap::new()
        };
        Self {
            parsed,
            started: false,
            declarations: Vec::new(),
            last_declarations: FxHashMap::default(),
            imports,
        }
    }

    fn add_declaration(&mut self, node: Node<'a>, names: Set, kind: ReferenceKind) {
        let index = self.declarations.len();
        for name in &names {
            self.last_declarations.insert(name.clone(), index);
        }
        let source_text = self.parsed.is_ascii().then(|| self.parsed.node_text(node).to_string());
        self.declarations.push(Declaration {
            names,
            node,
            source_text,
            kind,
        });
    }

    fn known_names(&self) -> Set {
        self.last_declarations.keys().cloned().collect()
    }
}

fn field_children<'tree>(node: Node<'tree>, field: &str) -> Vec<Node<'tree>> {
    let mut cursor = node.walk();
    node.children_by_field_name(field, &mut cursor).collect()
}

fn is_plain_identifier(node: Node<'_>) -> bool {
    node.parent()
        .is_none_or(|parent| parent.kind() != "attribute" || parent.child_by_field_name("attribute") != Some(node))
}

fn identifiers(node: Node<'_>, parsed: &ParsedFile) -> Set {
    if node.kind() == "identifier" {
        return if is_plain_identifier(node) {
            [parsed.node_text(node).to_string()].into_iter().collect()
        } else {
            Set::default()
        };
    }
    let mut found = Set::default();
    let mut pending = vec![node];
    while let Some(child) = pending.pop() {
        if child.kind().contains("identifier") && is_plain_identifier(child) {
            found.insert(parsed.node_text(child).to_string());
        }
        pending.extend(named_children(child));
    }
    found
}

fn single_name_field(kind: &str) -> Option<&'static str> {
    match kind {
        "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => Some("left"),
        "variable_declarator"
        | "function_definition"
        | "class_definition"
        | "function_declaration"
        | "generator_function_declaration"
        | "class_declaration"
        | "named_expression" => Some("name"),
        "as_pattern" => Some("alias"),
        _ => None,
    }
}

fn bound_names(binding: Node<'_>, parsed: &ParsedFile) -> Set {
    if binding.child_count() == 0 {
        return Set::default();
    }
    let targets = match single_name_field(binding.kind()) {
        Some(field) => field_children(binding, field),
        None => NAME_FIELDS
            .iter()
            .flat_map(|field| field_children(binding, field))
            .collect(),
    };
    if targets.len() == 1 {
        let target = targets[0];
        if target.kind() == "identifier" {
            return [parsed.node_text(target).to_string()].into_iter().collect();
        }
        return if MUTATION_TARGET_KINDS.contains(&target.kind()) {
            Set::default()
        } else {
            identifiers(target, parsed)
        };
    }
    if targets
        .iter()
        .any(|target| MUTATION_TARGET_KINDS.contains(&target.kind()))
    {
        return Set::default();
    }
    targets
        .into_iter()
        .flat_map(|target| identifiers(target, parsed))
        .collect()
}

fn indexed_identifiers(node: Node<'_>, parsed: &ParsedFile, names: Option<&Set>) -> Set {
    if node.named_child_count() == 0 {
        let found = identifiers(node, parsed);
        return match names {
            Some(names) => found.intersection(names).cloned().collect(),
            None => found,
        };
    }
    let mut found = Set::default();
    let mut pending = vec![node];
    while let Some(child) = pending.pop() {
        if child.kind().contains("identifier") && is_plain_identifier(child) {
            let name = parsed.node_text(child);
            if names.is_none_or(|names| names.contains(name)) {
                found.insert(name.to_string());
            }
        }
        pending.extend(named_children(child));
    }
    found
}

fn is_reference_scope(kind: &str) -> bool {
    NESTED_SCOPE_KINDS.contains(&kind) || COMPREHENSION_KINDS.contains(&kind)
}

fn is_script_scope(kind: &str) -> bool {
    FUNCTION_KINDS.contains(&kind) || matches!(kind, "class_declaration" | "class")
}

fn scan_module_body<'tree>(
    root: Node<'tree>,
    parsed: &ParsedFile,
    local: &mut Set,
    raw_references: &mut Set,
    nested: &mut Vec<Node<'tree>>,
) {
    if root.named_child_count() == 0 {
        return;
    }
    let mut pending = named_children(root);
    while let Some(member) = pending.pop() {
        let kind = member.kind();
        if kind == "identifier" && is_plain_identifier(member) {
            raw_references.insert(parsed.node_text(member).to_string());
            continue;
        }
        if kind == "identifier" {
            continue;
        }
        if LOCAL_BINDING_KINDS.contains(&kind) {
            local.extend(bound_names(member, parsed));
        } else if matches!(kind, "import_statement" | "import_from_statement") {
            local.extend(imported_names_in(&parsed.text, member));
        }
        if is_reference_scope(kind) {
            nested.push(member);
            continue;
        }
        pending.extend(named_children(member));
    }
}

fn signature_references(node: Node<'_>, params: &HashMap<String, Node<'_>>, parsed: &ParsedFile) -> Set {
    let mut found = Set::default();
    for field in ["superclasses", "return_type"] {
        for child in field_children(node, field) {
            found.extend(identifiers(child, parsed));
        }
    }
    for parameter in params.values() {
        for field in ["value", "type"] {
            for child in field_children(*parameter, field) {
                found.extend(identifiers(child, parsed));
            }
        }
    }
    found
}

fn module_references(node: Node<'_>, parsed: &ParsedFile, shadowed: &Set) -> Set {
    if !is_reference_scope(node.kind()) {
        return identifiers(node, parsed).difference(shadowed).cloned().collect();
    }
    let params = parameters(&parsed.text, node);
    let mut local: Set = params.keys().cloned().collect();
    let mut raw_references = Set::default();
    let mut nested = Vec::new();
    let body = if COMPREHENSION_KINDS.contains(&node.kind()) {
        node
    } else {
        node.child_by_field_name("body").unwrap_or(node)
    };
    scan_module_body(body, parsed, &mut local, &mut raw_references, &mut nested);
    let masked: Set = shadowed.union(&local).cloned().collect();
    let mut references: Set = raw_references.difference(&masked).cloned().collect();
    let inner_shadowed = if node.kind() == "class_definition" {
        shadowed.clone()
    } else {
        masked
    };
    for member in nested {
        references.extend(module_references(member, parsed, &inner_shadowed));
    }
    references.extend(
        signature_references(node, &params, parsed)
            .difference(shadowed)
            .cloned(),
    );
    references
}

fn script_parameters(node: Node<'_>, parsed: &ParsedFile) -> Set {
    if let Some(parameters) = node.child_by_field_name("parameters") {
        return named_children(parameters)
            .into_iter()
            .flat_map(|parameter| identifiers(parameter.child_by_field_name("pattern").unwrap_or(parameter), parsed))
            .collect();
    }
    node.child_by_field_name("parameter")
        .map(|parameter| identifiers(parameter, parsed))
        .unwrap_or_default()
}

fn script_references(node: Node<'_>, parsed: &ParsedFile, shadowed: &Set) -> Set {
    let Some(body) = node.child_by_field_name("body") else {
        return identifiers(node, parsed).difference(shadowed).cloned().collect();
    };
    if !is_script_scope(node.kind()) {
        return identifiers(node, parsed).difference(shadowed).cloned().collect();
    }
    let mut local = script_parameters(node, parsed);
    let mut raw_references = Set::default();
    let mut nested = Vec::new();
    let mut scopes = FUNCTION_KINDS.to_vec();
    scopes.extend(["class_declaration", "class"]);
    for member in own_nodes(body, &scopes, None) {
        let kind = member.kind();
        if SCRIPT_REF_KINDS.contains(&kind) {
            raw_references.insert(parsed.node_text(member).to_string());
            continue;
        }
        if is_script_scope(kind) || SCRIPT_LOCAL_KINDS.contains(&kind) {
            let name = member
                .child_by_field_name("name")
                .map(|name| parsed.node_text(name))
                .unwrap_or("");
            local.insert(name.to_string());
        }
        if is_script_scope(kind) {
            nested.push(member);
        }
    }
    let masked: Set = shadowed.union(&local).cloned().collect();
    let mut found: Set = raw_references.difference(&masked).cloned().collect();
    let inner_shadowed = if matches!(node.kind(), "class" | "class_declaration") {
        shadowed.clone()
    } else {
        masked
    };
    for member in nested {
        found.extend(script_references(member, parsed, &inner_shadowed));
    }
    found
}

fn is_type_reference(node: Option<Node<'_>>, state: &ModuleState<'_>) -> bool {
    let Some(node) = node else {
        return false;
    };
    if !matches!(node.kind(), "identifier" | "attribute") {
        return false;
    }
    let text = state.parsed.node_text(node);
    BUILTIN_TYPES.contains(&text)
        || qualified_callee(text, &state.imports)
            .is_some_and(|qualified| TYPING_MODULES.iter().any(|module| qualified.starts_with(module)))
}

fn union_members<'tree>(node: Node<'tree>, parsed: &ParsedFile) -> Vec<Node<'tree>> {
    if node.kind() != "binary_operator"
        || node
            .child_by_field_name("operator")
            .map(|operator| parsed.node_text(operator))
            != Some("|")
    {
        return vec![node];
    }
    let mut members = Vec::new();
    for side in ["left", "right"] {
        if let Some(child) = node.child_by_field_name(side) {
            members.extend(union_members(child, parsed));
        }
    }
    members
}

fn is_type_constructor(name: &str) -> bool {
    if name == "pydantic.create_model" {
        return true;
    }
    ["typing.", "typing_extensions."].iter().any(|module| {
        name.strip_prefix(module)
            .is_some_and(|tail| TYPE_CONSTRUCTOR_NAMES.contains(&tail))
    })
}

fn is_type_expression(node: Option<Node<'_>>, state: &ModuleState<'_>) -> bool {
    let Some(node) = node else {
        return false;
    };
    match node.kind() {
        "subscript" => is_type_reference(node.child_by_field_name("value"), state),
        "call" => node
            .child_by_field_name("function")
            .map(|function| state.parsed.node_text(function))
            .is_some_and(|function| {
                qualified_callee(function, &state.imports).is_some_and(|qualified| is_type_constructor(&qualified))
            }),
        "binary_operator" => {
            let members = union_members(node, state.parsed);
            members.len() > 1
                && members
                    .iter()
                    .any(|member| member.kind() == "none" || is_type_expression(Some(*member), state))
        }
        _ => is_type_reference(Some(node), state),
    }
}

fn bindings<'tree>(node: Node<'tree>, spec: LanguageSpec) -> Vec<Node<'tree>> {
    if spec.binding_kinds().contains(&node.kind()) {
        return vec![node];
    }
    if spec.binding_containers().contains(&node.kind()) {
        return named_children(node)
            .into_iter()
            .filter(|child| spec.binding_kinds().contains(&child.kind()))
            .collect();
    }
    Vec::new()
}

fn value_of(binding: Node<'_>) -> Option<Node<'_>> {
    let value = binding
        .child_by_field_name("value")
        .or_else(|| binding.child_by_field_name("right"))?;
    if value.kind() == "expression_list" && value.named_child_count() == 1 {
        value.named_child(0)
    } else {
        Some(value)
    }
}

fn is_function_valued(value: Option<Node<'_>>) -> bool {
    let Some(value) = value else {
        return false;
    };
    if ANONYMOUS_FUNCTION_KINDS.contains(&value.kind()) {
        return true;
    }
    if CALL_KINDS.contains(&value.kind())
        && let Some(arguments) = value.child_by_field_name("arguments")
    {
        return named_children(arguments)
            .into_iter()
            .any(|child| ANONYMOUS_FUNCTION_KINDS.contains(&child.kind()));
    }
    false
}

fn has_trailing_binding(statements: &[Node<'_>], spec: LanguageSpec) -> bool {
    let mut started = false;
    for item in statements {
        let kind = item.kind();
        started |= spec.start_kinds().contains(&kind);
        if !spec.binding_kinds().contains(&kind) && !spec.binding_containers().contains(&kind) {
            continue;
        }
        let flags: Vec<bool> = bindings(*item, spec)
            .into_iter()
            .map(|binding| is_function_valued(value_of(binding)))
            .collect();
        let first_true = flags.iter().position(|flag| *flag);
        if (started && flags.contains(&false)) || first_true.is_some_and(|index| flags[index + 1..].contains(&false)) {
            return true;
        }
        started |= first_true.is_some();
    }
    false
}

fn is_exempt(binding: Node<'_>, names: &Set, state: &ModuleState<'_>) -> bool {
    if names.iter().all(|name| SPECIAL_NAME.is_match(name)) {
        return true;
    }
    let parsed = state.parsed;
    let type_node = binding.child_by_field_name("type");
    if type_node.is_some_and(|node| parsed.node_text(node).ends_with("TypeAlias")) {
        return true;
    }
    let value = value_of(binding);
    let prefix = match value {
        None => "",
        Some(value) if parsed.is_ascii() => {
            let end = (value.start_byte() + IMPORT_PREFIX_LEN).min(parsed.text.len());
            parsed.text.get(value.start_byte()..end).unwrap_or("")
        }
        Some(value) => parsed.node_text(value),
    };
    if IMPORT_CALL_PREFIXES
        .iter()
        .any(|candidate| prefix.starts_with(candidate))
    {
        return true;
    }
    type_node.is_none() && is_type_expression(value, state)
}

fn dependency_suffix(state: &ModuleState<'_>, dependencies: &Set) -> Vec<usize> {
    let Some(start) = dependencies
        .iter()
        .filter_map(|name| state.last_declarations.get(name))
        .min()
    else {
        return Vec::new();
    };
    (*start..state.declarations.len()).collect()
}

fn all_covered(related: &Set, declarations: &[Declaration<'_>], suffix: &[usize]) -> bool {
    suffix
        .iter()
        .all(|index| !related.is_disjoint(&declarations[*index].names))
}

fn expand_related(
    related: &Set,
    declarations: &[Declaration<'_>],
    pending: Vec<usize>,
    known_names: &Set,
    suffix: &[usize],
    parsed: &ParsedFile,
) -> Set {
    let mut work = related.clone();
    let mut pending = pending;
    while !all_covered(&work, declarations, suffix) {
        let mut grown = false;
        let mut next_pending = Vec::new();
        for index in pending {
            let declaration = &declarations[index];
            let references = declaration.references(parsed);
            let source_matches = declaration
                .source_text
                .as_ref()
                .is_none_or(|source| work.iter().any(|name| source.contains(name)));
            let matched = !work.is_disjoint(&declaration.names) || (source_matches && !work.is_disjoint(&references));
            if !matched {
                next_pending.push(index);
                continue;
            }
            let before = work.len();
            work.extend(declaration.names.iter().cloned());
            work.extend(references.intersection(known_names).cloned());
            grown |= work.len() > before;
        }
        if !grown {
            break;
        }
        pending = next_pending;
    }
    work
}

fn reads_adjacent_dependencies(binding: Node<'_>, names: &Set, state: &ModuleState<'_>) -> bool {
    let known_names = state.known_names();
    if known_names.is_empty() {
        return false;
    }
    let mut dependencies = Set::default();
    for field in REFERENCE_FIELDS {
        for child in field_children(binding, field) {
            dependencies.extend(indexed_identifiers(child, state.parsed, Some(&known_names)));
        }
    }
    if dependencies.is_empty() {
        return false;
    }
    let suffix = dependency_suffix(state, &dependencies);
    let related: Set = dependencies.union(names).cloned().collect();
    let expanded = expand_related(
        &related,
        &state.declarations,
        suffix.clone(),
        &known_names,
        &suffix,
        state.parsed,
    );
    if all_covered(&expanded, &state.declarations, &suffix) {
        return true;
    }
    if suffix.len() == state.declarations.len() {
        return false;
    }
    let expanded = expand_related(
        &expanded,
        &state.declarations,
        (0..state.declarations.len()).collect(),
        &known_names,
        &suffix,
        state.parsed,
    );
    all_covered(&expanded, &state.declarations, &suffix)
}

fn record_definition<'tree>(
    item: Node<'tree>,
    item_bindings: &[Node<'tree>],
    spec: LanguageSpec,
    state: &mut ModuleState<'tree>,
) {
    state.started |= spec.start_kinds().contains(&item.kind());
    if !state.started || !item_bindings.is_empty() {
        return;
    }
    let names: Set = std::iter::once(item)
        .chain(named_children(item))
        .flat_map(|holder| bound_names(holder, state.parsed))
        .collect();
    if !names.is_empty() {
        let kind = if spec == LanguageSpec::Script {
            ReferenceKind::Script
        } else {
            ReferenceKind::Module
        };
        state.add_declaration(item, names, kind);
    }
}

pub(crate) fn check_global_placement(parsed: &ParsedFile) -> Vec<Finding> {
    let spec = match parsed.language {
        crate::syntax::Language::Python => LanguageSpec::Python,
        language if language.is_script() => LanguageSpec::Script,
        _ => return Vec::new(),
    };
    let statements = top_level_statements(parsed);
    if !has_trailing_binding(&statements, spec) {
        return Vec::new();
    }
    let mut state = ModuleState::new(parsed);
    let mut findings = Vec::new();
    for item in statements {
        let item_bindings = bindings(item, spec);
        record_definition(item, &item_bindings, spec, &mut state);
        for binding in item_bindings {
            let names = bound_names(binding, parsed);
            let is_definition = is_function_valued(value_of(binding));
            let misplaced = state.started
                && !is_definition
                && !names.is_empty()
                && !is_exempt(binding, &names, &state)
                && !reads_adjacent_dependencies(binding, &names, &state);
            if misplaced {
                let message = MESSAGE.replace("{names}", &sorted_names(&names).join(", "));
                findings.push(finding(
                    &parsed.path,
                    line_of(binding),
                    CHECK_ID,
                    Severity::Warning,
                    message,
                ));
            }
            state.started |= is_definition;
            if state.started && !names.is_empty() {
                state.add_declaration(binding, names, ReferenceKind::Indexed);
            }
        }
    }
    findings
}

pub(crate) const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Global Placement",
    summary: "Module-level variables and constants defined below the first function or class. Values immediately beside their dependencies, dunder metadata, and type aliases (TypeAlias annotations, typing generics, unions, TypeVar, NewType, TypedDict and pydantic create_model calls) are allowed.",
    languages: CheckLanguages::All,
    run: check_global_placement,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::core::placement::common::test_support::parse;
    use crate::syntax::Language;

    #[test]
    fn flags_python_and_script_globals_below_definitions() {
        let python = parse(
            "billing.py",
            "import os\n\nRETRY_COUNT = 3\n\n\ndef send(invoice):\n    return invoice\n\n\nSMTP_PORT = 587\n",
            Language::Python,
        );
        let findings = check_global_placement(&python);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].line, 10);
        assert_eq!(findings[0].severity, Severity::Warning);

        let script = parse(
            "billing.ts",
            "const RETRY_COUNT = 3;\nexport const sendInvoice = (invoice) => invoice;\nconst DEFAULT_INVOICE = sendInvoice({});\nexport const SMTP_PORT = 587;\n",
            Language::TypeScript,
        );
        let findings = check_global_placement(&script);
        assert_eq!(findings.iter().map(|finding| finding.line).collect::<Vec<_>>(), [4]);
    }

    #[test]
    fn exempts_dunder_type_aliases_and_typing_constructors() {
        let source = concat!(
            "from typing import TypeAlias, Literal, TypeVar\n",
            "import typing as t\n",
            "from pydantic import create_model\n\n\n",
            "class Handler:\n    pass\n\n\n",
            "__version__ = '1.0'\n",
            "InvoiceId: TypeAlias = str\n",
            "Status = Literal['paid', 'open']\n",
            "InvoiceT = TypeVar('InvoiceT')\n",
            "MaybeId = int | None\n",
            "Lines = t.Sequence[str]\n",
            "Amount = float\n",
            "Refund = create_model('Refund', amount=(float, ...))\n",
        );
        assert!(check_global_placement(&parse("billing.py", source, Language::Python)).is_empty());
    }

    #[test]
    fn allows_only_adjacent_related_declarations() {
        let dependent = parse(
            "billing.py",
            concat!(
                "def send():\n    pass\n",
                "def cancel():\n    pass\n",
                "HANDLERS = (send, cancel)\n",
                "DEFAULT = HANDLERS[0]\n",
                "def unrelated():\n    pass\n",
                "LATE = build_registry(send)\n",
            ),
            Language::Python,
        );
        assert_eq!(check_global_placement(&dependent)[0].line, 9);

        let interrupted = parse(
            "billing.py",
            concat!(
                "def send():\n    pass\n",
                "def unrelated():\n    pass\n",
                "def cancel():\n    pass\n",
                "HANDLERS = (send, cancel)\n",
            ),
            Language::Python,
        );
        assert_eq!(check_global_placement(&interrupted)[0].line, 7);
    }

    #[test]
    fn related_registries_stay_together() {
        let source = concat!(
            "class Pattern:\n    pass\n",
            "class Rule:\n    pattern: Pattern\n",
            "FIRST = Pattern('first')\n",
            "SECOND = Pattern('second')\n",
            "RULES = (Rule(FIRST), Rule(SECOND))\n",
            "def first():\n    return helper()\n",
            "def helper():\n    return 0\n",
            "def second():\n    return first()\n",
            "CHECKS = (first, second)\n",
        );
        assert!(check_global_placement(&parse("billing.py", source, Language::Python)).is_empty());
    }

    #[test]
    fn local_names_do_not_connect_module_declarations() {
        for declaration in [
            "def unrelated(send):\n    return send\n",
            "def unrelated():\n    send = 1\n    return send\n",
            "def unrelated():\n    from billing import send\n    return send\n",
        ] {
            let source = format!("def send(invoice):\n    return invoice\n{declaration}HANDLERS = (send,)\n");
            let findings = check_global_placement(&parse("billing.py", &source, Language::Python));
            assert_eq!(findings.len(), 1, "{declaration}");
        }
        let callback = parse(
            "billing.py",
            "def send(invoice):\n    return invoice\ndef callback(send=send):\n    return send(1)\nHANDLERS = (send,)\n",
            Language::Python,
        );
        assert!(check_global_placement(&callback).is_empty());
    }

    #[test]
    fn capwords_values_are_not_mistaken_for_type_aliases() {
        let python = parse(
            "billing.py",
            "from metrics import Counter\n\n\ndef send(invoice):\n    return invoice\n\n\nDefaultCurrency = 'EUR'\nSentInvoices = Counter('sent')\nPermissions = READ | WRITE\n",
            Language::Python,
        );
        assert_eq!(
            check_global_placement(&python)
                .iter()
                .map(|finding| finding.line)
                .collect::<Vec<_>>(),
            [8, 9, 10]
        );
        let script = parse(
            "billing.ts",
            "export function send(invoice) {\n  return invoice;\n}\nexport const InvoiceStatus = { paid: 'paid' };\n",
            Language::TypeScript,
        );
        assert_eq!(check_global_placement(&script)[0].line, 4);
    }

    #[test]
    fn module_reference_scope_fixtures_match_python() {
        let cases = [
            ("def unrelated(send):\n    return send\n", Some(5)),
            ("def unrelated():\n    send = 1\n    return send\n", Some(6)),
            ("def unrelated():\n    for send in (1,):\n        pass\n", Some(6)),
            (
                "def unrelated():\n    from billing import send\n    return send\n",
                Some(6),
            ),
            (
                "def unrelated():\n    def send():\n        return 1\n    return send\n",
                Some(7),
            ),
            ("def unrelated():\n    return invoice.send\n", Some(5)),
            ("def callback():\n    return send(1)\n", None),
            ("def callback(send=send):\n    return send(1)\n", None),
            (
                "class Callback:\n    send = None\n    def execute(self):\n        return send(1)\n",
                None,
            ),
            (
                "def callback():\n    def nested():\n        from billing import send\n        return send(1)\n    return send(1)\n",
                None,
            ),
            ("def unrelated():\n    return [send for send in (1,)]\n", Some(5)),
        ];
        for (declaration, expected) in cases {
            let source = format!("def send(invoice):\n    return invoice\n{declaration}HANDLERS = (send,)\n");
            let findings = check_global_placement(&parse("billing.py", &source, Language::Python));
            assert_eq!(findings.first().map(|finding| finding.line), expected, "{declaration}");
            assert_eq!(findings.len(), usize::from(expected.is_some()), "{declaration}");
        }
    }

    #[test]
    fn script_scope_and_dependency_fixtures_match_python() {
        for body in ["return send;", "const send = 1; return send;"] {
            let source = format!(
                "function send(invoice) {{ return invoice; }}\nfunction unrelated(send) {{ {body} }}\nconst HANDLERS = {{send}};\n"
            );
            let findings = check_global_placement(&parse("handlers.ts", &source, Language::TypeScript));
            assert_eq!(findings.len(), 1, "{body}");
            assert_eq!(findings[0].line, 3);
        }
        let related = parse(
            "handlers.ts",
            "function send(invoice) { return invoice; }\nfunction send_reminder(invoice) { return send(invoice); }\nconst HANDLERS = {send, send_reminder};\n",
            Language::TypeScript,
        );
        assert!(check_global_placement(&related).is_empty());
    }

    #[test]
    fn adjacent_registry_and_main_guard_exemptions_match_python() {
        let source = concat!(
            "from typing import TypeAlias\n\n\n",
            "class Handler:\n    pass\n\n\n",
            "HANDLERS = build_registry(Handler)\n",
            "DEFAULT_HANDLER = HANDLERS['default']\n",
            "__version__ = '1.0'\n",
            "InvoiceId: TypeAlias = str\n",
            "Payload = dict[str, str]\n\n",
            "if __name__ == '__main__':\n    exit_code = 0\n",
        );
        assert!(check_global_placement(&parse("billing.py", source, Language::Python)).is_empty());
    }
}
