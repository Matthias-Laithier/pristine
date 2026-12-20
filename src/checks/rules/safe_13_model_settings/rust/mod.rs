mod options;

#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::{hardcoded, setting_finding};
use crate::checks::boundaries::data_flow::scattered_settings::rules::is_settings_file;
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use options::{SAMPLING, SETTING_KEYS, call_options, is_model, is_tuned, json_options, struct_options};

pub(super) const RUST_KINDS: &[&str] = &["struct_expression", "call_expression", "macro_invocation"];
const RUST_MENTIONED_TOKENS: &[&str] = &[
    "gpt-",
    "claude-",
    "mistral-",
    "gemini-",
    "llama-",
    "ministral-",
    "codestral-",
    "pixtral-",
    "magistral-",
    "devstral-",
    "voxtral-",
    "o1-",
    "o3-",
    "o4-",
    "command-",
    "deepseek-",
    "temperature",
    "max_tokens",
    "top_p",
    "frequency_penalty",
    "presence_penalty",
];

static RUST_KEYS_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(SETTING_KEYS).ok());
static RUST_MENTIONED_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| {
    AhoCorasick::builder()
        .ascii_case_insensitive(true)
        .build(RUST_MENTIONED_TOKENS)
        .ok()
});

fn mentioned(bytes: &[u8]) -> bool {
    RUST_KEYS_AC.as_ref().is_some_and(|ac| ac.is_match(bytes))
        && RUST_MENTIONED_AC.as_ref().is_some_and(|ac| ac.is_match(bytes))
}

fn in_const_scope(node: Node<'_>) -> bool {
    std::iter::successors(Some(node), |current| current.parent()).any(|ancestor| ancestor.kind() == "const_item")
}

fn exempt_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    parsed.rust_semantics().in_test_scope(parsed, node) || in_const_scope(node)
}

fn settings_findings<'a>(parsed: &ParsedFile, values: &FxHashMap<&'a str, Node<'a>>, is_client: bool) -> Vec<Finding> {
    hardcoded(
        values,
        SAMPLING,
        is_client,
        |node| node,
        |node, _| is_model(parsed, node),
        |node, neutral| is_tuned(parsed, node, neutral),
    )
    .into_iter()
    .map(|(name, value)| setting_finding(parsed, name, value, &FxHashMap::default()))
    .collect()
}

struct RustSettingsVisitor {
    has_serde_json: bool,
    findings: Vec<Finding>,
}

impl RustSettingsVisitor {
    fn visit_struct(&mut self, parsed: &ParsedFile, node: Node<'_>) {
        let values = struct_options(parsed, node);
        if !values.is_empty() && !exempt_scope(parsed, node) {
            self.findings.extend(settings_findings(parsed, &values, false));
        }
    }

    fn visit_call(&mut self, parsed: &ParsedFile, node: Node<'_>) {
        if let Some(values) = call_options(parsed, node)
            && !exempt_scope(parsed, node)
        {
            self.findings.extend(settings_findings(parsed, &values, true));
        }
    }

    fn visit_macro(&mut self, parsed: &ParsedFile, node: Node<'_>) {
        if let Some(values) = json_options(parsed, node)
            && !values.is_empty()
            && !exempt_scope(parsed, node)
        {
            self.findings.extend(settings_findings(parsed, &values, false));
        }
    }
}

impl<'a> FileVisitor<'a> for RustSettingsVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        match node.kind() {
            "struct_expression" => self.visit_struct(parsed, node),
            "call_expression" => self.visit_call(parsed, node),
            "macro_invocation" if self.has_serde_json => self.visit_macro(parsed, node),
            _ => {}
        }
    }

    fn finish(mut self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        self.findings.sort_by_key(|finding| finding.line);
        out.extend(self.findings);
    }
}

pub(super) fn start_rust<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if parsed.is_test || is_settings_file(parsed, false) || !mentioned(parsed.bytes()) {
        return None;
    }
    Some(Box::new(RustSettingsVisitor {
        has_serde_json: parsed.text.contains("serde_json") && parsed.text.contains("json"),
        findings: Vec::new(),
    }))
}
