use rustc_hash::FxHashSet;
use tree_sitter::{Node, TreeCursor};

use crate::syntax::{Language, parse_tree};

use super::super::super::shapes::{
    KIND_CATCH, KIND_CLASS_DECLARATION, KIND_FOR_IN, KIND_FUNCTION_DECLARATION, KIND_LEXICAL, KIND_SCOPE_STOP,
    KIND_VARIABLE_DECLARATION, ShapeTable, table_for,
};
use super::{collect_decl, collect_function_locals};

const DECL_FLAGS: u32 =
    KIND_LEXICAL | KIND_VARIABLE_DECLARATION | KIND_FOR_IN | KIND_CLASS_DECLARATION | KIND_FUNCTION_DECLARATION;
const TS_SOURCE: &str = r#"
function complex(flag: boolean, items: string[]) {
    const topConst = 1;
    let topLet = 2;
    var topVar = 3;
    if (flag) {
        const innerIfConst = 10;
        var hoistedIf = 11;
    } else {
        let innerElseLet = 12;
        var hoistedElse = 13;
    }
    for (var i = 0; i < 3; i++) {
        let innerForLet = i;
        var hoistedFor = i;
    }
    for (const k of items) {
        var hoistedForOf = k;
    }
    while (flag) {
        var hoistedWhile = 1;
        break;
    }
    do {
        var hoistedDo = 1;
    } while (false);
    switch (topVar) {
        case 1:
            var hoistedCase = 1;
            break;
        default:
            var hoistedDefault = 2;
    }
    try {
        var hoistedTry = 1;
    } catch (err) {
        var ignoredCatch = 2;
    } finally {
        var hoistedFinally = 3;
    }
    outer: {
        var hoistedLabeled = 4;
        break outer;
    }
    const innerArrow = () => {
        var stoppedArrow = 5;
        return stoppedArrow;
    };
    function innerFn() {
        var stoppedFn = 6;
        return stoppedFn;
    }
    class InnerClass {
        method() {
            var stoppedClass = 7;
            return stoppedClass;
        }
    }
    return [topConst, topLet, topVar, innerArrow(), innerFn(), new InnerClass().method()];
}
"#;
const TSX_SOURCE: &str = r#"
function view(items: string[]) {
    var topVar = 1;
    const el = <div className="x"><span>{items.map((x) => { var stopped = x; return stopped; })}</span></div>;
    if (el) {
        var hoisted = 2;
        const ignored = 3;
    }
    return el;
}
"#;

fn exhaustive_locals<'a>(text: &'a str, body: Node<'_>, table: &ShapeTable) -> FxHashSet<&'a str> {
    let mut found = FxHashSet::default();
    let block_id = body.kind_id();
    walk_all(text, &mut body.walk(), table, block_id, false, &mut found);
    found
}

fn walk_all<'a>(
    text: &'a str,
    cursor: &mut TreeCursor<'_>,
    table: &ShapeTable,
    block_id: u16,
    nested: bool,
    found: &mut FxHashSet<&'a str>,
) {
    let node = cursor.node();
    if node.is_named() {
        let flags = table.flags(node.kind_id());
        if flags & KIND_LEXICAL != 0 && nested {
            return;
        }
        if flags & DECL_FLAGS != 0 {
            collect_decl(text, node, table, false, found);
        }
        if flags & (KIND_SCOPE_STOP | KIND_CATCH) != 0 {
            return;
        }
    }
    let child_nested = node.kind_id() == block_id && cursor.depth() > 0;
    if cursor.goto_first_child() {
        walk_all(text, cursor, table, block_id, child_nested, found);
        while cursor.goto_next_sibling() {
            walk_all(text, cursor, table, block_id, child_nested, found);
        }
        cursor.goto_parent();
    }
}

fn first_function_body(root: Node<'_>) -> Node<'_> {
    let mut cursor = root.walk();
    assert!(cursor.goto_first_child());
    loop {
        if let Some(body) = cursor.node().child_by_field_name("body") {
            return body;
        }
        assert!(cursor.goto_next_sibling());
    }
}

#[test]
fn pruned_locals_match_exhaustive_walk() {
    let js_source = TS_SOURCE.replace(": boolean", "").replace(": string[]", "");
    for (language, source) in [
        (Language::TypeScript, TS_SOURCE),
        (Language::JavaScript, js_source.as_str()),
        (Language::Tsx, TSX_SOURCE),
    ] {
        let tree = parse_tree(language, source.as_bytes()).expect("parse");
        let table = table_for(language);
        let body = first_function_body(tree.root_node());
        let expected = exhaustive_locals(source, body, table);
        let actual = collect_function_locals(source, body, table);
        assert_eq!(actual, expected, "mismatch for {language:?}");
        assert!(actual.contains("topVar"));
        assert!(!actual.contains("ignoredCatch"));
        assert!(!actual.contains("stoppedArrow"));
        assert!(!actual.contains("stoppedFn"));
        assert!(!actual.contains("stoppedClass"));
    }
}
