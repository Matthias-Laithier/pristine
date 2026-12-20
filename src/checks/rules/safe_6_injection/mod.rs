pub mod python;
pub mod rust;
pub mod script;

#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use regex::Regex;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

pub const CHECK_ID: &str = "SAFE-6";
const REQUEST_ATTRIBUTES: &[&str] = &["GET", "POST", "META", "FILES", "COOKIES", "REQUEST"];

static CONSTANT_NAME: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^_*[A-Z][A-Z0-9_]*$").ok());

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Injection Patterns",
        summary: "Injection-prone construction: Python SQL built by formatting or concatenation, shell commands, eval, \
                  pickle, and unsafe yaml.load; JS/TS/JSX/TSX non-literal markup, child_process exec of built strings, \
                  Prisma raw unsafe queries, and eval; Rust SQL format!() queries and shell -c chains with dynamic arguments.",
        languages: CheckLanguages::All,
        run: check_injection,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/queries.rs",
    "async fn find(pool: &PgPool, user: &str) {\n    let _ = sqlx::query(&format!(\"SELECT * FROM users WHERE name = '{}'\", user)).execute(pool).await;\n}\n",
));

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Python => python::PYTHON_KINDS,
        Language::Rust => rust::RUST_KINDS,
        lang if lang.is_script() => script::SCRIPT_KINDS,
        _ => &[],
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    match parsed.language {
        Language::Python => python::start_python(parsed),
        Language::Rust => rust::start_rust(parsed),
        lang if lang.is_script() => script::start_script(parsed),
        _ => None,
    }
}

fn has_identifier(text: &str, name: &str) -> bool {
    let bytes = text.as_bytes();
    let identifier = |byte: u8| byte == b'_' || byte == b'$' || byte.is_ascii_alphanumeric() || byte >= 0x80;
    text.match_indices(name).any(|(index, _)| {
        let end = index + name.len();
        (index == 0 || !identifier(bytes[index - 1])) && (end == bytes.len() || !identifier(bytes[end]))
    })
}

fn is_constant_reference(text: &str) -> bool {
    let tail = text.rsplit('.').next().unwrap_or("");
    if !CONSTANT_NAME.as_ref().is_some_and(|regex| regex.is_match(tail)) || REQUEST_ATTRIBUTES.contains(&tail) {
        return false;
    }
    !text.contains('.') || text.chars().next().is_some_and(char::is_uppercase)
}

fn check_injection(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
