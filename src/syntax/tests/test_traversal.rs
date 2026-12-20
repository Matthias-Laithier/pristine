use super::*;
use crate::syntax::parsing::{
    compact_str, is_async, is_docstring, module_statements, owned_nodes, returns_jsx, root_of, script_function_name,
    subtree_nodes, typed_subtree_nodes, unwrapped,
};
use crate::syntax::{FUNCTION_KINDS, NESTED_SCOPE_KINDS, named_children};

const PREORDER: &[&str] = &[
    "module",
    "function_definition",
    "identifier",
    "parameters",
    "identifier",
    "block",
    "return_statement",
    "call",
    "identifier",
    "argument_list",
    "identifier",
];

#[test]
fn traversal_helpers_match_preorder_behavior() {
    let parsed = parse(Language::Python, "def send_order(order):\n    return print(order)\n");
    let kinds: Vec<_> = parsed.nodes().iter().map(|node| node.kind()).collect();
    assert_eq!(kinds, PREORDER);
    assert_eq!(parsed.nodes_by_type()["call"].len(), 1);
    let function = parsed.nodes()[1];
    assert_eq!(root_of(&parsed), parsed.root());
    assert_eq!(root_of(&function), function);
}

#[test]
fn subtree_helpers_match_subtree_behavior() {
    let parsed = parse(Language::Python, "def send_order(order):\n    return print(order)\n");
    let function = parsed.nodes()[1];
    let subtree: Vec<_> = subtree_nodes(function).iter().map(|node| node.kind()).collect();
    assert_eq!(subtree, PREORDER[1..]);
    assert_eq!(typed_subtree_nodes(function, &["call"]).len(), 1);

    let calls = crate::syntax::calls::calls_of(&parsed, "call");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1, "print");
    assert_eq!(calls[0].2.len(), 1);
    assert_eq!(calls[0].2[0].kind(), "identifier");
    assert_eq!(crate::syntax::calls::calls_in(&parsed.text, function, "call").len(), 1);
}

#[test]
fn module_unwrapping_and_owned_nodes_preserve_boundaries() {
    let parsed = parse(Language::TypeScript, "export function f() {}\nconst value = 1;\n");
    let statements = module_statements(parsed.root());
    assert_eq!(statements[0].kind(), "function_declaration");
    assert_eq!(
        unwrapped(named_children(parsed.root())[0]).kind(),
        "function_declaration"
    );

    let python = parse(
        Language::Python,
        "def outer():\n    x = 1\n    def inner():\n        y = 2\n    return x\n",
    );
    let outer = first(&named_children(python.root()), "function_definition");
    let owned = owned_nodes(outer, NESTED_SCOPE_KINDS);
    assert!(!owned.iter().any(|node| node.kind() == "function_definition"));
    assert!(owned.iter().any(|node| node.kind() == "return_statement"));
}

#[test]
fn names_async_docstrings_and_comments_match_python_helpers() {
    let parsed = parse(
        Language::Python,
        "\"\"\"module\"\"\"\n# plain\nasync def f():\n    \"\"\"doc\"\"\"\n    return 1\n",
    );
    let function = first(&named_children(parsed.root()), "function_definition");
    assert_eq!(parsed.function_name(function), "f");
    assert!(is_async(function));
    let comments = parsed.comments();
    assert_eq!(comments.len(), 3);
    assert!(comments[0].is_documentation);
    assert!(!comments[1].is_documentation);
    assert!(comments[2].is_documentation);
    assert!(is_docstring(first_named_docstring(&parsed)));
    assert_eq!(parsed.functions()[0].name, "f");
    assert_eq!(compact_str(" foo \n bar\t"), "foobar");
    assert_eq!(compact_str("foo"), "foo");
}

fn first_named_docstring(parsed: &ParsedFile) -> Node<'_> {
    parsed
        .nodes()
        .into_iter()
        .find(|node| {
            matches!(node.kind(), "docstring" | "string")
                && parsed.node_text(*node) == "\"\"\"doc\"\"\""
                && is_docstring(*node)
        })
        .expect("fixture defines the docstring")
}

#[test]
fn script_function_names_unwrap_variables_parentheses_and_hocs() {
    let parsed = parse(
        Language::Tsx,
        concat!(
            "const A = memo(() => <div />);\n",
            "const B = React.forwardRef((props) => <div />);\n",
            "const C = (() => 1);\n",
            "const D = function named() { return 1; };\n",
        ),
    );
    let names: Vec<_> = parsed
        .nodes_of(FUNCTION_KINDS)
        .into_iter()
        .filter(|node| node.kind() == "arrow_function" || node.kind() == "function_expression")
        .map(|node| script_function_name(&parsed.text, node))
        .collect();
    assert_eq!(names, vec![Some("A"), Some("B"), Some("C"), Some("named")]);
}

#[test]
fn jsx_return_detection_does_not_enter_nested_functions() {
    let parsed = parse(
        Language::Tsx,
        "function Outer() { const Inner = () => <div />; return null; }\n",
    );
    let functions = parsed.nodes_of(FUNCTION_KINDS);
    assert!(!returns_jsx(first(&functions, "function_declaration")));
    assert!(returns_jsx(first(&functions, "arrow_function")));
}

fn walk_ids(parsed: &ParsedFile, kinds: &[&str]) -> Vec<usize> {
    parsed
        .all_named_nodes()
        .into_iter()
        .filter(|node| kinds.contains(&node.kind()))
        .map(|node| node.id())
        .collect()
}

fn assert_indexed_matches_walk(parsed: &ParsedFile, calls: &[usize], multi: &[usize]) {
    let actual_calls: Vec<_> = parsed.nodes_of(&["call"]).into_iter().map(|n| n.id()).collect();
    assert_eq!(actual_calls, calls);
    let actual_multi: Vec<_> = parsed
        .nodes_of(&["call", "function_definition", "return_statement"])
        .into_iter()
        .map(|n| n.id())
        .collect();
    assert_eq!(actual_multi, multi);
}

#[test]
fn concurrent_index_and_import_bindings_match_tree_walk() {
    let source = concat!(
        "import os as operating_system\n",
        "from pathlib import Path as FilePath\n",
        "def outer(a, b):\n",
        "    x = f(g(a), h(b))\n",
        "    for item in items:\n",
        "        if check(item):\n",
        "            emit(wrap(item))\n",
        "    return finish(x)\n",
        "def second():\n",
        "    return ping(pong())\n",
    );
    let parsed = parse(Language::Python, source);
    let calls = walk_ids(&parsed, &["call"]);
    let multi = walk_ids(&parsed, &["call", "function_definition", "return_statement"]);
    let bindings = parsed.import_bindings();
    std::thread::scope(|scope| {
        let check = || {
            assert_indexed_matches_walk(&parsed, &calls, &multi);
            assert_eq!(parsed.import_bindings(), bindings);
        };
        for _ in 0..4 {
            scope.spawn(check);
        }
    });
}

#[test]
fn comments_inside_anonymous_python_operators_are_indexed() {
    let text = "x = (a not  # type: ignore\n in b)\ny = (a is  # pyright: ignore\n not b)\n";
    let parsed = parse(Language::Python, text);
    assert!(!parsed.root().has_error());
    let comments = parsed.nodes_of(&["comment"]);
    assert_eq!(comments.len(), 2);
    assert_eq!(typed_subtree_nodes(parsed.root(), &["comment"]), comments);
    assert_eq!(subtree_nodes(comments[0].parent().unwrap()), [comments[0]]);
}

#[test]
fn syntax_error_trees_preserve_empty_index() {
    let broken = parse(Language::Python, "def broken(:\n    call()\n");
    assert!(broken.root().has_error());
    assert!(broken.nodes_of(&["call"]).is_empty());
    assert!(broken.import_bindings().is_empty());
}
