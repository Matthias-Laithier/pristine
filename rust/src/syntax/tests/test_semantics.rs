use super::parse;
use crate::syntax::rust_semantics::RustFileSemantics;
use crate::syntax::script_semantics::ScriptTestSemantics;
use crate::syntax::{Language, ParsedFile};

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn python_semantic_caches_are_lazy_and_reused() {
    assert_send_sync::<ParsedFile>();
    assert_send_sync::<RustFileSemantics>();
    assert_send_sync::<ScriptTestSemantics>();

    let py = parse(Language::Python, "import os\ndef f(alpha, beta): return alpha\n");
    assert!(py.import_bindings.get().is_none());
    assert!(py.imported_names.get().is_none());
    assert!(py.python_parameter_names.get().is_none());

    let bindings = py.import_bindings_ref();
    let names = py.imported_names_ref();
    let params = py.all_parameter_names_ref();
    assert!(std::ptr::eq(bindings, py.import_bindings_ref()));
    assert!(std::ptr::eq(names, py.imported_names_ref()));
    assert!(std::ptr::eq(params, py.all_parameter_names_ref()));
    assert_eq!(params, &["alpha", "beta"]);
}

#[test]
fn script_test_semantics_is_lazy_send_sync_and_reused() {
    let ts = parse(
        Language::TypeScript,
        "import { test as check } from \"vitest\";\ncheck(\"ok\", () => { Math.random(); });\n",
    );
    assert!(ts.script_test_semantics.get().is_none());
    let script = ts.script_test_semantics();
    assert!(std::ptr::eq(script, ts.script_test_semantics()));
    let check = || {
        assert!(std::ptr::eq(script, ts.script_test_semantics()));
        assert!(ts.script_test_semantics().imports().contains_key("check"));
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(check);
        }
    });
}

#[test]
fn script_test_semantics_caches_only_queried_ancestor_scopes() {
    let source = concat!(
        "function unusedA() { const x = 1; { const y = 2; } }\n",
        "function unusedB() { const z = 3; }\n",
        "test(\"top\", () => {});\n",
    );
    let ts = parse(Language::TypeScript, source);
    let semantics = ts.script_test_semantics();
    assert_eq!(semantics.cached_scope_count(), 0);
    let call = ts.nodes_of(&["call_expression"])[0];
    assert_eq!(semantics.qualified(&ts, call), "test");
    assert_eq!(semantics.cached_scope_count(), 1);
}
