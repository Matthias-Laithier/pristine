use std::collections::{HashMap, HashSet};

use regex::Regex;

use super::*;
use crate::syntax::calls::{calls_of, has_unknown_argument};
use crate::syntax::match_groups::{group_text, group_text_at};
use crate::syntax::python_calls::{
    EXTERNAL_CALLS, IMPORT_KINDS, KEYWORD_TIMEOUT, external_call, has_bound, import_bindings, import_bindings_in,
    imported_names, imported_names_in, keyword_values, local_name, positional_arguments, qualified_callee,
};
use crate::syntax::{children_by_field, named_children};

const SUBTREE_IMPORTS: &str = concat!(
    "import os as outside\n",
    "def load():\n",
    "    import requests as net\n",
    "    from subprocess import run as launch\n",
    "    import json as collision\n",
    "    import socket as collision\n",
    "    if enabled:\n",
    "        import pathlib as nested\n",
    "    import urllib.request\n",
    "import pathlib as outside\n",
);

fn expected_subtree_bindings() -> HashMap<String, String> {
    HashMap::from([
        ("net".to_string(), "requests".to_string()),
        ("launch".to_string(), "subprocess.run".to_string()),
        ("collision".to_string(), "socket".to_string()),
        ("nested".to_string(), "pathlib".to_string()),
        ("urllib".to_string(), "urllib".to_string()),
    ])
}

#[test]
fn call_helpers_compact_callees_and_detect_unknown_arguments() {
    let parsed = parse(Language::JavaScript, "foo . bar(1, ...rest);\n");
    let calls = calls_of(&parsed, "call_expression");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1, "foo.bar");
    assert_eq!(parsed.call_name(calls[0].0), "foo.bar");
    assert!(has_unknown_argument(&calls[0].2));
    assert!(crate::syntax::calls::UNKNOWN_ARGUMENT_KINDS.contains(&calls[0].2[1].kind()));
}

#[test]
fn regex_group_helpers_return_only_participating_strings() {
    let regex = Regex::new(r"(?P<word>foo)(bar)?").expect("valid regex");
    let captures = regex.captures("foo").expect("fixture matches");
    assert_eq!(group_text(&captures, "word"), Some("foo"));
    assert_eq!(group_text(&captures, "missing"), None);
    assert_eq!(group_text_at(&captures, 1), Some("foo"));
    assert_eq!(group_text_at(&captures, 2), None);
    assert_eq!(group_text_at(&captures, 20), None);
}

#[test]
fn import_bindings_limit_subtrees_and_resolve_aliases() {
    let parsed = parse(Language::Python, SUBTREE_IMPORTS);
    let function = first(&named_children(parsed.root()), "function_definition");
    let bindings = import_bindings_in(&parsed.text, function);
    assert_eq!(bindings, expected_subtree_bindings());
    assert_eq!(qualified_callee("net.get", &bindings).as_deref(), Some("requests.get"));
    assert_eq!(qualified_callee("launch", &bindings).as_deref(), Some("subprocess.run"));
    assert_eq!(qualified_callee("net.get()", &bindings), None);
    assert!(!imported_names_in(&parsed.text, function).contains("outside"));
}

#[test]
fn imported_names_and_qualified_callees_cover_dotted_forms() {
    let parsed = parse(
        Language::Python,
        "import urllib.request\nimport requests as net\nfrom subprocess import run\n",
    );
    let names = imported_names(&parsed);
    let expected: HashSet<_> = ["urllib", "net", "run"].into_iter().map(str::to_string).collect();
    assert_eq!(names, expected);
    let bindings = import_bindings(&parsed);
    assert_eq!(
        qualified_callee("net.Session().get", &bindings).as_deref(),
        Some("requests.Session().get")
    );
    assert_eq!(
        qualified_callee("urllib.request.urlopen", &bindings).as_deref(),
        Some("urllib.request.urlopen")
    );
    let import = parsed.nodes_of(IMPORT_KINDS)[0];
    let name = children_by_field(import, "name")[0];
    assert_eq!(local_name(&parsed.text, name), "urllib");

    let unicode = parse(Language::Python, "from asyncio import create_task as task_é\n");
    let unicode_bindings = import_bindings(&unicode);
    assert_eq!(
        qualified_callee("task_é", &unicode_bindings).as_deref(),
        Some("asyncio.create_task")
    );
}

#[test]
fn keyword_arguments_and_bounded_calls_handle_none_positions_and_splats() {
    let parsed = parse(
        Language::Python,
        "client(1, 2, timeout=None, other=value)\nclient(*args)\n",
    );
    let calls = calls_of(&parsed, "call");
    let arguments = &calls[0].2;
    let keywords = keyword_values(&parsed.text, arguments);
    assert_eq!(keywords.len(), 2);
    assert_eq!(parsed.node_text(keywords["timeout"]), "None");
    assert_eq!(positional_arguments(arguments).len(), 2);
    assert!(!has_bound(&parsed.text, arguments, &KEYWORD_TIMEOUT));

    let positioned = external_call("socket.create_connection").expect("known external call");
    assert!(!has_bound(&parsed.text, arguments, &positioned));
    let enough = parse(Language::Python, "connect(address, 3)\n");
    let enough_arguments = &calls_of(&enough, "call")[0].2;
    assert!(has_bound(&enough.text, enough_arguments, &positioned));
    assert!(has_bound(&parsed.text, &calls[1].2, &KEYWORD_TIMEOUT));
    assert_eq!(EXTERNAL_CALLS.len(), 24);
    assert_eq!(external_call("requests.get"), Some(KEYWORD_TIMEOUT));
    assert_eq!(external_call("unknown"), None);
}

#[test]
fn resolve_merged_refs_preserves_preorder_for_two_and_many_slices() {
    let source = concat!(
        "def alpha(x):\n",
        "    return helper(x)\n",
        "class Beta:\n",
        "    value = 1\n",
        "def gamma():\n",
        "    return alpha(2)\n",
    );
    let parsed = parse(Language::Python, source);
    let walk_for = |kinds: &[&str]| -> Vec<usize> {
        parsed
            .all_named_nodes()
            .into_iter()
            .filter(|node| kinds.contains(&node.kind()))
            .map(|node| node.id())
            .collect()
    };
    let actual_for =
        |kinds: &[&str]| -> Vec<usize> { parsed.nodes_of(kinds).into_iter().map(|node| node.id()).collect() };

    for kinds in [
        &["missing_kind", "missing_other"][..],
        &["missing_kind", "return_statement"][..],
        &["call", "class_definition"][..],
        &["function_definition", "return_statement"][..],
        &["call", "function_definition", "class_definition", "return_statement"][..],
    ] {
        assert_eq!(actual_for(kinds), walk_for(kinds));
    }
}
