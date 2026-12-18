use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::syntax::{FUNCTION_KINDS, ParsedFile};

mod bindings;

pub(super) use bindings::{SCOPES, imported_names, scope_bindings};

pub(super) const FRAMEWORKS: &[&str] = &["vitest", "@jest/globals"];
pub(super) const TEST_NAMES: &[&str] = &["test", "it"];
pub(super) const MODIFIERS: &[&str] = &["only", "skip", "todo", "concurrent", "sequential", "each", "for"];
const SCRIPT_EXTENSIONS: &[&str] = &["ts", "tsx", "js", "jsx", "mts", "cts", "mjs", "cjs"];
pub(super) const GLOBALS: &[&str] = &[
    "test",
    "it",
    "expect",
    "vi",
    "jest",
    "describe",
    "beforeEach",
    "beforeAll",
    "Math",
    "setTimeout",
    "Date",
    "fit",
    "fdescribe",
    "xit",
    "xtest",
    "xdescribe",
];

pub(super) fn is_test_suffix(name: &str) -> bool {
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    SCRIPT_EXTENSIONS.contains(&extension) && (stem.ends_with(".test") || stem.ends_with(".spec"))
}

#[derive(Default)]
pub(super) struct ScriptResolution {
    scopes: FxHashMap<usize, FxHashMap<String, Option<String>>>,
    calls: FxHashMap<usize, String>,
    imports: Option<FxHashMap<String, String>>,
}

impl ScriptResolution {
    fn may_resolve(&mut self, parsed: &ParsedFile, name: &str, names: &[&str]) -> bool {
        names.contains(&name) || FRAMEWORKS.contains(&name) || self.imports(parsed).contains_key(name)
    }

    fn imports(&mut self, parsed: &ParsedFile) -> &mut FxHashMap<String, String> {
        self.imports.get_or_insert_with(|| {
            let mut imports = FxHashMap::default();
            for statement in parsed.nodes_of(&["import_statement"]) {
                imports.extend(imported_names(parsed, statement));
            }
            imports
        })
    }

    fn binding(&mut self, parsed: &ParsedFile, scope: Node<'_>, name: &str) -> Option<Option<String>> {
        self.scopes
            .entry(scope.id())
            .or_insert_with(|| scope_bindings(parsed, scope))
            .get(name)
            .cloned()
    }

    fn resolve(&mut self, parsed: &ParsedFile, name: &str, at: Node<'_>) -> Option<String> {
        let mut current = at.parent();
        while let Some(scope) = current {
            if SCOPES.contains(&scope.kind())
                && let Some(value) = self.binding(parsed, scope, name)
            {
                return value;
            }
            current = scope.parent();
        }
        GLOBALS.contains(&name).then(|| name.to_string())
    }

    pub(super) fn qualified(&mut self, parsed: &ParsedFile, call: Node<'_>) -> String {
        if let Some(cached) = self.calls.get(&call.id()) {
            return cached.clone();
        }
        let callee = parsed.callee_of(call);
        let (head, separator, tail) = match callee.split_once('.') {
            Some((head, tail)) => (head, ".", tail),
            None => (callee.as_ref(), "", ""),
        };
        let value = self
            .resolve(parsed, head, call)
            .map_or_else(String::new, |binding| format!("{binding}{separator}{tail}"));
        self.calls.insert(call.id(), value.clone());
        value
    }
}

fn framework_target<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> Node<'tree> {
    let chained = call
        .child_by_field_name("function")
        .filter(|node| node.kind() == "call_expression")
        .filter(|node| node.child_by_field_name("function").is_some());
    let Some(function) = chained else {
        return call;
    };
    match parsed.callee_of(function).rsplit('.').next() {
        Some("each" | "for") => function,
        _ => call,
    }
}

fn callee_members_match(callee: &str, names: &[&str]) -> bool {
    let Some((_, tail)) = callee.split_once('.') else {
        return true;
    };
    let mut members = tail.split('.');
    let head = members.next().unwrap_or("");
    (names.contains(&head) || MODIFIERS.contains(&head)) && members.all(|member| MODIFIERS.contains(&member))
}

fn resolution_head(qualified: &str, names: &[&str]) -> bool {
    let mut parts = qualified.split('.');
    let first = parts.next().unwrap_or("");
    let head = match FRAMEWORKS.contains(&first) {
        true => parts.next().unwrap_or(""),
        false => first,
    };
    names.contains(&head) && parts.all(|part| MODIFIERS.contains(&part))
}

fn framework_call(parsed: &ParsedFile, call: Node<'_>, names: &[&str], resolution: &mut ScriptResolution) -> bool {
    let target = framework_target(parsed, call);
    let callee = parsed.callee_of(target);
    let head = callee.split('.').next().unwrap_or("");
    if !callee_members_match(callee.as_ref(), names) || !resolution.may_resolve(parsed, head, names) {
        return false;
    }
    resolution_head(&resolution.qualified(parsed, target), names)
}

fn callback<'tree>(call: Node<'tree>) -> Option<Node<'tree>> {
    let arguments = call.child_by_field_name("arguments")?;
    (0..arguments.named_child_count())
        .rev()
        .filter_map(|index| arguments.named_child(u32::try_from(index).ok()?))
        .find(|node| FUNCTION_KINDS.contains(&node.kind()))
}

fn has_test_suffix(parsed: &ParsedFile) -> bool {
    parsed
        .pure_path()
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(is_test_suffix)
}

pub(super) fn resolved_tests<'tree>(parsed: &'tree ParsedFile, calls: &[Node<'tree>]) -> Vec<Node<'tree>> {
    if !parsed.language.is_script() || !has_test_suffix(parsed) {
        return Vec::new();
    }
    let mut resolution = ScriptResolution::default();
    calls
        .iter()
        .filter_map(|&call| callback(call).filter(|_| framework_call(parsed, call, TEST_NAMES, &mut resolution)))
        .collect()
}
