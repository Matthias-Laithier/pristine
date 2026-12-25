mod candidates;
mod globals;
mod lazy;
mod model;
mod ownership;
mod rust;
#[cfg(test)]
mod tests;
mod writes;

use tree_sitter::Node;

use self::model::{Globals, Mutation, SCOPE_KINDS};
use crate::checks::core::values::{finding, scopes_of};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::function_name;
use crate::syntax::{Language, ParsedFile, named_children, node_text};

pub const CHECK_ID: &str = "SAFE-10";
pub const MIN_MUTATION_OCCURRENCES: usize = 2;
pub const TEST_HOOKS: &[&str] = &["beforeEach", "beforeAll", "afterEach", "afterAll"];
pub const LAZY_OPERATORS: &[&str] = &["??=", "||="];
pub const FIX_HINT: &str =
    "give the state an owner passed to its consumers and keep module-level values as read-only config";
pub const REGISTRY_HINT: &str = "write the registry as a dict literal in its owning module, listing every entry";
pub const SUMMARY: &str = "Module-level state written from functions: Python 'global' and in-place writes to module-level \
    collections; JS/TS reassignment of top-level let/var and writes to top-level array, object, Map, or Set literals; Rust \
    mutable statics and production writes through static interior mutability. Python/JS memos and test setup are allowed. \
    Rust exempts test scopes, infrastructure caches/sessions/pools/registries/locks/guards/metrics/counters, OnceLock \
    singletons, and read-only LazyLock values. A registry filled by a function that stores a parameter and hands it back is reported.";
const PYTHON_GLOBAL_HINTS: &[&str] = &[
    "global",
    "[",
    "{",
    "list",
    "dict",
    "set",
    "defaultdict",
    "Counter",
    "OrderedDict",
    "deque",
];
const SCRIPT_MUTABLE_HINTS: &[&str] = &["[", "{", "Map", "Set"];

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Global Mutation",
    summary: SUMMARY,
    languages: CheckLanguages::All,
    run: check_global_mutation,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/global_state.rs",
    "static mut STATE: usize = 0;\nfn bump() { unsafe { STATE += 1; } }\n",
));

fn is_test_setup(parsed: &ParsedFile, scope: Node<'_>) -> bool {
    let text = parsed.text.as_str();
    let Some(parent) = scope.parent() else {
        return false;
    };
    if parent.kind() == "arguments"
        && let Some(call) = parent.parent()
    {
        let func_field = crate::syntax::fields::field_ids(parsed.language).function;
        return crate::syntax::fields::child_by_field_id(call, func_field)
            .is_some_and(|function| TEST_HOOKS.contains(&node_text(text, function)));
    }
    parent.kind() == "decorated_definition"
        && named_children(parent)
            .into_iter()
            .any(|node| node.kind() == "decorator" && node_text(text, node).contains("fixture"))
}

fn mutation_finding(parsed: &ParsedFile, mutation: &Mutation<'_>, scope: Node<'_>) -> Finding {
    let hint = if ownership::is_registration(parsed.text.as_str(), mutation, scope) {
        REGISTRY_HINT
    } else {
        FIX_HINT
    };
    let action = mutation.action.describe();
    let owner = function_name(&parsed.text, scope);
    let message = format!("function '{owner}' {action} module-level '{}'; {hint}", mutation.name);
    finding(
        parsed,
        crate::syntax::line_of(mutation.node),
        CHECK_ID,
        Severity::Error,
        message,
    )
}

fn global_finding(parsed: &ParsedFile, statement: Node<'_>) -> Finding {
    let scopes = scopes_of(statement, SCOPE_KINDS);
    let scope_name = scopes.first().map_or_else(
        || "module level code".to_string(),
        |scope| format!("function '{}'", function_name(&parsed.text, *scope)),
    );
    let names = named_children(statement)
        .into_iter()
        .map(|name| node_text(&parsed.text, name))
        .collect::<Vec<_>>()
        .join(", ");
    let message = format!("{scope_name} rebinds module-level '{names}' through 'global'; {FIX_HINT}");
    finding(
        parsed,
        crate::syntax::line_of(statement),
        CHECK_ID,
        Severity::Error,
        message,
    )
}

fn mutated_globals(parsed: &ParsedFile) -> Globals<'_> {
    let mut collected = globals::module_globals(parsed);
    if collected.is_empty() {
        return collected;
    }
    let text = parsed.text.as_str();
    if parsed.is_ascii() {
        collected
            .retain(|name, _| text.matches(name).take(MIN_MUTATION_OCCURRENCES).count() >= MIN_MUTATION_OCCURRENCES);
        if collected.is_empty() {
            return collected;
        }
    }
    let lazy_names = lazy::lazily_initialized(parsed);
    if !lazy_names.is_empty() {
        collected.retain(|name, _| !lazy_names.contains(name));
    }
    collected
}

fn mutation_findings(parsed: &ParsedFile, globals: &Globals<'_>) -> Vec<Finding> {
    let text = parsed.text.as_str();
    let candidates = candidates::collect_candidates(parsed, globals);
    let owned = ownership::owned_collections(text, &candidates);
    let mut findings = Vec::new();
    for (mutation, scopes) in &candidates {
        let exempt = owned.contains(mutation.name)
            || lazy::is_lazy_initialization(text, mutation, scopes[0])
            || scopes.iter().any(|scope| is_test_setup(parsed, *scope));
        if !exempt {
            findings.push(mutation_finding(parsed, mutation, scopes[0]));
        }
    }
    findings
}

fn may_have_global_mutation(parsed: &ParsedFile) -> bool {
    let text = parsed.text.as_str();
    match parsed.language {
        Language::Python => PYTHON_GLOBAL_HINTS.iter().any(|hint| text.contains(hint)),
        language if language.is_script() => {
            text.contains("let")
                || text.contains("var")
                || (text.contains("const") && SCRIPT_MUTABLE_HINTS.iter().any(|hint| text.contains(hint)))
        }
        _ => false,
    }
}

pub fn check_global_mutation(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Rust {
        return rust::findings(parsed);
    }
    if !may_have_global_mutation(parsed) {
        return Vec::new();
    }
    let globals = mutated_globals(parsed);
    let statements = if parsed.language == Language::Python && parsed.text.contains("global") {
        parsed.nodes_of(&["global_statement"])
    } else {
        Vec::new()
    };
    if globals.is_empty() && statements.is_empty() {
        return Vec::new();
    }
    let mut findings = if globals.is_empty() {
        Vec::new()
    } else {
        mutation_findings(parsed, &globals)
    };
    findings.extend(statements.into_iter().map(|node| global_finding(parsed, node)));
    findings.sort_by_key(|finding| finding.line);
    findings
}
