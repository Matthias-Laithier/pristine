use tree_sitter::Node;

use crate::checks::core::placement::cohesion::shared::Set;
use crate::checks::core::placement::common::{finding, is_cfg_test_attribute, sorted_names};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::top_level_statements;
use crate::syntax::{Language, ParsedFile, line_of, named_children};

use super::bindings::{
    LanguageSpec, ModuleState, ReferenceKind, bindings, has_trailing_binding, is_function_valued, value_of,
};
use super::dependencies::reads_adjacent_dependencies;
use super::exemptions::is_exempt;
use super::references::bound_names;

const CHECK_ID: &str = "STR-5";
const MESSAGE: &str =
    "global '{names}' sits below a function or class; move it to the top of the file, right after the imports";
const RUST_MESSAGE: &str =
    "constant '{names}' sits below a function or type; move it to the top of the file, after the imports";
const RUST_START_KINDS: &[&str] = &["function_item", "struct_item", "enum_item", "trait_item", "impl_item"];

pub(crate) const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Global Placement",
    summary: "Module-level variables and constants defined below the first function or class. Values immediately beside their dependencies, dunder metadata, and type aliases (TypeAlias annotations, typing generics, unions, TypeVar, NewType, TypedDict and pydantic create_model calls) are allowed.",
    languages: CheckLanguages::All,
    run: check_global_placement,
};

fn language_spec(language: Language) -> Option<LanguageSpec> {
    match language {
        Language::Python => Some(LanguageSpec::Python),
        language if language.is_script() => Some(LanguageSpec::Script),
        _ => None,
    }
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

fn check_binding<'tree>(binding: Node<'tree>, state: &mut ModuleState<'tree>) -> Option<Finding> {
    let names = bound_names(binding, state.parsed);
    let is_definition = is_function_valued(value_of(binding));
    let misplaced = state.started
        && !is_definition
        && !names.is_empty()
        && !is_exempt(binding, &names, state)
        && !reads_adjacent_dependencies(binding, &names, state);
    let found = misplaced.then(|| {
        finding(
            &state.parsed.path,
            line_of(binding),
            CHECK_ID,
            Severity::Warning,
            MESSAGE.replace("{names}", &sorted_names(&names).join(", ")),
        )
    });
    state.started |= is_definition;
    if state.started && !names.is_empty() {
        state.add_declaration(binding, names, ReferenceKind::Indexed);
    }
    found
}

fn constant_finding(item: Node<'_>, parsed: &ParsedFile, started: bool, test_item: bool) -> Option<Finding> {
    if !started || test_item {
        return None;
    }
    let name = item.child_by_field_name("name")?;
    Some(finding(
        &parsed.path,
        line_of(item),
        CHECK_ID,
        Severity::Warning,
        RUST_MESSAGE.replace("{names}", parsed.node_text(name)),
    ))
}

#[derive(PartialEq, Eq)]
enum Step {
    Next,
    Stop,
}

struct Scan<'a, 'b> {
    parsed: &'a ParsedFile,
    started: bool,
    pending_test: bool,
    findings: &'b mut Vec<Finding>,
}

impl Scan<'_, '_> {
    fn value(&mut self, item: Node<'_>) -> Step {
        let test_item = std::mem::take(&mut self.pending_test);
        if !matches!(item.kind(), "const_item" | "static_item") {
            self.started |= RUST_START_KINDS.contains(&item.kind());
            return Step::Next;
        }
        if let Some(finding) = constant_finding(item, self.parsed, self.started, test_item) {
            self.findings.push(finding);
        }
        Step::Next
    }

    fn item(&mut self, item: Node<'_>) -> Step {
        match item.kind() {
            "attribute_item" => {
                self.pending_test |= is_cfg_test_attribute(self.parsed.node_text(item));
                Step::Next
            }
            "inner_attribute_item" if is_cfg_test_attribute(self.parsed.node_text(item)) => Step::Stop,
            "inner_attribute_item" | "line_comment" | "block_comment" => Step::Next,
            _ => self.value(item),
        }
    }
}

fn rust_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains("const") && !parsed.text.contains("static") {
        return Vec::new();
    }
    let mut findings = Vec::new();
    let mut scan = Scan {
        parsed,
        started: false,
        pending_test: false,
        findings: &mut findings,
    };
    for item in named_children(parsed.root()) {
        if scan.item(item) == Step::Stop {
            return Vec::new();
        }
    }
    findings
}

pub(super) fn check_global_placement(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language.is_rust() {
        return rust_findings(parsed);
    }
    let Some(spec) = language_spec(parsed.language) else {
        return Vec::new();
    };
    if spec == LanguageSpec::Python && !parsed.text.contains('=') {
        return Vec::new();
    }
    let statements = top_level_statements(parsed);
    if !has_trailing_binding(&statements, spec) {
        return Vec::new();
    }
    let mut state = ModuleState::new(parsed);
    let mut findings = Vec::new();
    for item in statements {
        let item_bindings = bindings(item, spec);
        record_definition(item, &item_bindings, spec, &mut state);
        findings.extend(
            item_bindings
                .into_iter()
                .filter_map(|binding| check_binding(binding, &mut state)),
        );
    }
    findings
}
