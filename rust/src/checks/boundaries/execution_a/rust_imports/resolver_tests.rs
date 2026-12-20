use super::super::super::common::parse;
use super::super::{in_test_scope, resolve_call};
use super::RustResolver;
use crate::syntax::Language;

const SCOPE_FIXTURE_EXPECTED: &[(Option<&str>, bool)] = &[
    (Some("std::fs::read"), false),
    (Some("std::mem::drop"), false),
    (Some("tokio::fs::read"), false),
    (None, false),
    (Some("read"), false),
    (Some("discard"), false),
    (Some("read"), true),
];

#[test]
fn rust_resolver_matches_direct_helpers_across_scopes() {
    let source = concat!(
        "use std::fs::read;\nuse std::mem::drop as discard;\n",
        "fn top() { read(\"a\"); discard(1); { use tokio::fs::read; read(\"b\"); } let read = |_: &str| {}; read(\"c\"); }\n",
        "mod isolated { fn inner() { read(\"d\"); discard(2); } }\n",
        "mod tests { fn in_tests() { read(\"e\"); } }\n",
    );
    let parsed = parse("src/lib.rs", Language::Rust, source);
    let resolver = RustResolver::new(&parsed);
    let calls = parsed.nodes_of(&["call_expression"]);
    let expected: Vec<_> = SCOPE_FIXTURE_EXPECTED
        .iter()
        .map(|&(name, in_test)| (name.map(str::to_string), in_test))
        .collect();
    let via_resolver: Vec<_> = calls
        .iter()
        .map(|&c| {
            (
                resolver.match_call(c, |r| Some(r.to_string())),
                resolver.in_test_scope(c),
            )
        })
        .collect();
    let via_direct: Vec<_> = calls
        .iter()
        .map(|&c| (resolve_call(&parsed, c), in_test_scope(&parsed, c)))
        .collect();
    assert_eq!(via_resolver, expected);
    assert_eq!(via_direct, expected);
}

#[test]
fn rust_resolver_reuses_shared_per_file_semantics() {
    let source = "use std::fs::read;\nmod tests { fn t() { read(\"a\"); } }\nfn f() { read(\"b\"); }\n";
    let parsed = parse("src/lib.rs", Language::Rust, source);
    let first = RustResolver::new(&parsed);
    let second = RustResolver::new(&parsed);
    assert!(std::ptr::eq(first.semantics(), second.semantics()));
    let check = || {
        let resolver = RustResolver::new(&parsed);
        assert!(std::ptr::eq(first.semantics(), resolver.semantics()));
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(check);
        }
    });
}
