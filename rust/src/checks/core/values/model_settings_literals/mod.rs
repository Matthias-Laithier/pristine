pub mod bindings;
mod python;
mod rust;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::checks::core::values::finding;
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of};
use bindings::{is_script_model, is_script_tuned, literal_value, model_bindings, model_client, script_options};

pub const CHECK_ID: &str = "SAFE-13";
pub const MODEL_KEYWORD: &str = "model";
pub const PYTHON_SAMPLING: &[(&str, f64)] = &[("temperature", 0.0), ("top_p", 1.0)];
pub const SCRIPT_SAMPLING: &[(&str, f64)] = &[("temperature", 0.0), ("top_p", 1.0), ("topP", 1.0)];
pub const PYTHON_SETTING_KEYS: &[&str] = &["model", "temperature", "top_p"];
pub const SCRIPT_SETTING_KEYS: &[&str] = &["model", "temperature", "top_p", "topP"];
pub const NUMBER_KINDS: &[&str] = &["integer", "float"];
pub const TYPE_NAME_KINDS: &[&str] = &["identifier", "attribute", "string_content"];
pub const BOUND_SOURCE_KINDS: &[&str] = &["typed_parameter", "typed_default_parameter", "assignment", "as_pattern"];
pub const FIX: &str =
    "read it from a typed configuration field, so a model switch reaches every caller and evals judge it";
pub const SUMMARY: &str = concat!(
    "Python and JS/TS calls passing a literal model identifier or a literal temperature or top_p/topP, directly ",
    "or through a same-module literal constant. Any literal model counts on a call to a model SDK client ",
    "(openai, anthropic, mistralai, google.generativeai, cohere) resolved through imports, assignments, annotations, ",
    "and with-statements; elsewhere, a literal naming a known model family or a vendor-prefixed model marks the call. ",
    "Rust struct fields, builder calls, and serde_json::json! objects also flag literal model and sampling settings. ",
    "Neutral sampling values, tests, and shebang scripts are exempt; Rust also exempts config/settings files and ",
    "const tables."
);

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Hardcoded Model Settings",
    summary: SUMMARY,
    languages: CheckLanguages::All,
    run,
};

fn resolved<'a>(parsed: &ParsedFile, value: Node<'a>, literals: &FxHashMap<&str, Node<'a>>) -> Node<'a> {
    if value.kind() != "identifier" {
        return value;
    }
    literals.get(parsed.node_text(value)).copied().unwrap_or(value)
}

fn hardcoded<'a>(
    values: &FxHashMap<&str, Node<'a>>,
    sampling: &[(&'static str, f64)],
    is_client: bool,
    resolve: impl Fn(Node<'a>) -> Node<'a>,
    is_model: impl Fn(Node<'a>, bool) -> bool,
    is_tuned: impl Fn(Node<'a>, f64) -> bool,
) -> Vec<(&'static str, Node<'a>)> {
    let mut found: Vec<_> = values
        .get(MODEL_KEYWORD)
        .filter(|&&model| is_model(resolve(model), is_client))
        .map(|&model| (MODEL_KEYWORD, model))
        .into_iter()
        .collect();
    if !(is_client || !found.is_empty()) {
        return found;
    }
    found.extend(sampling.iter().filter_map(|(name, neutral)| {
        values
            .get(name)
            .filter(|&&value| is_tuned(resolve(value), *neutral))
            .map(|&value| (*name, value))
    }));
    found
}

fn setting_finding<'a>(
    parsed: &ParsedFile,
    name: &str,
    value: Node<'a>,
    literals: &FxHashMap<&str, Node<'a>>,
) -> Finding {
    let literal = resolved(parsed, value, literals);
    let origin = if literal.id() == value.id() {
        String::new()
    } else {
        format!(", a module constant holding {},", parsed.node_text(literal))
    };
    let message = format!(
        "'{name}={}'{origin} hardcodes a model setting at a call site; {FIX}",
        parsed.node_text(value)
    );
    finding(parsed, line_of(value), CHECK_ID, Severity::Warning, message)
}

fn script_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let candidates: Vec<_> = parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|call| {
            let values = script_options(parsed, call);
            (!values.is_empty()).then_some((call, values))
        })
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let bound = model_bindings(parsed);
    candidates
        .into_iter()
        .flat_map(|(call, values)| {
            let is_client = model_client(parsed, call, &bound);
            hardcoded(
                &values,
                SCRIPT_SAMPLING,
                is_client,
                |node| literal_value(parsed, node, &bound),
                |node, is_client| is_script_model(parsed, node, is_client),
                |node, neutral| is_script_tuned(parsed, node, neutral),
            )
            .into_iter()
            .map(|(name, value)| setting_finding(parsed, name, value, &FxHashMap::default()))
        })
        .collect()
}

pub fn run(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Rust {
        return rust::rust_findings(parsed);
    }
    let (marker, tokens): (&str, &[&str]) = if parsed.language == Language::Python {
        ("keyword_argument", PYTHON_SETTING_KEYS)
    } else {
        ("object", SCRIPT_SETTING_KEYS)
    };
    let mentioned = tokens.iter().any(|token| parsed.text.contains(token));
    if parsed.is_test || parsed.text.starts_with("#!") || !parsed.has_kind(marker) || !mentioned {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => python::python_findings(parsed),
        _ => script_findings(parsed),
    }
}
