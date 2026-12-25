use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of};
use rules::{is_rust_app_setting, is_settings_file};
use shared::{ancestors, has_env_marker, sorted_lines};
use tree_sitter::Node;

pub const CHECK_ID: &str = rules::CHECK_ID;
pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Scattered Settings Reads",
    summary: "Flags application environment reads outside config/settings modules: Python os.environ/os.getenv and \
              proven env aliases; JS/TS process.env, destructuring, and forwarding; Rust std::env::var/var_os/vars/\
              vars_os and env::var/var_os. Tests, config/settings modules (and Rust services modules), Cargo build \
              scripts, benches/, examples/, subprocess/settings forwarding, and OS process variables are exempt.",
    languages: CheckLanguages::All,
    run: check_scattered_settings,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/orders/handler.rs",
    "pub fn read_key() -> Result<String, std::env::VarError> {\n    std::env::var(\"APP_API_KEY\")\n}\n",
));

const EXEMPT_MODULES: &[&str] = &["config", "settings", "services"];
mod branches;
mod python;
mod rules;
mod script;
mod shared;

fn has_rust_env_var(text: &str) -> bool {
    let bytes = text.as_bytes();
    memchr::memmem::find_iter(bytes, b"env").any(|pos| {
        let after_env = bytes[pos + 3..].trim_ascii_start();
        let Some(after_colons) = after_env.strip_prefix(b"::") else {
            return false;
        };
        after_colons.trim_ascii_start().starts_with(b"var")
    })
}

fn is_js_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$')
}

pub(crate) fn has_process_ident(text: &str) -> bool {
    let bytes = text.as_bytes();
    memchr::memmem::find_iter(bytes, b"process").any(|pos| {
        let before_ok = pos == 0 || !is_js_ident_byte(bytes[pos - 1]);
        let after_ok = bytes.get(pos + 7).is_none_or(|byte| !is_js_ident_byte(*byte));
        before_ok && after_ok
    })
}

fn mentions_environment(parsed: &ParsedFile) -> bool {
    let text = &parsed.text;
    match parsed.language {
        Language::Python => has_env_marker(text),
        Language::Rust => has_rust_env_var(text),
        language if language.is_script() => {
            has_env_marker(text) || has_process_ident(text) || text.contains("ProcessEnv") || text.contains("dotenv")
        }
        _ => true,
    }
}

fn is_exempt_path(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => rules::is_settings_file(parsed, false),
        Language::Rust => is_exempt_file(parsed),
        language if language.is_script() => rules::is_settings_file(parsed, true),
        _ => false,
    }
}

pub(crate) fn check_scattered_settings(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test || is_exempt_path(parsed) || !mentions_environment(parsed) {
        return Vec::new();
    }
    let lines = match parsed.language {
        Language::Python => python::python_read_lines(parsed),
        Language::Rust => rust_read_lines(parsed),
        language if language.is_script() => script::script_read_lines(parsed),
        _ => Vec::new(),
    };
    lines
        .into_iter()
        .map(|line| Finding::code(parsed.path.clone(), line, CHECK_ID, Severity::Warning, rules::MESSAGE))
        .collect()
}

#[cfg(test)]
mod rust_path_tests;
#[cfg(test)]
mod tests;

pub fn is_exempt_file(parsed: &ParsedFile) -> bool {
    if parsed.is_test || is_settings_file(parsed, false) {
        return true;
    }
    let path = parsed.pure_path();
    path.components().any(|part| {
        matches!(
            part.as_os_str().to_str(),
            Some("tests" | "services" | "benches" | "examples")
        )
    }) || path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == "build.rs")
        || path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| stem == "services")
}

fn in_exempt_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if crate::syntax::is_in_rust_test_scope(parsed, node) {
        return true;
    }
    if !parsed.text.contains("mod") {
        return false;
    }
    ancestors(node).any(|ancestor| {
        ancestor.kind() == "mod_item"
            && parsed
                .text_of(ancestor.child_by_field_name("name"))
                .is_some_and(|name| EXEMPT_MODULES.contains(&name))
    })
}

enum EnvRead {
    Keyed,
    All,
}

fn classify_env_callee(callee: &str) -> Option<EnvRead> {
    match callee.trim_start_matches("::") {
        "std::env::var" | "std::env::var_os" | "env::var" | "env::var_os" => Some(EnvRead::Keyed),
        "std::env::vars" | "std::env::vars_os" => Some(EnvRead::All),
        _ => None,
    }
}

fn env_read(parsed: &ParsedFile, call: Node<'_>) -> Option<EnvRead> {
    let function = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "scoped_identifier")?;
    let raw = parsed.node_text(function);
    if !raw.contains("var") {
        return None;
    }
    if let Some(read) = classify_env_callee(raw) {
        return Some(read);
    }
    if !raw.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return None;
    }
    let callee: String = raw.split_whitespace().collect();
    classify_env_callee(&callee)
}

fn string_key<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    let arguments = call.child_by_field_name("arguments")?;
    let first = arguments.named_child(0)?;
    if !matches!(first.kind(), "string_literal" | "raw_string_literal") || first.named_child_count() != 1 {
        return None;
    }
    let content = first.named_child(0)?;
    (content.kind() == "string_content").then(|| parsed.node_text(content))
}

pub fn rust_read_lines(parsed: &ParsedFile) -> Vec<usize> {
    if is_exempt_file(parsed) || !has_rust_env_var(&parsed.text) {
        return Vec::new();
    }
    let lines = parsed.nodes_of(&["call_expression"]).into_iter().filter_map(|call| {
        let is_app_read = match env_read(parsed, call)? {
            EnvRead::All => true,
            EnvRead::Keyed => string_key(parsed, call).is_some_and(is_rust_app_setting),
        };
        (is_app_read && !in_exempt_scope(parsed, call)).then(|| line_of(call))
    });
    sorted_lines(lines)
}
