use super::check_interpolated_logs;
use crate::checks::boundaries::data_flow::common::test_support::{finding_lines, parse_language as parse};
use crate::reports::findings::Severity;
use crate::syntax::{Language, ParsedFile};

fn lines(parsed: &ParsedFile) -> Vec<usize> {
    finding_lines(parsed, check_interpolated_logs)
}

#[test]
fn flags_rust_preformatted_log_arguments() {
    let source = r#"use log::{info, warn, trace};
use tracing::debug;
fn report(id: u64) {
    tracing::info!(format!("user {id}"));
    log::warn!("{}", format!("user {}", id));
    log::error!("{}", &format!("user {}", id));
    info!(format!("user {id}"));
    warn!("{}", format!("user {}", id));
    debug!(format!("user {id}"));
    trace!("{}", format!("user {}", id));
    tracing::trace!("{}", format!("user {}", id));
    log::debug!("{}", format!("user {}", id));
    other::info!(format!("user {id}"));
}
"#;
    let parsed = parse("src/logs.rs", source, Language::Rust);
    let findings = check_interpolated_logs(&parsed);
    let found: Vec<usize> = findings.iter().map(|finding| finding.line).collect();
    assert_eq!(found, vec![4, 5, 6, 7, 8, 9, 10, 11, 12]);
    assert!(findings.iter().all(|finding| finding.severity == Severity::Warning));
    assert!(findings[0].message.contains("built with a format! macro"));
}

#[test]
fn allows_rust_constant_messages_and_structured_fields() {
    let source = r#"fn report(user: u64, count: usize) {
    tracing::info!(user_id = %user, "loaded user");
    tracing::info!(user = format!("{}", user), "loaded user");
    tracing::info!(user_id = %user, "loaded {}", count);
    log::info!("loaded {}", count);
    log::info!("loaded user");
    log::info!("a" + "b");
    eprintln!("{}", format!("user {}", user));
    println!("{}", format!("user {}", user));
    format!("user {}", user);
}
"#;
    assert!(lines(&parse("src/logs.rs", source, Language::Rust)).is_empty());
}

#[test]
fn flags_rust_dynamic_string_concatenation() {
    let source = r#"fn report(user: u64, count: usize) {
    log::warn!("loaded " + count);
    log::error!("{}", "loaded " + count);
    log::debug!(count + " items");
    tracing::info!(user_id = %user, "loaded " + count);
}
"#;
    assert_eq!(lines(&parse("src/logs.rs", source, Language::Rust)), vec![2, 3, 4, 5]);
}

#[test]
fn ignores_rust_non_log_macros_and_unimported_bare_macros() {
    let source = r#"use other::info;
fn report(id: u64) {
    info!(format!("user {id}"));
    eprintln!("{}", format!("user {}", id));
    println!("{}", format!("user {}", id));
    format!("user {id}");
    log::info!("{}", other::format!("user {}", id));
    other::log::info!(format!("user {id}"));
}"
"#;
    assert!(lines(&parse("src/logs.rs", source, Language::Rust)).is_empty());
}

#[test]
fn skips_rust_test_files_and_test_scopes() {
    let source = r#"#[cfg(test)]
mod tests {
    fn helper() { log::info!(format!("{}", id)); }
}
#[test]
fn test_log() { tracing::info!(format!("{}", id)); }
mod tests {
    fn helper() { log::warn!(format!("{}", id)); }
}
fn production() {
    log::error!(format!("{}", id));
}
"#;
    assert_eq!(lines(&parse("src/logs.rs", source, Language::Rust)), vec![11]);
    let external = parse(
        "tests/logs.rs",
        "fn helper() { log::info!(format!(\"{}\", id)); }",
        Language::Rust,
    );
    assert!(lines(&external).is_empty());
}
