use super::CHECK;
use crate::checks::core::test_support::{finding_lines, run_rust_check};
use crate::reports::findings::Severity;

#[test]
fn str32_flags_stringly_typed_domain_state_matches() {
    let source = r#"fn handle(order_status: &str, mode: String) -> u8 {
    let a = match order_status {
        "pending" => 1,
        "active" => 2,
        "closed" => 3,
        _ => 0,
    };
    let b = match mode.as_str() {
        "fast" | "turbo" => 1,
        "safe" => 2,
        _ => 0,
    };
    a + b
}
"#;
    let findings = run_rust_check(&CHECK, source);
    assert_eq!(finding_lines(&findings), [2, 8]);
    assert!(findings.iter().all(|f| f.severity == Severity::Warning));
}

#[test]
fn str32_exempts_parse_boundaries_enum_conversions_and_tests() {
    let source = r#"impl From<&str> for Status {
    fn from(status: &str) -> Self {
        match status { "pending" => Self::Pending, "active" => Self::Active, "closed" => Self::Closed, _ => Self::Other }
    }
}
fn convert_status(status: &str) -> Option<Status> {
    match status { "pending" => Some(Status::Pending), "active" => Some(Status::Active), "closed" => Some(Status::Closed), _ => None }
}
fn parse_role(role: &str) -> Option<u8> {
    match role { "admin" => Some(1), "editor" => Some(2), "viewer" => Some(3), _ => None }
}
fn dispatch_node(kind: &str) -> u8 {
    match kind { "function_item" => 1, "struct_item" => 2, "enum_item" => 3, _ => 0 }
}
#[test]
fn test_states() {
    let status = "pending";
    let _ = match status { "pending" => 1, "active" => 2, "closed" => 3, _ => 0 };
}
"#;
    assert!(run_rust_check(&CHECK, source).is_empty());
}
