use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::checks::testing::suite_a::script_scopes::has_script_test_suffix;
use crate::clients::syntax::qualified_callee;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{Language, ParsedFile, kind_id_for, line_of};
use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::LazyLock;
use tree_sitter::Node;
mod python;
mod rust;
mod rust_guards;
#[cfg(test)]
mod tests;
mod timers;
const CHECK_ID: &str = "TEST-3";
const OUTSIDE_WORLD: &str = "test reads the outside world through";
const SEED_FIX: &str = "seed it with random.seed or random.Random(seed), or inject fixed values";
const SLEEP_FIX: &str =
    "wait on an explicit signal from a fake, or poll for the condition with a deadline, instead of guessing a delay";
const CLOCK_FIX: &str =
    "freeze the clock with freezegun or time_machine, or inject a fixed timestamp instead of reading wall-clock time";
const SCRIPT_CLOCK_FIX: &str =
    "use fake timers, setSystemTime, or an explicit fixed Date instead of reading wall-clock time";
const SCRIPT_SEED_FIX: &str = "inject fixed values or a seeded random generator";
const IMPLICIT_MODULES: &[&str] = &["time", "random", "asyncio"];
const FIXES: &[(&str, &str)] = &[("sleep", SLEEP_FIX), ("random", SEED_FIX), ("clock", CLOCK_FIX)];
const SCRIPT_FIXES: &[(&str, &str)] = &[("random", SCRIPT_SEED_FIX), ("clock", SCRIPT_CLOCK_FIX)];
const PYTHON_MENTIONS: &[&str] = &["sleep", "random", "now", "today"];
const SCRIPT_MENTIONS: &[&str] = &["random", "setTimeout", "Date"];
static CLOCK_TARGET: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\b(?:datetime|date|time)\b").ok());
pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Nondeterministic Test Patterns",
        summary: "Python test modules (test paths that define test functions or classes, and conftest.py) that sleep directly in a test function outside loops, call module-level random functions without a seed, or read wall-clock time via datetime.now/datetime.today/date.today without clock freezing or patching. Files that patch sleep exempt sleeps, a zero sleep is \
a yield, and a seeded file exempts randomness. JS/TS/JSX/TSX .test/.spec callbacks check global Math.random, setTimeout, Date.now(), and zero-arg new Date(); proven Jest/Vitest fake timers in the same callback or enclosing beforeEach/beforeAll hook exempt timers and wall-clock time, while setSystemTime and spyOn(Date, ...) exempt wall-clock time. \
Rust test scopes check std::thread::sleep/thread::sleep/tokio::time::sleep/async_std::task::sleep (exempting zero-duration yields and bounded deadline/range polling loops) and unguarded process-global state writes (std::env::set_var, remove_var, set_current_dir), exempting Drop restores, single-test sync integration targets, and functions serialized with #[serial]/#[file_serial] or a prior 0-arg .lock()/.write() guard.",
        languages: CheckLanguages::All,
        run: check_nondeterministic_tests,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if parsed.language == Language::Rust {
        return rust::start_rust(parsed);
    }
    if !parsed.is_test {
        return None;
    }
    if parsed.language == Language::Python {
        return PYTHON_MENTIONS
            .iter()
            .any(|token| parsed.text.contains(token))
            .then(python::start_python);
    }
    let has_marker = SCRIPT_MENTIONS.iter().any(|token| parsed.text.contains(token));
    (parsed.language.is_script() && has_marker && has_script_test_suffix(parsed.pure_path())).then(|| {
        let has_hooks = timers::CLOCK_SETUP_TOKENS
            .iter()
            .any(|token| parsed.text.contains(token))
            && timers::HOOKS.iter().any(|hook| parsed.text.contains(hook));
        Box::new(ScriptNondetVisitor {
            call_id: kind_id_for(parsed.language, "call_expression"),
            has_date: parsed.text.contains("Date"),
            has_hooks,
            candidates: Vec::new(),
            hook_calls: Vec::new(),
        }) as Box<dyn FileVisitor<'a> + 'a>
    })
}

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::test_file(
    "tests/orders_test.rs",
    "#[test]\nfn sleeps() {\n    std::thread::sleep(std::time::Duration::from_millis(10));\n}\n",
));
struct ScriptNondetVisitor<'a> {
    call_id: u16,
    has_date: bool,
    has_hooks: bool,
    candidates: Vec<(Node<'a>, &'static str)>,
    hook_calls: Vec<Node<'a>>,
}

impl<'a> FileVisitor<'a> for ScriptNondetVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if node.kind_id() == self.call_id {
            let callee = callee_of(&parsed.text, node);
            if let Some((_, name)) = timers::call_kind(&callee) {
                self.candidates.push((node, name));
            }
            if self.has_hooks && timers::may_be_hook_callee(&callee) {
                self.hook_calls.push(node);
            }
        } else if self.has_date && timers::is_zero_arg_new_date(parsed, node) {
            self.candidates.push((node, "new Date"));
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if self.candidates.is_empty() {
            return;
        }
        out.extend(
            timers::nondeterministic_calls(parsed, &self.candidates, &self.hook_calls)
                .into_iter()
                .map(|(node, callee, kind)| finding(parsed, node, callee, kind, true)),
        );
    }
}

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => rust::RUST_KINDS,
        Language::Python => &["call"],
        lang if lang.is_script() => &["call_expression", "new_expression"],
        _ => &[],
    }
}

fn lookup(fixes: &[(&'static str, &'static str)], kind: &str) -> Option<&'static str> {
    fixes.iter().find(|(name, _)| *name == kind).map(|(_, fix)| *fix)
}
fn finding(parsed: &ParsedFile, node: Node<'_>, callee: &str, kind: &str, script: bool) -> Finding {
    let fix = if script && let Some(fix) = lookup(SCRIPT_FIXES, kind) {
        fix
    } else {
        lookup(FIXES, kind).unwrap_or("")
    };
    Finding::code(
        parsed.path.clone(),
        line_of(node),
        CHECK_ID,
        Severity::Warning,
        format!("{OUTSIDE_WORLD} '{callee}()'; {fix}"),
    )
}
pub fn check_nondeterministic_tests(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
fn implicit_module_names(parsed: &ParsedFile, heads: &FxHashSet<String>) -> FxHashSet<String> {
    if heads.is_empty() {
        return FxHashSet::default();
    }
    let obj_field = field_ids(Language::Python).object;
    let mut uses: FxHashMap<&str, bool> = heads.iter().map(|head| (head.as_str(), true)).collect();
    for node in parsed.nodes_of(&["identifier"]) {
        let Some(is_module) = uses.get_mut(parsed.node_text(node)) else {
            continue;
        };
        let object = node.parent().and_then(|parent| child_by_field_id(parent, obj_field));
        *is_module &= object.is_some_and(|object| object.id() == node.id());
    }
    uses.into_iter()
        .filter(|(_, is_module)| *is_module)
        .map(|(head, _)| head.to_string())
        .collect()
}
fn implicit_heads(bindings: &FxHashMap<String, String>, raw: &[(Node<'_>, String)]) -> FxHashSet<String> {
    raw.iter()
        .filter_map(|(_, callee)| {
            let head = callee.split('.').next().unwrap_or("");
            (IMPLICIT_MODULES.contains(&head) && !bindings.contains_key(head)).then(|| head.to_string())
        })
        .collect()
}
fn qualified_calls<'a>(
    parsed: &ParsedFile,
    bindings: &FxHashMap<String, String>,
    raw: &[(Node<'a>, String)],
) -> Vec<(Node<'a>, String, String)> {
    let implicit = implicit_module_names(parsed, &implicit_heads(bindings, raw));
    raw.iter()
        .map(|(node, callee)| {
            let head = callee.split('.').next().unwrap_or("");
            let qualified = if implicit.contains(head) {
                callee.clone()
            } else {
                qualified_callee(callee, bindings).unwrap_or_default()
            };
            (*node, callee.clone(), qualified)
        })
        .collect()
}
