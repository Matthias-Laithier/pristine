use rustc_hash::FxHashMap;

use super::*;
use crate::clients::test_support::{python as parse, typescript};

#[test]
fn import_bindings_cover_aliases_and_from_imports() {
    let parsed = parse(
        "a.py",
        "import os.path as path\nimport pkg.mod\nfrom pkg.sub import thing as renamed\n",
    );
    let bindings = import_bindings(&parsed);
    assert_eq!(bindings.get("path").map(String::as_str), Some("os.path"));
    assert_eq!(bindings.get("pkg").map(String::as_str), Some("pkg"));
    assert_eq!(bindings.get("renamed").map(String::as_str), Some("pkg.sub.thing"));
}

#[test]
fn qualified_callee_resolves_heads_and_dotted_forms() {
    let mut bindings = FxHashMap::default();
    bindings.insert("httpx".to_string(), "httpx".to_string());
    bindings.insert("client".to_string(), "httpx.Client".to_string());
    let cases = [
        ("httpx.AsyncClient", Some("httpx.AsyncClient")),
        ("client", Some("httpx.Client")),
        ("client.get", Some("httpx.Client.get")),
        ("unknown.thing", None),
    ];
    for (callee, expected) in cases {
        assert_eq!(qualified_callee(callee, &bindings).as_deref(), expected, "{callee}");
    }
}

#[test]
fn receiver_and_parameters_handle_methods() {
    let parsed = parse(
        "a.py",
        "class A:\n    def run(self, value: int, *args) -> None:\n        pass\n",
    );
    let function = parsed.nodes_of(&["function_definition"])[0];
    assert!(is_method(function));
    assert_eq!(receiver_name(&parsed, function).as_deref(), Some("self"));
    assert!(parameters_in(&parsed, function).contains_key("value"));
    assert!(!is_variadic(parsed.nodes_of(&["typed_parameter"])[0]));
}

#[test]
fn own_nodes_stops_at_boundaries() {
    let parsed = parse("a.py", "def outer():\n    def inner():\n        pass\n    call()\n");
    let outer = parsed.nodes_of(&["function_definition"])[0];
    let inner = parsed.nodes_of(&["function_definition"])[1];
    let nodes = own_nodes(&parsed, outer, &[FUNCTION_KIND]);
    assert!(nodes.iter().any(|node| node.id() == inner.id()));
    assert!(
        !nodes
            .iter()
            .any(|node| node.kind() == "call" && node.parent().is_some_and(|parent| parent.id() == inner.id()))
    );
}

#[test]
fn extracts_quoted_strings() {
    let parsed = typescript("a.ts", "import a from 'pkg-a';\nimport b from \"pkg-b\";\n");
    let values: Vec<String> = parsed
        .nodes_of(STRING_LITERAL_KINDS)
        .into_iter()
        .filter_map(|node| string_content(&parsed, Some(node)))
        .collect();
    assert!(values.contains(&"pkg-a".to_string()));
    assert!(values.contains(&"pkg-b".to_string()));
}

#[test]
fn non_string_nodes_return_none() {
    let parsed = typescript("a.ts", "const x = 1;\n");
    let number = parsed.nodes_of(&["number"])[0];
    assert_eq!(string_content(&parsed, Some(number)), None);
    assert_eq!(string_content(&parsed, None), None);
}
