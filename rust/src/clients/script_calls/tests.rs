use super::*;
use crate::clients::test_support::typescript as parse;

#[test]
fn script_bindings_skip_type_only_imports() {
    let parsed = parse("a.ts", "import fs from 'node:fs';\nimport type { T } from 'types';\n");
    let bindings = script_bindings(&parsed);
    assert_eq!(bindings.get("fs").map(String::as_str), Some("node:fs/default"));
    assert!(!bindings.contains_key("T"));
}

#[test]
fn qualified_calls_resolve_and_respect_shadowing() {
    let parsed = parse(
        "a.ts",
        "import fs from 'node:fs';\nexport function demo() {\n  class fs {\n    static readFileSync(p: string) { return p; }\n  }\n  return fs.readFileSync('x');\n}\n",
    );
    let bindings = script_bindings(&parsed);
    let call = parsed.nodes_of(&["call_expression"])[0];
    let mut scopes = ScriptScopes::new();
    assert_eq!(qualified_script_call(&parsed, call, &bindings, &mut scopes), None);
}

#[test]
fn qualified_calls_without_shadowing() {
    let parsed = parse("a.ts", "import fs from 'node:fs';\nfs.readFileSync('x');\n");
    let bindings = script_bindings(&parsed);
    let call = parsed.nodes_of(&["call_expression"])[0];
    let mut scopes = ScriptScopes::new();
    assert_eq!(
        qualified_script_call(&parsed, call, &bindings, &mut scopes).as_deref(),
        Some("node:fs/default/readFileSync")
    );
}

#[test]
fn bound_names_handle_deep_patterns() {
    let depth = 200;
    let pattern = format!("{}x{}", "[".repeat(depth), "]".repeat(depth));
    let parsed = parse("a.ts", &format!("const {pattern} = source;\n"));
    let declarator = parsed.nodes_of(&["variable_declarator"])[0];
    assert_eq!(
        bound_names(&parsed, declarator.child_by_field_name("name")),
        ["x".to_string()].into_iter().collect()
    );
}

#[test]
fn local_nodes_stop_at_functions_and_blocks() {
    let parsed = parse(
        "a.ts",
        "function outer() {\n  const a = 1;\n  function inner() { const b = 2; }\n}\n",
    );
    let outer = parsed.nodes_of(&["function_declaration"])[0];
    let nodes = local_nodes(&parsed, outer, false);
    assert!(nodes.iter().any(|node| node.kind() == "statement_block"));
    assert!(!nodes.iter().any(|node| node.kind() == "variable_declarator"));
    let with_blocks = local_nodes(&parsed, outer, true);
    assert!(with_blocks.iter().any(|node| node.kind() == "variable_declarator"));
    let inner = parsed.nodes_of(&["function_declaration"])[1];
    assert!(with_blocks.iter().any(|node| node.id() == inner.id()));
    let declarators = with_blocks
        .iter()
        .filter(|node| node.kind() == "variable_declarator")
        .count();
    assert_eq!(declarators, 1);
}

#[test]
fn imported_and_declaration_names() {
    let parsed = parse("a.ts", "import { Alpha, Beta as B } from 'pkg';\nconst value = 1;\n");
    let statement = parsed.nodes_of(&["import_statement"])[0];
    let names = imported_names(&parsed, statement);
    assert!(names.contains("Alpha"));
    assert!(names.contains("B"));
    let declarator = parsed.nodes_of(&["variable_declarator"])[0];
    assert!(declaration_names(&parsed, declarator, true).contains("value"));
}
