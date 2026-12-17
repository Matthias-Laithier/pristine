//! SAFE-27: sensitive values (full env maps or secret-named values) logged.

use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of, named_children};

pub const CHECK_ID: &str = "SAFE-27";

const PYTHON_LOG_RECEIVERS: &[&str] = &["logger", "log", "logging"];
const PYTHON_LOG_METHODS: &[&str] = &[
    "debug",
    "info",
    "warning",
    "warn",
    "error",
    "exception",
    "critical",
    "log",
];
const SCRIPT_LOG_RECEIVERS: &[&str] = &["console", "logger", "log"];
const SCRIPT_LOG_METHODS: &[&str] = &["log", "info", "warn", "error", "debug"];
const LOG_FIX: &str = "redact or omit credentials and environment maps before logging";

pub const BASE_SECRET_WORDS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "api_key",
    "access_token",
    "refresh_token",
    "auth_token",
    "id_token",
    "private_key",
    "client_secret",
    "bearer_token",
    "signing_secret",
    "webhook_secret",
    "authorization",
];
const SAFE_SNAKE_PREFIXES: &[&str] = &["has_", "is_", "redact_", "mask_", "sanitize_", "scrub_", "hash_"];
const SAFE_CAMEL_PREFIXES: &[&str] = &["has", "is", "redact", "mask", "sanitize", "scrub", "hash"];
const SAFE_WRAPPERS: &[&str] = &["len", "bool", "type", "Boolean"];
const SAFE_METADATA_ATTRS: &[&str] = &["name", "id", "arn", "key_id", "keyId", "length"];
const DEFERRED_KINDS: &[&str] = &[
    "lambda",
    "arrow_function",
    "function_expression",
    "function_declaration",
    "function_definition",
];
const SAFE_COMPARISON_OPS: &[&str] = &["in", "not in", "is", "is not"];
const ENV_DUMP_METHODS: &[&str] = &["copy", "items", "values", "toString", "valueOf"];

static SECRET_HINT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)password|passwd|secret|authorization|(?:api|private)_?key|(?:access|refresh|auth|id|bearer)_?token",
    )
    .expect("valid secret hint regex")
});

static SECRET_WORDS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    BASE_SECRET_WORDS
        .iter()
        .flat_map(|word| [*word, Box::leak(word.replace('_', "").into_boxed_str()) as &'static str])
        .collect()
});

static CAMEL_SECRET_SUFFIXES: LazyLock<Vec<String>> = LazyLock::new(|| {
    BASE_SECRET_WORDS
        .iter()
        .map(|word| {
            word.split('_')
                .map(|part| {
                    let mut chars = part.chars();
                    match chars.next() {
                        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                        None => String::new(),
                    }
                })
                .collect::<String>()
        })
        .collect()
});

fn is_secret_identifier(name: &str) -> bool {
    if name.is_empty() || has_safe_prefix(name) {
        return false;
    }
    let lowered = name.to_lowercase();
    if SECRET_WORDS.iter().any(|word| lowered == *word) {
        return true;
    }
    if SECRET_WORDS
        .iter()
        .any(|word| lowered.len() > word.len() && lowered.ends_with(&format!("_{word}")))
    {
        return true;
    }
    CAMEL_SECRET_SUFFIXES
        .iter()
        .any(|suffix| name.ends_with(suffix.as_str()))
}

fn has_safe_prefix(name: &str) -> bool {
    let lowered = name.to_lowercase();
    if SAFE_SNAKE_PREFIXES.iter().any(|prefix| lowered.starts_with(prefix)) {
        return true;
    }
    SAFE_CAMEL_PREFIXES.iter().any(|prefix| {
        name.len() > prefix.len() && name.starts_with(prefix) && name.as_bytes()[prefix.len()].is_ascii_uppercase()
    })
}

fn fast_callee(parsed: &ParsedFile, call: Node<'_>) -> String {
    let text = parsed.text_of(call.child_by_field_name("function")).unwrap_or("");
    text.split_whitespace().collect()
}

fn is_safe_expr(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let kind = node.kind();
    if DEFERRED_KINDS.contains(&kind) {
        return true;
    }
    if kind == "call" || kind == "call_expression" {
        let tail = fast_callee(parsed, node).rsplit('.').next().unwrap_or("").to_string();
        return SAFE_WRAPPERS.contains(&tail.as_str()) || has_safe_prefix(&tail);
    }
    if kind == "unary_expression" {
        return node.child_count() > 0 && node.child(0).is_some_and(|child| parsed.node_text(child) == "typeof");
    }
    if kind == "comparison_operator" {
        return (0..node.child_count()).any(|index| {
            node.child(index)
                .is_some_and(|child| !child.is_named() && SAFE_COMPARISON_OPS.contains(&child.kind()))
        });
    }
    if kind == "attribute" || kind == "member_expression" {
        let field = if kind == "attribute" { "attribute" } else { "property" };
        return parsed
            .text_of(node.child_by_field_name(field))
            .is_some_and(|name| SAFE_METADATA_ATTRS.contains(&name));
    }
    false
}

fn string_literal(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node.filter(|node| node.kind() == "string")?;
    if named_children(node).iter().any(|child| child.kind() == "interpolation") {
        return None;
    }
    Some(parsed.node_text(node).trim_matches(['"', '\'']).to_string())
}

fn iter_arg_values<'a>(parsed: &ParsedFile, arguments: Node<'a>) -> Vec<Node<'a>> {
    let mut pending: Vec<Node<'a>> = named_children(arguments);
    pending.reverse();
    let mut values = Vec::new();
    while let Some(current) = pending.pop() {
        if is_safe_expr(parsed, current) {
            continue;
        }
        if matches!(current.kind(), "keyword_argument" | "pair") {
            if let Some(value) = current.child_by_field_name("value") {
                pending.push(value);
            }
            continue;
        }
        values.push(current);
        let mut children = named_children(current);
        children.reverse();
        pending.extend(children);
    }
    values
}

fn is_env_dump(
    parsed: &ParsedFile,
    node: Node<'_>,
    env_name: &str,
    member_kind: &str,
    subscript_kind: &str,
    field_name: &str,
) -> bool {
    if parsed.text_of(Some(node)) != Some(env_name) {
        return false;
    }
    let Some(parent) = node.parent() else {
        return true;
    };
    if parent.kind() != member_kind && parent.kind() != subscript_kind {
        return true;
    }
    parent.kind() == member_kind
        && parsed
            .text_of(parent.child_by_field_name(field_name))
            .is_some_and(|name| ENV_DUMP_METHODS.contains(&name))
}

fn env_key_secret(parsed: &ParsedFile, node: Node<'_>, key_node: Option<Node<'_>>) -> Option<String> {
    let key = string_literal(parsed, key_node)?;
    is_secret_identifier(&key).then(|| parsed.text_of(Some(node)).unwrap_or(&key).to_string())
}

fn python_env_secret(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if node.kind() == "subscript" && parsed.text_of(node.child_by_field_name("value")) == Some("os.environ") {
        return env_key_secret(parsed, node, node.child_by_field_name("subscript"));
    }
    if node.kind() == "call" {
        let callee = fast_callee(parsed, node);
        if callee == "os.environ.get" || callee == "os.getenv" {
            let arguments = node.child_by_field_name("arguments")?;
            let first = named_children(arguments).into_iter().next();
            return env_key_secret(parsed, node, first);
        }
    }
    None
}

fn python_node_secret(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if let Some(found) = python_env_secret(parsed, node) {
        return Some(found);
    }
    if node.kind() == "attribute" {
        if is_env_dump(parsed, node, "os.environ", "attribute", "subscript", "attribute") {
            return Some("os.environ".to_string());
        }
        let attribute = parsed.text_of(node.child_by_field_name("attribute")).unwrap_or("");
        return if is_secret_identifier(attribute) {
            Some(parsed.text_of(Some(node)).unwrap_or(attribute).to_string())
        } else {
            None
        };
    }
    if node.kind() == "identifier" {
        let parent = node.parent();
        let is_attribute = parent.is_some_and(|parent| {
            parent.kind() == "attribute" && parent.child_by_field_name("attribute") == Some(node)
        });
        let name = if is_attribute {
            ""
        } else {
            parsed.text_of(Some(node)).unwrap_or("")
        };
        return is_secret_identifier(name).then(|| name.to_string());
    }
    None
}

fn script_node_secret(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if node.kind() == "subscript_expression"
        && parsed.text_of(node.child_by_field_name("object")) == Some("process.env")
    {
        return env_key_secret(parsed, node, node.child_by_field_name("index"));
    }
    let kind = node.kind();
    if kind == "member_expression" {
        if is_env_dump(
            parsed,
            node,
            "process.env",
            "member_expression",
            "subscript_expression",
            "property",
        ) {
            return Some("process.env".to_string());
        }
        let property = parsed.text_of(node.child_by_field_name("property")).unwrap_or("");
        return if is_secret_identifier(property) {
            Some(parsed.text_of(Some(node)).unwrap_or(property).to_string())
        } else {
            None
        };
    }
    if kind == "shorthand_property_identifier" {
        let name = parsed.text_of(Some(node)).unwrap_or("");
        return is_secret_identifier(name).then(|| name.to_string());
    }
    if kind == "identifier" {
        let parent = node.parent();
        let is_property = parent.is_some_and(|parent| {
            parent.kind() == "member_expression" && parent.child_by_field_name("property") == Some(node)
        });
        let name = if is_property {
            ""
        } else {
            parsed.text_of(Some(node)).unwrap_or("")
        };
        return is_secret_identifier(name).then(|| name.to_string());
    }
    None
}

fn is_python_log_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    if function.kind() == "identifier" {
        return parsed.text_of(Some(function)) == Some("print");
    }
    if function.kind() != "attribute" || !parsed.text_of(Some(function)).unwrap_or("").contains("log") {
        return false;
    }
    if !parsed
        .text_of(function.child_by_field_name("attribute"))
        .is_some_and(|method| PYTHON_LOG_METHODS.contains(&method))
    {
        return false;
    }
    let receiver = parsed.text_of(function.child_by_field_name("object")).unwrap_or("");
    PYTHON_LOG_RECEIVERS.contains(&receiver.rsplit('.').next().unwrap_or("").trim())
}

fn is_script_log_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = call
        .child_by_field_name("function")
        .filter(|fun| fun.kind() == "member_expression")
    else {
        return false;
    };
    let raw = parsed.text_of(Some(function)).unwrap_or("");
    if !raw.contains("console") && !raw.contains("log") {
        return false;
    }
    if !parsed
        .text_of(function.child_by_field_name("property"))
        .is_some_and(|method| SCRIPT_LOG_METHODS.contains(&method))
    {
        return false;
    }
    let receiver = parsed.text_of(function.child_by_field_name("object")).unwrap_or("");
    SCRIPT_LOG_RECEIVERS.contains(&receiver.rsplit('.').next().unwrap_or("").trim())
}

fn may_have_log_call(parsed: &ParsedFile) -> bool {
    if parsed.is_test {
        return false;
    }
    let text = &parsed.text;
    if parsed.language == Language::Python {
        return parsed.has_kind("call")
            && (text.contains("logger") || text.contains("logging") || text.contains("print") || text.contains("log"));
    }
    parsed.language.is_script()
        && parsed.has_kind("call_expression")
        && (text.contains("console") || text.contains("logger") || text.contains("log"))
}

fn collect_findings(
    parsed: &ParsedFile,
    call_kind: &str,
    is_log: fn(&ParsedFile, Node<'_>) -> bool,
    hint: fn(&str) -> bool,
    detect: fn(&ParsedFile, Node<'_>) -> Option<String>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&[call_kind]) {
        if !is_log(parsed, call) {
            continue;
        }
        let Some(arguments) = call.child_by_field_name("arguments") else {
            continue;
        };
        if arguments.named_child_count() == 0 {
            continue;
        }
        if !hint(parsed.text_of(Some(arguments)).unwrap_or("")) {
            continue;
        }
        let leaked = iter_arg_values(parsed, arguments)
            .into_iter()
            .find_map(|node| detect(parsed, node));
        if let Some(leaked) = leaked {
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(call),
                CHECK_ID,
                Severity::Error,
                format!("logs sensitive value '{leaked}'; {LOG_FIX}"),
            ));
        }
    }
    findings
}

fn python_args_hint(text: &str) -> bool {
    text.contains("environ") || text.contains("getenv") || SECRET_HINT.is_match(text)
}

fn script_args_hint(text: &str) -> bool {
    text.contains("process.env") || SECRET_HINT.is_match(text)
}

fn check_secret_logging(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_have_log_call(parsed) {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => collect_findings(parsed, "call", is_python_log_call, python_args_hint, python_node_secret),
        language if language.is_script() => collect_findings(
            parsed,
            "call_expression",
            is_script_log_call,
            script_args_hint,
            script_node_secret,
        ),
        _ => Vec::new(),
    }
}

pub const SECRET_LOGGING: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Sensitive Data in Logs",
    summary: "Logging full os.environ / process.env maps or secret-named identifiers, attributes, object properties, \
              and method calls via Python logging/print or JS/TS console/logger. Redaction/boolean/len helpers and \
              tests are exempt.",
    languages: CheckLanguages::All,
    run: check_secret_logging,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(name: &str, text: &str) -> ParsedFile {
        ParsedFile::parse(name.to_string(), Language::Python, text.to_string(), false).expect("parse")
    }

    fn parse_script(name: &str, text: &str) -> ParsedFile {
        ParsedFile::parse(name.to_string(), Language::TypeScript, text.to_string(), false).expect("parse")
    }

    fn lines(parsed: &ParsedFile) -> Vec<usize> {
        check_secret_logging(parsed)
            .into_iter()
            .map(|finding| finding.line)
            .collect()
    }

    #[test]
    fn flags_logging_secrets_and_env_maps() {
        let source = "import logging\n\
                      import os\n\
                      logger = logging.getLogger(__name__)\n\
                      def connect(user_password: str, token_count: int) -> None:\n\
                      \x20   logger.info('pwd=%s', user_password)\n\
                      \x20   logger.debug('env=%s', os.environ)\n\
                      \x20   logger.info('tokens=%d', token_count)\n";
        assert_eq!(lines(&parse("auth.py", source)), vec![5, 6]);
        let script = "export function connect(clientSecret: string, tokenCount: number): void {\n\
                      \x20 console.log('secret', clientSecret);\n\
                      \x20 console.error(process.env);\n\
                      \x20 console.info('count', tokenCount);\n\
                      }\n";
        assert_eq!(lines(&parse_script("auth.ts", script)), vec![2, 3]);
    }

    #[test]
    fn catches_objects_and_methods_while_exempting_redaction() {
        let source = "import logging\n\
                      import os\n\
                      logger = logging.getLogger(__name__)\n\
                      def log_cases(api_key: str, has_api_key: bool) -> None:\n\
                      \x20   logger.info('%s', api_key.strip())\n\
                      \x20   logger.info('%s', os.environ.copy())\n\
                      \x20   logger.info('redacted=%s', redact_password(api_key))\n\
                      \x20   logger.info('has=%s len=%d', has_api_key, len(api_key))\n\
                      \x20   logger.info('masked', extra={'password': '[REDACTED]'})\n";
        assert_eq!(lines(&parse("cases.py", source)), vec![5, 6]);
        let script = "export function logCases(apiKey: string, accessToken: string): void {\n\
                      \x20 console.log({ apiKey });\n\
                      \x20 console.log({ token: accessToken });\n\
                      \x20 console.log(apiKey.trim());\n\
                      \x20 console.log({ password: '[REDACTED]' });\n\
                      }\n";
        assert_eq!(lines(&parse_script("cases.ts", script)), vec![2, 3, 4]);
    }

    #[test]
    fn env_keys_spacing_and_metadata_exemptions() {
        let source = "import os\n\
                      def demo(password: str, api_key: object) -> None:\n\
                      \x20   print (password)\n\
                      \x20   print(os.environ['API_KEY'])\n\
                      \x20   print(os.environ.get('API_KEY'))\n\
                      \x20   print(os.environ['PORT'])\n\
                      \x20   print('PORT' in os.environ)\n\
                      \x20   print(api_key is not None)\n\
                      \x20   print(api_key.name, api_key.id, api_key.arn, api_key.key_id)\n\
                      \x20   print(lambda: password)\n";
        assert_eq!(lines(&parse("spacing.py", source)), vec![3, 4, 5]);
        let script = "export function demo(clientSecret: string, apiKey: { name: string; length: number }): void {\n\
                      \x20 console . log(clientSecret);\n\
                      \x20 console.log(process.env['API_KEY']);\n\
                      \x20 console.log(process.env['PORT']);\n\
                      \x20 console.log(Boolean(apiKey), typeof apiKey, apiKey.length, apiKey.name);\n\
                      \x20 console.log(() => clientSecret);\n\
                      }\n";
        assert_eq!(lines(&parse_script("spacing.ts", script)), vec![2, 3]);
    }
}
