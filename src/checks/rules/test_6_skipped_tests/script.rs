use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::marks::{SKIP_FIX, error, first_argument, is_script_const_bool};
use crate::checks::definitions::FileVisitor;
use crate::checks::testing::suite_b::script_scopes::{self, ScriptResolution};
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::python_scopes::ancestors;

pub(super) const SCRIPT_KINDS: &[&str] = &["import_statement", "call_expression"];

const ONLY_FIX: &str = "remove focus markers so the rest of the test suite is not skipped";
const SCRIPT_BASES: &[&str] = &["test", "it", "describe"];
const BARE_CALLEES: &[&str] = &["xit", "xtest", "xdescribe", "fit", "fdescribe"];
const ALWAYS_SKIPPED: &[&str] = &["test.todo", "it.todo", "xit", "xtest", "xdescribe"];
const ALWAYS_FOCUSED: &[&str] = &["fit", "fdescribe"];

fn member_variant(name: &str, member: &str, tagged: bool) -> bool {
    let Some((_, rest)) = name.split_once('.').filter(|(base, _)| SCRIPT_BASES.contains(base)) else {
        return false;
    };
    let rest = rest.strip_prefix("concurrent.").unwrap_or(rest);
    match rest.strip_suffix(".each") {
        Some(head) => tagged && head == member,
        None => rest == member,
    }
}

fn is_skipped(name: &str) -> bool {
    ALWAYS_SKIPPED.contains(&name) || member_variant(name, "skip", true)
}

fn is_focused(name: &str) -> bool {
    ALWAYS_FOCUSED.contains(&name) || member_variant(name, "only", true)
}

fn is_skip_if(name: &str) -> bool {
    member_variant(name, "skipIf", false)
}

fn is_run_if(name: &str) -> bool {
    member_variant(name, "runIf", false)
}

fn framework_source<'a>(parsed: &'a ParsedFile, statement: Node<'_>) -> &'a str {
    parsed
        .text_of(statement.child_by_field_name("source"))
        .unwrap_or("")
        .trim_matches(|character| matches!(character, '\'' | '"' | '`'))
}

fn framework_imports(parsed: &ParsedFile, imports: &[Node<'_>]) -> (FxHashSet<String>, FxHashSet<String>) {
    let mut bare: FxHashSet<String> = BARE_CALLEES.iter().map(|name| (*name).to_string()).collect();
    let mut roots: FxHashSet<String> = SCRIPT_BASES.iter().map(|name| (*name).to_string()).collect();
    let imported = imports
        .iter()
        .filter(|statement| script_scopes::FRAMEWORKS.contains(&framework_source(parsed, **statement)))
        .flat_map(|statement| script_scopes::imported_names(parsed, *statement));
    for (local, target) in imported {
        let name = target.split_once('.').map_or(target.as_str(), |(_, name)| name);
        if BARE_CALLEES.contains(&name) {
            bare.insert(local.clone());
        }
        if script_scopes::FRAMEWORKS.contains(&target.as_str()) || SCRIPT_BASES.contains(&name) {
            roots.insert(local);
        }
    }
    (bare, roots)
}

fn root_identifier<'tree>(parsed: &ParsedFile, function: Node<'tree>) -> Option<Node<'tree>> {
    let mut object = function.child_by_field_name("object");
    while let Some(current) = object.filter(|current| current.kind() == "member_expression") {
        object = current.child_by_field_name("object");
    }
    object.filter(|object| object.kind() == "identifier" && parsed.text_of(Some(*object)).is_some())
}

fn each_is_qualified(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let chained = function.child_by_field_name("object");
    chained.is_some_and(|object| {
        matches!(
            parsed.text_of(object.child_by_field_name("property")),
            Some("skip" | "only")
        )
    })
}

fn member_candidate(parsed: &ParsedFile, function: Node<'_>, root_names: &FxHashSet<String>) -> bool {
    let property = parsed.text_of(function.child_by_field_name("property")).unwrap_or("");
    let member = matches!(property, "skip" | "skipIf" | "runIf" | "only" | "todo" | "each");
    if !member || (property == "each" && !each_is_qualified(parsed, function)) {
        return false;
    }
    root_identifier(parsed, function).is_some_and(|root| root_names.contains(parsed.node_text(root)))
}

fn is_script_candidate(
    parsed: &ParsedFile,
    function: Node<'_>,
    bare_names: &FxHashSet<String>,
    root_names: &FxHashSet<String>,
) -> bool {
    if function.kind() != "member_expression" {
        return function.kind() == "identifier" && bare_names.contains(parsed.node_text(function));
    }
    member_candidate(parsed, function, root_names)
}

fn is_skip_name(parsed: &ParsedFile, call: Node<'_>, name: &str) -> bool {
    let (skip_if, run_if) = (is_skip_if(name), is_run_if(name));
    let first = first_argument(call.child_by_field_name("arguments").filter(|_| skip_if || run_if));
    is_skipped(name)
        || (skip_if && is_script_const_bool(parsed, first, true))
        || (run_if && is_script_const_bool(parsed, first, false))
}

fn script_finding(parsed: &ParsedFile, call: Node<'_>, name: &str) -> Option<Finding> {
    if is_focused(name) {
        return Some(error(parsed, call, format!("focused test '{name}(...)'; {ONLY_FIX}")));
    }
    let branched = ancestors(call)
        .into_iter()
        .any(|node| matches!(node.kind(), "if_statement" | "ternary_expression" | "switch_statement"));
    if branched || !is_skip_name(parsed, call, name) {
        return None;
    }
    Some(error(parsed, call, format!("skipped test '{name}(...)'; {SKIP_FIX}")))
}

fn is_test_file(parsed: &ParsedFile) -> bool {
    parsed
        .pure_path()
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(script_scopes::is_test_suffix)
}

fn resolved_name(resolution: &mut ScriptResolution, parsed: &ParsedFile, call: Node<'_>) -> String {
    let qualified = resolution.qualified(parsed, call);
    let framework = qualified.starts_with("vitest.") || qualified.starts_with("@jest/globals.");
    match framework.then(|| qualified.split_once('.')) {
        Some(Some((_, name))) => name.to_string(),
        _ => qualified,
    }
}

struct ScriptSkippedVisitor<'a> {
    has_framework: bool,
    imports: Vec<Node<'a>>,
    calls: Vec<Node<'a>>,
}

impl<'a> FileVisitor<'a> for ScriptSkippedVisitor<'a> {
    fn visit(&mut self, _parsed: &'a ParsedFile, node: Node<'a>) {
        if node.kind() == "import_statement" && self.has_framework {
            self.imports.push(node);
        } else if node.kind() == "call_expression" {
            self.calls.push(node);
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        let (bare_names, root_names) = framework_imports(parsed, &self.imports);
        let mut resolution: Option<ScriptResolution> = None;
        for call in self.calls {
            let Some(function) = call.child_by_field_name("function") else {
                continue;
            };
            if !is_script_candidate(parsed, function, &bare_names, &root_names) {
                continue;
            }
            let resolution = resolution.get_or_insert_with(ScriptResolution::default);
            let name = resolved_name(resolution, parsed, call);
            out.extend(script_finding(parsed, call, &name));
        }
    }
}

pub(super) fn start_script<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if !is_test_file(parsed) {
        return None;
    }
    Some(Box::new(ScriptSkippedVisitor {
        has_framework: parsed.text.contains("vitest") || parsed.text.contains("@jest/globals"),
        imports: Vec::new(),
        calls: Vec::new(),
    }))
}
