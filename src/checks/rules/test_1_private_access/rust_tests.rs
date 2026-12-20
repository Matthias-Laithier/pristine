use super::*;
use crate::checks::testing::suite_a::{lines, parse};

const RUST_SOURCE: &str = r#"#[test]
fn direct(obj: &Object) {
    assert_eq!(obj._internal, 1);
    obj._cache();
    let _foo = obj.public;
    helper();
    obj.helper();
}
fn production(obj: &Object) {
    assert_eq!(obj._state, 1);
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inline(obj: &Object) {
        assert_eq!(obj._state, 2);
        assert_eq!(obj.__private, 3);
        assert_eq!(obj._state._retries, 4);
    }
}
"#;

const RUST_EXEMPT: &str = r#"#[cfg(test)]
mod tests {
    use super::*;
    fn helper() {}
    #[test]
    fn legitimate(obj: &Object) {
        let _foo = 1;
        helper();
        obj.helper();
        assert_eq!(obj.public, 1);
        assert_eq!(obj._state_, 2);
        assert_eq!(obj._meta, 3);
        assert_eq!(mock_client._state, 4);
        assert_eq!(fake_client._cache, 5);
    }
}
fn production(obj: &Object) {
    assert_eq!(obj._state, 1);
}
"#;

const TRANSMUTE_SOURCE: &str = r#"use std::mem::transmute;
#[test]
fn inspect(value: Private) {
    let a = std::mem::transmute::<Private, Public>(value);
    let b = mem::transmute::<Private, Public>(value);
    let c = transmute::<Private, Public>(value);
    let d = other::transmute::<Private, Public>(value);
}
fn production(value: Private) {
    let e = std::mem::transmute::<Private, Public>(value);
}
"#;

fn rust(path: &str, source: &str) -> Vec<Finding> {
    check_private_access_in_tests(&parse(path, Language::Rust, source))
}

#[test]
fn reports_rust_private_fields_and_methods_only_in_tests() {
    let found = rust("src/lib.rs", RUST_SOURCE);
    assert_eq!(lines(&found), [3, 4, 17, 18, 19]);
    assert!(found.iter().all(|finding| finding.severity == Severity::Warning));
    assert_eq!(
        found[0].message,
        "test reaches into private attribute 'obj._internal'; assert on the public outcome instead: return values, persisted state, emitted events, or calls to fakes"
    );
    assert_eq!(found[4].message, MESSAGE.replace("{}", "obj._state"));
}

#[test]
fn rust_module_private_helpers_and_unused_bindings_are_exempt() {
    assert!(rust("src/lib.rs", RUST_EXEMPT).is_empty());
    let source = "fn helper(obj: &Object) { obj._state; }\n";
    assert_eq!(lines(&rust("tests/state.rs", source)), [1]);
    assert!(rust("src/state.rs", source).is_empty());
}

#[test]
fn rust_self_and_framework_private_members_are_exempt() {
    let source = r#"impl Object {
    #[test]
    fn own(&self) {
        assert_eq!(self._state, 1);
        assert_eq!(self._asdict(), 2);
    }
}
"#;
    assert!(rust("src/lib.rs", source).is_empty());
}

#[test]
fn reports_rust_transmute_only_in_test_contexts() {
    let found = rust("src/lib.rs", TRANSMUTE_SOURCE);
    assert_eq!(lines(&found), [4, 5, 6]);
    assert!(found.iter().all(|finding| finding.message.contains("transmute")));
    assert!(
        rust(
            "src/production.rs",
            "fn f(v: Private) { std::mem::transmute::<Private, Public>(v); }"
        )
        .is_empty()
    );
}

#[test]
fn rust_unqualified_transmute_requires_a_std_mem_import() {
    let source = r#"#[test]
fn local(v: Private) {
    transmute::<Private, Public>(v);
    mem::transmute::<Private, Public>(v);
    other::transmute::<Private, Public>(v);
}
"#;
    assert!(rust("src/lib.rs", source).is_empty());
}

#[test]
fn rust_macro_string_contents_are_not_private_accesses() {
    let source = r##"#[test]
fn strings() {
    assert_eq!("obj._state", "obj._cache");
    assert_eq!(r#"obj.__private"#, "value");
}
"##;
    assert!(rust("src/lib.rs", source).is_empty());
}

#[test]
fn rust_cfg_test_functions_are_in_scope() {
    let source = "#[cfg(test)]\nfn helper(obj: &Object) { assert_eq!(obj._state, 1); }\n";
    assert_eq!(lines(&rust("src/lib.rs", source)), [2]);
}
