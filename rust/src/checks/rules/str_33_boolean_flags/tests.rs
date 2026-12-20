use super::CHECK;
use crate::checks::core::test_support::{finding_lines, run_rust_check};
use crate::reports::findings::Severity;

#[test]
fn str33_flags_excessive_bool_params_and_positional_bool_calls() {
    let source = r#"fn sync(path: &str, dry_run: bool, force: bool, verbose: bool) {}
fn overly_flagged(a: bool, b: bool, c: bool, d: bool) {}
fn caller() {
    sync("a", true, false, true);
    run_job("x", true, false);
}
"#;
    let findings = run_rust_check(&CHECK, source);
    assert_eq!(finding_lines(&findings), [1, 2, 4, 5]);
    assert_eq!(findings[0].severity, Severity::Warning);
    assert_eq!(findings[1].severity, Severity::Error);
    assert_eq!(findings[2].severity, Severity::Warning);
    assert_eq!(findings[3].severity, Severity::Warning);
}

#[test]
fn str33_exempts_abi_constrained_fns_trait_impls_and_cas() {
    let source = r#"fn two_flags(a: bool, b: bool) {}
impl ExternalTrait for Worker {
    fn run(&self, a: bool, b: bool, c: bool) {}
}
#[pyfunction]
fn py_admit(a: bool, b: bool, c: bool, d: bool) {}
#[wasm_bindgen]
pub fn wasm_fn(a: bool, b: bool, c: bool) {}
#[no_mangle]
pub extern "C" fn c_abi(a: bool, b: bool, c: bool, d: bool) {}
#[export_name = "c_entry"]
pub fn exported_c(a: bool, b: bool, c: bool) {}
#[unsafe(no_mangle)]
pub fn rust2024_no_mangle(a: bool, b: bool, c: bool) {}
#[unsafe(export_name = "rust2024_entry")]
pub fn rust2024_export(a: bool, b: bool, c: bool) {}
#[napi]
pub fn napi_fn(a: bool, b: bool, c: bool) {}
extern "C" {
    fn foreign_call(a: bool, b: bool, c: bool, d: bool);
}
fn ok_calls(flag: &AtomicBool) {
    two_flags(true, is_ready());
    let _ = Flags(true, false);
    let _ = flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire);
}
"#;
    assert!(run_rust_check(&CHECK, source).is_empty());
}
