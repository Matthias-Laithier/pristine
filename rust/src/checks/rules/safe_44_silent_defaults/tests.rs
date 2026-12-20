use super::CHECK;
use crate::checks::core::test_support::{finding_lines, run_rust_check};
use crate::reports::findings::Severity;

#[test]
fn safe44_flags_deserialization_and_io_silently_defaulted() {
    let source = r#"fn load(raw: &str, bytes: Vec<u8>) {
    let _ = fs::read_to_string("cfg.toml").unwrap_or_default();
    let _ = serde_json::from_str::<Config>(raw).ok().unwrap_or_default();
    let _ = raw.parse::<u32>().unwrap_or(0);
    let _ = String::from_utf8(bytes).unwrap_or_else(|_| String::new());
    let _ = match toml::from_str::<Config>(raw) {
        Ok(cfg) => cfg,
        Err(_) => Config::default(),
    };
}
"#;
    let findings = run_rust_check(&CHECK, source);
    assert_eq!(finding_lines(&findings), [2, 3, 4, 5, 6]);
    assert!(findings.iter().all(|f| f.severity == Severity::Warning));
}

#[test]
fn safe44_exempts_serialize_lossless_fallbacks_fail_closed_guards_and_recovery() {
    let source = r#"fn ok_patterns(map: &HashMap<String, String>, text: String, allow: bool) -> bool {
    let _ = map.get("k").cloned().unwrap_or_default();
    let _ = serde_json::to_vec(&text).unwrap_or_default();
    let _ = serde_json::from_str(&text).unwrap_or(Value::String(text));
    let _ = text.parse::<bool>().unwrap_or(false);
    let stopped = match lock.lock() { Ok(guard) => guard.stopped, Err(_) => true };
    let _ = fs::read_to_string("a").unwrap_or_else(|_| load_from_cache());
    let _ = match serde_json::from_str::<bool>("x") {
        Ok(v) => v,
        Err(_) if allow => true,
        Err(_) => false,
    };
    false
}
#[test]
fn test_defaults() {
    let _ = fs::read_to_string("cfg.toml").unwrap_or_default();
}
"#;
    assert!(run_rust_check(&CHECK, source).is_empty());
}
