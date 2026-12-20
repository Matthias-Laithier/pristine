mod rules;
use crate::checks::boundaries::frontend_a::common::{
    JSX_LANGUAGES, JSX_OPENING_KINDS, LazySet, ScriptContext, callee_text, check_finding, is_eligible, jsx_attr,
    lazy_set,
};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::owned_nodes;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, named_children};
use rules::check_index_keys;
use tree_sitter::Node;
const CHECK_ID: &str = "SAFE-21";
const MIN_MAP_PARAMS: usize = 2;
const KEY_FIX: &str = "use a stable unique identifier from the item instead of the array index";
const RANDOM_KEY_PREFIX: &str = "uses unstable random/timestamp React key '";
const RANDOM_KEY_SUFFIX: &str =
    "()'; this destroys and remounts the component on every render — use a stable unique item id";

static RANDOM_KEY_CALLEES: LazySet =
    lazy_set!("Math.random crypto.randomUUID randomUUID uuid uuidv4 uuidv1 nanoid Date.now");
pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Array Index as React Key",
    summary: "Passing the second .map() callback parameter (array index) directly as a JSX key prop in TSX/JSX.",
    languages: CheckLanguages::ScriptOnly,
    run: check_index_keys,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;
#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::boundaries::frontend_a::common::test_cases;
    use crate::checks::boundaries::frontend_a::common::tests::{E, lines, parse};
    use crate::syntax::Language;
    test_cases! {
    source, findings;
        flags_array_index_as_react_key_and_allows_item_id => (|source: &str| check_index_keys(&parse("List.tsx", Language::Tsx, source)), concat!(
            "interface Item { id: string; label: string }\nexport function List({ items }: { items: Item[] }) {\n  return (\n    <ul>\n      {items.map((item, idx) => <li key={idx}>{item.label}</li>)}\n      {items.map((item, idx) => <li key={item.id}>{idx}</li>)",
            "}\n    </ul>\n  );\n}\n",
            ), [(5, E)], {
            assert_eq!(
                        findings[0].message,
                        "uses array index 'idx' as React key; use a stable unique identifier from the item instead of the array index"
                    );
        }),
        flags_js_default_index_parameter_as_react_key => (|source: &str| check_index_keys(&parse("List.js", Language::JavaScript, source)), "export function List({ items }) {\n  return <ul>{items.map((item, i = 0) => <li key={i}>{item}</li>)}</ul>;\n}\n", [(2, E)]),
        flags_template_and_stringified_index_keys => (|source: &str| check_index_keys(&parse("List.tsx", Language::Tsx, source)), concat!(
            "export const List = ({ items }: { items: string[] }) => (\n  <ul>\n    {items.map((item, index) => <li key={`i-${index}`}>{item}</li>)}\n    {items.map((item, index) => <li key={String(index)}>{item}</li>)}\n    {items.map((item, index) => <li key={`",
            "${index}-${item}`}>{item}</li>)}\n  </ul>\n);\n",
            ), [(3, E), (4, E)]),
    }

    #[test]
    fn flags_random_timestamp_keys() {
        let source = "export const List = ({ items }: { items: string[] }) => (\n  <ul>\n    {items.map((item) => <li key={Math.random()}>{item}</li>)}\n    <li key={crypto.randomUUID()} />\n    <li key={Date.now()} />\n  </ul>\n);\n";
        let findings = check_index_keys(&parse("List.tsx", Language::Tsx, source));
        assert_eq!(lines(&findings), [(3, E), (4, E), (5, E)]);
        assert!(
            findings[0]
                .message
                .contains("random/timestamp React key 'Math.random()'")
        );
    }

    #[test]
    fn ignores_typescript_without_jsx_and_non_map_keys() {
        let source = "export function keys(items: string[]): string[] {\n  return items.map((item) => item);\n}\n";
        assert!(check_index_keys(&parse("keys.ts", Language::TypeScript, source)).is_empty());
        let plain = "export const List = ({ items }: { items: string[] }) => (\n  <ul>{items.map((item) => <li key={item}>{item}</li>)}</ul>\n);\n";
        assert!(check_index_keys(&parse("List.tsx", Language::Tsx, plain)).is_empty());
    }
}
