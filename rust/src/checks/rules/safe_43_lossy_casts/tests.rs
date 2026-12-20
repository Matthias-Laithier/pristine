use super::CHECK;
use crate::checks::core::test_support::{finding_lines, run_rust_check};
use crate::reports::findings::Severity;

#[test]
fn safe43_flags_lossy_casts_and_gives_float_specific_advice() {
    let source = r#"fn decode_payload(val: &serde_json::Value, raw_len: i64, ptr_len: usize) -> u32 {
    let a = val.as_i64().unwrap_or(0) as u32;
    let b = val.as_u64().unwrap_or(0) as usize;
    let c = val.as_f64().unwrap_or(0.0) as i64;
    let n = val.as_i64().unwrap_or(0);
    let d = n as usize;
    let e = raw_len as u32;
    let f = ptr_len as u32;
    a + b as u32 + c as u32 + d as u32 + e + f
}
"#;
    let findings = run_rust_check(&CHECK, source);
    assert_eq!(finding_lines(&findings), [2, 3, 4, 6, 7, 8]);
    assert!(findings.iter().all(|f| f.severity == Severity::Warning));
    assert!(findings[2].message.contains("is_finite()"));
    assert!(!findings[2].message.contains("try_from"));
}

#[test]
fn safe43_respects_lexical_order_shadowing_closures_branches_and_cfg_test() {
    let source = r#"fn decode_lexical(val: &serde_json::Value, small: u32, wide_ptr: usize) -> u64 {
    let n: u16 = 1;
    let branch_only: u8 = 2;
    let ok_early = n as u32;
    let n = val.as_i64().unwrap_or(0);
    let shadowed = { let n: u16 = 4; n as u32 };
    let closure_shadow = |n: u16| n as u32;
    if small > 0 {
        let branch_only = val.as_i64().unwrap_or(0);
        let _ = branch_only;
    }
    let after_branch = branch_only as u32;
    #[cfg(test)]
    {
        let _ = val.as_i64().unwrap_or(0) as u32;
    }
    let safe_widen_a = small as usize;
    let safe_widen_b = wide_ptr as u64;
    let _ = (ok_early, n, shadowed, closure_shadow, after_branch, safe_widen_a, safe_widen_b);
    0
}
fn handle_internal(x: i64, max: MaxBytes) -> u32 {
    let _ = max;
    x as u32
}
"#;
    assert!(run_rust_check(&CHECK, source).is_empty());
}

#[test]
fn safe43_preserves_production_siblings_and_if_let_scope() {
    let source = r#"fn decode_count(n:i64, other:Option<u8>) {
    #[cfg(all(unix, test))]
    let _ = n as u32;
    #[cfg(any(test, feature = "client"))]
    let _ = n as u32;
    if let Some(n) = other {
        let _ = n as u32;
    } else {
        let _ = n as u32;
    }
}"#;
    assert_eq!(finding_lines(&run_rust_check(&CHECK, source)), [5, 9]);
}

#[test]
fn safe43_distinguishes_bindings_from_guard_references() {
    let source = r#"fn decode_chain(n: i64, a: Option<u8>, b: Option<u8>) -> u32 {
    if let Some(n) = a && let Some(_m) = b { return n as u32; }
    match a {
        Some(_) if n > 0 => n as u32,
        _ => 0,
    }
}"#;
    assert_eq!(finding_lines(&run_rust_check(&CHECK, source)), [4]);
    let shorthand = "fn decode_record(n: i64, data: Record) -> u32 { let Record { n } = data; n as u32 }";
    assert!(run_rust_check(&CHECK, shorthand).is_empty());
}
