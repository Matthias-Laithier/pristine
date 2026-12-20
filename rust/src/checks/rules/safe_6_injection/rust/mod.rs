mod shell;

use std::sync::LazyLock;

use aho_corasick::{AhoCorasick, AhoCorasickBuilder};
use memchr::memmem;
use tree_sitter::Node;

use super::{CHECK_ID, has_identifier};
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, is_in_rust_test_scope, line_of};
pub(super) use shell::{SHELL_MESSAGE, shell_chain_line, skips_chained_call};

pub(super) const RUST_KINDS: &[&str] = &["call_expression"];
const SQL_KEYWORDS: &[&str] = &["SELECT", "INSERT", "UPDATE", "DELETE", "DROP", "WHERE", "FROM"];
pub(super) const SQL_MESSAGE: &str =
    "SQL built with format!() is passed to a query; use bound parameters instead of interpolating values";

static SQL_KEYWORD_PREFILTER: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| {
    AhoCorasickBuilder::new()
        .ascii_case_insensitive(true)
        .build(SQL_KEYWORDS)
        .ok()
});

static SQL_METHOD_AC: LazyLock<Option<AhoCorasick>> =
    LazyLock::new(|| AhoCorasick::new(["query", "execute", "query_as"]).ok());

struct RustInjectionVisitor {
    may_sql: bool,
    may_shell: bool,
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for RustInjectionVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, call: Node<'a>) {
        scan_call(parsed, call, self.may_sql, self.may_shell, &mut self.findings);
    }

    fn finish(mut self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        self.findings.sort_by_key(|finding| finding.line);
        out.extend(self.findings);
    }
}

pub(super) fn start_rust<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let bytes = parsed.bytes();
    let text = &parsed.text;
    let may_sql = memchr::memchr(b'!', bytes).is_some()
        && memchr::memchr(b'"', bytes).is_some()
        && memmem::find(bytes, b"format").is_some()
        && SQL_METHOD_AC.as_ref().is_none_or(|ac| ac.is_match(bytes))
        && has_identifier(text, "format")
        && ["query", "execute", "query_as"]
            .iter()
            .any(|method| has_identifier(text, method))
        && SQL_KEYWORD_PREFILTER.as_ref().is_some_and(|ac| ac.is_match(bytes));
    let may_shell = memmem::find(bytes, b"\"-c\"").is_some() && has_identifier(text, "Command");
    if !may_sql && !may_shell {
        return None;
    }
    Some(Box::new(RustInjectionVisitor {
        may_sql,
        may_shell,
        findings: Vec::new(),
    }))
}

fn finding(parsed: &ParsedFile, line: usize, message: &'static str) -> Finding {
    Finding::code(parsed.path.clone(), line, CHECK_ID, Severity::Error, message)
}

fn scan_call(parsed: &ParsedFile, call: Node<'_>, may_sql: bool, may_shell: bool, findings: &mut Vec<Finding>) {
    let sql = may_sql.then(|| sql_query_message(parsed, call)).flatten();
    let shell = may_shell
        .then(|| shell_chain_line(parsed, call).filter(|_| !skips_chained_call(call)))
        .flatten();
    if (sql.is_none() && shell.is_none()) || is_in_rust_test_scope(parsed, call) {
        return;
    }
    findings.extend(sql.map(|message| finding(parsed, line_of(call), message)));
    findings.extend(shell.map(|line| finding(parsed, line, SHELL_MESSAGE)));
}

pub(super) fn compact(parsed: &ParsedFile, node: Option<Node<'_>>) -> String {
    parsed.text_of(node).unwrap_or("").split_whitespace().collect()
}

fn unwrap_expression(mut node: Node<'_>) -> Node<'_> {
    while matches!(node.kind(), "reference_expression" | "parenthesized_expression") {
        let Some(inner) = (node.named_child_count() > 0).then(|| node.named_child(0)).flatten() else {
            break;
        };
        node = inner;
    }
    node
}

fn sql_format(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let node = unwrap_expression(node);
    if node.kind() != "macro_invocation" || parsed.text_of(node.child_by_field_name("macro")) != Some("format") {
        return false;
    }
    let mut cursor = node.walk();
    let tokens = node
        .named_children(&mut cursor)
        .find(|child| child.kind() == "token_tree");
    let literal = tokens.and_then(|tokens| {
        let mut inner = tokens.walk();
        tokens
            .named_children(&mut inner)
            .find(|child| matches!(child.kind(), "string_literal" | "raw_string_literal"))
    });
    let Some(literal) = literal else {
        return false;
    };
    let uppercase = parsed.node_text(literal).to_ascii_uppercase();
    uppercase
        .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        .any(|word| SQL_KEYWORDS.contains(&word))
}

fn is_sql_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    match function.kind() {
        "field_expression" => parsed
            .text_of(function.child_by_field_name("field"))
            .is_some_and(|method| matches!(method, "query" | "execute" | "query_as")),
        "scoped_identifier" => {
            let raw = parsed.node_text(function);
            (raw.ends_with("query") || raw.ends_with("query_as"))
                && matches!(
                    compact(parsed, Some(function)).trim_start_matches("::"),
                    "sqlx::query" | "sqlx::query_as"
                )
        }
        _ => false,
    }
}

pub(super) fn sql_query_message(parsed: &ParsedFile, call: Node<'_>) -> Option<&'static str> {
    if !is_sql_call(parsed, call) {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let mut cursor = arguments.walk();
    let interpolated = arguments
        .named_children(&mut cursor)
        .any(|argument| sql_format(parsed, argument));
    interpolated.then_some(SQL_MESSAGE)
}
