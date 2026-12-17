//! SAFE-10: module-level state written from functions.

pub mod ownership;
pub mod writes;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::function_name;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{Language, ParsedFile, named_children, node_text};

use self::ownership::{is_lazy_initialization, is_registration, owned_collections};
use self::writes::{
    CALLABLE_GLOBAL_KINDS, Globals, Mutation, SCOPE_KINDS, called_mutation, deleted_mutation, module_globals,
    written_target,
};

pub const CHECK_ID: &str = "SAFE-10";
pub const MIN_MUTATION_OCCURRENCES: usize = 2;
pub const TEST_HOOKS: &[&str] = &["beforeEach", "beforeAll", "afterEach", "afterAll"];
pub const LAZY_OPERATORS: &[&str] = &["??=", "||="];
pub const FIX_HINT: &str =
    "give the state an owner passed to its consumers and keep module-level values as read-only config";
pub const REGISTRY_HINT: &str = "write the registry as a dict literal in its owning module, listing every entry";

pub const SUMMARY: &str = "Module-level state written from functions: Python 'global' and in-place writes to module-level collections; JS/TS reassignment of top-level let/var and writes to top-level array, object, Map, or Set literals. A collection that a function reads before writing it (a memo) or that test setup resets is allowed. A registry filled by a function that stores a parameter and hands it back is reported.";

fn enclosing_scopes(node: Node<'_>) -> Vec<Node<'_>> {
    ancestors(node)
        .into_iter()
        .filter(|ancestor| SCOPE_KINDS.contains(&ancestor.kind()))
        .collect()
}

fn is_test_setup(text: &str, scope: Node<'_>) -> bool {
    let Some(parent) = scope.parent() else {
        return false;
    };
    if parent.kind() == "arguments"
        && let Some(call) = parent.parent()
    {
        return call
            .child_by_field_name("function")
            .is_some_and(|function| TEST_HOOKS.contains(&node_text(text, function)));
    }
    parent.kind() == "decorated_definition"
        && named_children(parent)
            .into_iter()
            .any(|node| node.kind() == "decorator" && node_text(text, node).contains("fixture"))
}

fn lazily_initialized(parsed: &ParsedFile) -> FxHashSet<&str> {
    let text = parsed.text.as_str();
    if parsed.language == Language::Python || (!text.contains("??=") && !text.contains("||=")) {
        return FxHashSet::default();
    }
    parsed
        .nodes_of(&["augmented_assignment_expression"])
        .into_iter()
        .filter(|node| {
            node.child_by_field_name("operator")
                .is_some_and(|operator| LAZY_OPERATORS.contains(&node_text(text, operator)))
        })
        .filter_map(|node| node.child_by_field_name("left"))
        .map(|left| node_text(text, left))
        .collect()
}

fn mutation_finding(parsed: &ParsedFile, mutation: &Mutation<'_>, scope: Node<'_>) -> Finding {
    let hint = if is_registration(parsed.text.as_str(), mutation) {
        REGISTRY_HINT
    } else {
        FIX_HINT
    };
    Finding::code(
        parsed.path.clone(),
        crate::syntax::line_of(mutation.node),
        CHECK_ID,
        Severity::Error,
        format!(
            "function '{}' {} module-level '{}'; {hint}",
            function_name(&parsed.text, scope),
            mutation.action.describe(),
            mutation.name
        ),
    )
}

fn global_finding(parsed: &ParsedFile, statement: Node<'_>) -> Finding {
    let scopes = enclosing_scopes(statement);
    let scope_name = scopes.first().map_or_else(
        || "module level code".to_string(),
        |scope| format!("function '{}'", function_name(&parsed.text, *scope)),
    );
    let names = named_children(statement)
        .into_iter()
        .map(|name| node_text(&parsed.text, name))
        .collect::<Vec<_>>()
        .join(", ");
    Finding::code(
        parsed.path.clone(),
        crate::syntax::line_of(statement),
        CHECK_ID,
        Severity::Error,
        format!("{scope_name} rebinds module-level '{names}' through 'global'; {FIX_HINT}"),
    )
}

fn python_mutations<'a>(parsed: &'a ParsedFile, globals: &Globals<'a>, has_callable: bool) -> Vec<Mutation<'a>> {
    let text = parsed.text.as_str();
    let mut found = Vec::new();
    for kind in ["assignment", "augmented_assignment"] {
        for node in parsed.nodes_of(&[kind]) {
            if let Some(mutation) = written_target(node, node.child_by_field_name("left"), globals, text) {
                found.push(mutation);
            }
        }
    }
    for node in parsed.nodes_of(&["delete_statement"]) {
        if let Some(mutation) = deleted_mutation(node, globals, text) {
            found.push(mutation);
        }
    }
    if has_callable {
        for node in parsed.nodes_of(&["call"]) {
            if let Some(mutation) = called_mutation(node, globals, text) {
                found.push(mutation);
            }
        }
    }
    found
}

fn script_mutations<'a>(parsed: &'a ParsedFile, globals: &Globals<'a>, has_callable: bool) -> Vec<Mutation<'a>> {
    let text = parsed.text.as_str();
    let mut found = Vec::new();
    for kind in ["assignment_expression", "augmented_assignment_expression"] {
        for node in parsed.nodes_of(&[kind]) {
            if let Some(mutation) = written_target(node, node.child_by_field_name("left"), globals, text) {
                found.push(mutation);
            }
        }
    }
    for node in parsed.nodes_of(&["update_expression"]) {
        if let Some(mutation) = written_target(node, node.child_by_field_name("argument"), globals, text) {
            found.push(mutation);
        }
    }
    if text.contains("delete") {
        for node in parsed.nodes_of(&["unary_expression"]) {
            if let Some(mutation) = deleted_mutation(node, globals, text) {
                found.push(mutation);
            }
        }
    }
    if has_callable {
        for node in parsed.nodes_of(&["call_expression"]) {
            if let Some(mutation) = called_mutation(node, globals, text) {
                found.push(mutation);
            }
        }
    }
    found
}

fn raw_mutations<'a>(parsed: &'a ParsedFile, globals: &Globals<'a>) -> Vec<Mutation<'a>> {
    let has_callable = globals
        .values()
        .any(|kinds| CALLABLE_GLOBAL_KINDS.iter().any(|kind| kinds.contains(*kind)));
    if parsed.language == Language::Python {
        python_mutations(parsed, globals, has_callable)
    } else {
        script_mutations(parsed, globals, has_callable)
    }
}

fn is_shadowed(scopes: &[Node<'_>], spans: &[(usize, usize)]) -> bool {
    scopes.iter().any(|scope| {
        spans
            .iter()
            .any(|&(start, end)| scope.start_byte() <= start && end <= scope.end_byte())
    })
}

fn collect_candidates<'a>(parsed: &'a ParsedFile, globals: &Globals<'a>) -> Vec<(Mutation<'a>, Vec<Node<'a>>)> {
    let mut scoped = Vec::new();
    for mutation in raw_mutations(parsed, globals) {
        let scopes = enclosing_scopes(mutation.node);
        if !scopes.is_empty() {
            scoped.push((mutation, scopes));
        }
    }
    if scoped.is_empty() {
        return Vec::new();
    }
    let names: FxHashSet<&str> = scoped.iter().map(|(mutation, _)| mutation.name).collect();
    let spans = writes::binding_spans_for(parsed, &names);
    let mut candidates: Vec<(Mutation<'_>, Vec<Node<'_>>)> = scoped
        .into_iter()
        .filter(|(mutation, scopes)| match spans.get(mutation.name) {
            None => true,
            Some(name_spans) => !is_shadowed(scopes, name_spans),
        })
        .collect();
    if candidates.len() > 1 {
        candidates
            .sort_by_key(|(mutation, _)| (mutation.node.start_byte(), std::cmp::Reverse(mutation.node.end_byte())));
    }
    candidates
}

pub fn check_global_mutation(parsed: &ParsedFile) -> Vec<Finding> {
    let text = parsed.text.as_str();
    let has_scope = SCOPE_KINDS.iter().any(|kind| parsed.has_kind(kind));
    if !has_scope && !parsed.has_kind("global_statement") {
        return Vec::new();
    }
    if parsed.language != Language::Python && !parsed.has_kind("variable_declarator") {
        return Vec::new();
    }
    let Some(collected) = module_globals(parsed) else {
        return Vec::new();
    };
    let lazy_names = if collected.is_empty() {
        FxHashSet::default()
    } else {
        lazily_initialized(parsed)
    };
    let globals: Globals<'_> = collected
        .into_iter()
        .filter(|(name, _)| {
            !lazy_names.contains(name) && (!parsed.is_ascii() || text.matches(name).count() >= MIN_MUTATION_OCCURRENCES)
        })
        .collect();
    let global_statements: Vec<Node<'_>> = if parsed.language == Language::Python {
        parsed.nodes_of(&["global_statement"])
    } else {
        Vec::new()
    };
    if globals.is_empty() && global_statements.is_empty() {
        return Vec::new();
    }
    let candidates = if globals.is_empty() {
        Vec::new()
    } else {
        collect_candidates(parsed, &globals)
    };
    let mutations: Vec<Mutation<'_>> = candidates.iter().map(|(mutation, _)| *mutation).collect();
    let owned = owned_collections(text, &mutations);
    let mut findings = Vec::new();
    for (mutation, scopes) in &candidates {
        if owned.contains(mutation.name)
            || is_lazy_initialization(text, mutation)
            || scopes.iter().any(|scope| is_test_setup(text, *scope))
        {
            continue;
        }
        findings.push(mutation_finding(parsed, mutation, scopes[0]));
    }
    findings.extend(global_statements.into_iter().map(|node| global_finding(parsed, node)));
    findings.sort_by_key(|finding| finding.line);
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Global Mutation",
    summary: SUMMARY,
    languages: CheckLanguages::All,
    run: check_global_mutation,
};
