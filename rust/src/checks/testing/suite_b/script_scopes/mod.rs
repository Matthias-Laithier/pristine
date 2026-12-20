use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::syntax::{FUNCTION_KINDS, ParsedFile};

pub(crate) use crate::syntax::script_semantics::script_imported_names as imported_names;

pub(crate) const FRAMEWORKS: &[&str] = &["vitest", "@jest/globals"];
pub(crate) const TEST_NAMES: &[&str] = &["test", "it"];
pub(crate) const MODIFIERS: &[&str] = &["only", "skip", "todo", "concurrent", "sequential", "each", "for"];
const SCRIPT_EXTENSIONS: &[&str] = &["ts", "tsx", "js", "jsx", "mts", "cts", "mjs", "cjs"];

pub(crate) fn is_test_suffix(name: &str) -> bool {
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    SCRIPT_EXTENSIONS.contains(&extension) && (stem.ends_with(".test") || stem.ends_with(".spec"))
}

#[derive(Default)]
pub(crate) struct ScriptResolution {
    calls: FxHashMap<usize, String>,
}

impl ScriptResolution {
    fn may_resolve(&self, parsed: &ParsedFile, name: &str, names: &[&str]) -> bool {
        names.contains(&name)
            || FRAMEWORKS.contains(&name)
            || parsed.script_test_semantics().imports().contains_key(name)
    }

    pub(crate) fn qualified(&mut self, parsed: &ParsedFile, call: Node<'_>) -> String {
        if let Some(cached) = self.calls.get(&call.id()) {
            return cached.clone();
        }
        let value = parsed.script_test_semantics().qualified(parsed, call);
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

pub(crate) fn resolved_tests<'tree>(parsed: &'tree ParsedFile, calls: &[Node<'tree>]) -> Vec<Node<'tree>> {
    if !parsed.language.is_script() || !has_test_suffix(parsed) {
        return Vec::new();
    }
    let mut resolution = ScriptResolution::default();
    calls
        .iter()
        .filter_map(|&call| callback(call).filter(|_| framework_call(parsed, call, TEST_NAMES, &mut resolution)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{ScriptResolution, resolved_tests};
    use crate::syntax::{Language, ParsedFile};

    fn parse(source: &str) -> ParsedFile {
        ParsedFile::parse(
            "tests/orders.test.ts".to_string(),
            Language::TypeScript,
            source.to_string(),
            true,
        )
        .expect("fixture parses")
    }

    #[test]
    fn catch_and_for_in_shadow_test_and_mock_globals_for_suite_b() {
        let source = concat!(
            "test(\"real\", () => {\n",
            "  try { work(); } catch (test) { test(\"shadowed\", () => {}); }\n",
            "  for (const vi of mocks) { vi.mock(\"./dep\"); }\n",
            "  try { work(); } catch (vi) { vi.mock(\"./dep\"); }\n",
            "  for (let test of runners) { test(\"looped\", () => {}); }\n",
            "  vi.mock(\"./dep\");\n",
            "});\n",
        );
        let parsed = parse(source);
        let calls = parsed.nodes_of(&["call_expression"]);
        let tests = resolved_tests(&parsed, &calls);
        assert_eq!(tests.len(), 1);
        assert_eq!(tests[0].start_position().row, 0);

        let mut resolution = ScriptResolution::default();
        let mock_calls: Vec<String> = calls
            .iter()
            .filter(|call| parsed.node_text(**call).starts_with("vi.mock"))
            .map(|call| resolution.qualified(&parsed, *call))
            .collect();
        assert_eq!(mock_calls, vec!["", "", "vi.mock"]);
    }
}
