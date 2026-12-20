use super::CHECK;
use crate::checks::core::test_support::{finding_lines, run_rust_check};

#[test]
fn str35_flags_private_trivial_passthrough_wrappers() {
    let source = r#"fn wrap_free(a: i32, b: &str) -> bool {
    real_check(a, b)
}
impl Service {
    fn wrap_self(&self, id: u64) -> bool {
        self.check_id(id)
    }
}
"#;
    assert_eq!(finding_lines(&run_rust_check(&CHECK, source)), [1, 5]);
}

#[test]
fn str35_exempts_public_delegation_semicolon_drop_and_generic_targets() {
    let source = r#"pub fn public_facade(a: i32) -> i32 { internal(a) }
fn with_default(a: i32) -> i32 { internal(a, true) }
fn drops_return(a: i32) { internal(a); }
#[inline]
fn attributed(a: i32) -> i32 { internal(a) }
impl Wrapper {
    fn get<T>(&self, key: &str) -> Option<T> { None }
    fn number(&self, key: &str) -> Option<f64> { self.get(key) }
    fn delegate_field(&self, a: i32) -> i32 { self.inner.compute(a) }
}
impl SomeTrait for Wrapper {
    fn trait_method(&self, a: i32) -> i32 { self.compute(a) }
}
"#;
    assert!(run_rust_check(&CHECK, source).is_empty());
}
