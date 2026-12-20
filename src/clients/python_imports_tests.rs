use super::*;
use crate::clients::test_support::python as parse;

fn targets(text: &str) -> Vec<String> {
    python_import_targets(&parse("a.py", text), None)
        .into_iter()
        .map(|(target, _)| target)
        .collect()
}

#[test]
fn plain_imports_require_an_attribute_call() {
    let found = targets("import httpx\nhttpx.get('/x')\n");
    assert_eq!(found, vec!["httpx.get"]);
    assert!(targets("import httpx\nvalue = 1\n").is_empty());
    let dotted = targets("import urllib.request\nurllib.request.urlopen('/x')\n");
    assert!(dotted.contains(&"urllib.request.urlopen".to_string()));
}

#[test]
fn from_imports_require_the_bound_name_to_be_called() {
    let found = targets("from httpx import AsyncClient\nclient = AsyncClient()\n");
    assert_eq!(found, vec!["httpx.AsyncClient"]);
    assert!(targets("from httpx import AsyncClient\nvalue = AsyncClient\n").is_empty());
}

#[test]
fn type_checking_only_imports_are_ignored() {
    assert!(targets("from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    import httpx\n").is_empty());
    assert!(targets("import typing\nif typing.TYPE_CHECKING:\n    import httpx\n").is_empty());
}

#[test]
fn raise_statements_do_not_count_as_calls() {
    assert!(targets("import httpx\nraise httpx.HTTPError('x')\n").is_empty());
}

#[test]
fn package_filter_limits_statements_by_head() {
    let parsed = parse(
        "a.py",
        "import httpx\nhttpx.get('/x')\nimport requests\nrequests.get('/y')\n",
    );
    let packages: FxHashSet<String> = ["httpx".to_string()].into_iter().collect();
    let found = python_import_targets(&parsed, Some(&packages));
    assert_eq!(found, vec![("httpx.get".to_string(), 1)]);
}

#[test]
fn imported_locals_and_qualified_helpers() {
    let parsed = parse("a.py", "from pkg import first as renamed\n");
    let statement = parsed.nodes_of(&[FROM_IMPORT_KIND])[0];
    assert_eq!(imported_locals(&parsed, statement), vec!["renamed"]);
    assert_eq!(qualified("pkg", ""), "pkg");
    assert_eq!(qualified("pkg", "first"), "pkg.first");
}
