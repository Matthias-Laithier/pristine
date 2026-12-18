mod options;

#[cfg(test)]
mod tests;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::{hardcoded, setting_finding};
use crate::checks::boundaries::data_flow::scattered_settings::rules::is_settings_file;
use crate::checks::boundaries::execution_b::rust_safety::is_in_rust_test_scope;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use options::{SAMPLING, call_options, is_model, is_tuned, json_options, struct_options};

const MODEL_MARKERS: &[&str] = &[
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
];
const SAMPLING_MARKERS: &[&str] = &[
    "temperature",
    "max_tokens",
    "top_p",
    "frequency_penalty",
    "presence_penalty",
];

fn mentioned(text: &str) -> bool {
    let lowered = text.to_ascii_lowercase();
    MODEL_MARKERS
        .iter()
        .chain(SAMPLING_MARKERS)
        .any(|marker| lowered.contains(marker))
}

fn in_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if is_in_rust_test_scope(parsed, node) {
        return true;
    }
    std::iter::successors(Some(node), |current| current.parent()).any(|ancestor| {
        ancestor.kind() == "mod_item" && parsed.text_of(ancestor.child_by_field_name("name")) == Some("tests")
    })
}

fn in_const_scope(node: Node<'_>) -> bool {
    std::iter::successors(Some(node), |current| current.parent()).any(|ancestor| ancestor.kind() == "const_item")
}

fn exempt_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    in_test_scope(parsed, node) || in_const_scope(node)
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

fn struct_findings(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["struct_expression"])
        .into_iter()
        .filter(|node| !exempt_scope(parsed, *node))
        .flat_map(|node| settings_findings(parsed, &struct_options(parsed, node), false))
        .collect()
}

fn call_findings(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter(|node| !exempt_scope(parsed, *node))
        .filter_map(|node| call_options(parsed, node))
        .flat_map(|values| settings_findings(parsed, &values, true))
        .collect()
}

fn json_findings(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["macro_invocation"])
        .into_iter()
        .filter(|node| !exempt_scope(parsed, *node))
        .filter_map(|node| json_options(parsed, node))
        .flat_map(|values| settings_findings(parsed, &values, false))
        .collect()
}

pub(super) fn rust_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test || is_settings_file(parsed, false) || !mentioned(&parsed.text) {
        return Vec::new();
    }
    let mut findings = struct_findings(parsed);
    findings.extend(call_findings(parsed));
    findings.extend(json_findings(parsed));
    findings.sort_by_key(|finding| finding.line);
    findings
}
