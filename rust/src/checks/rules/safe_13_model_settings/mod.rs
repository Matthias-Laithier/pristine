pub mod bindings;
mod python;
mod rust;
#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::checks::core::values::finding;
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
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

const SCRIPT_KINDS: &[&str] = &["call_expression"];
static PYTHON_KEYS_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(PYTHON_SETTING_KEYS).ok());
static SCRIPT_KEYS_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(SCRIPT_SETTING_KEYS).ok());

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Hardcoded Model Settings",
        summary: SUMMARY,
        languages: CheckLanguages::All,
        run,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/model.rs",
    "fn request() -> Request {\n    Request { model: \"gpt-4o\".into(), temperature: 0.7 }\n}\n",
));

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

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => rust::RUST_KINDS,
        Language::Python => python::PYTHON_KINDS,
        lang if lang.is_script() => SCRIPT_KINDS,
        _ => &[],
    }
}

#[derive(Default)]
struct ScriptSettingsVisitor<'a> {
    candidates: Vec<(Node<'a>, FxHashMap<&'a str, Node<'a>>)>,
}

impl<'a> FileVisitor<'a> for ScriptSettingsVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let values = script_options(parsed, node);
        if !values.is_empty() {
            self.candidates.push((node, values));
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if self.candidates.is_empty() {
            return;
        }
        let bound = model_bindings(parsed);
        for (call, values) in self.candidates {
            let is_client = model_client(parsed, call, &bound);
            out.extend(
                hardcoded(
                    &values,
                    SCRIPT_SAMPLING,
                    is_client,
                    |node| literal_value(parsed, node, &bound),
                    |node, is_client| is_script_model(parsed, node, is_client),
                    |node, neutral| is_script_tuned(parsed, node, neutral),
                )
                .into_iter()
                .map(|(name, value)| setting_finding(parsed, name, value, &FxHashMap::default())),
            );
        }
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if parsed.language == Language::Rust {
        return rust::start_rust(parsed);
    }
    if parsed.is_test || parsed.text.starts_with("#!") {
        return None;
    }
    match parsed.language {
        Language::Python => PYTHON_KEYS_AC
            .as_ref()
            .is_some_and(|ac| ac.is_match(parsed.bytes()))
            .then(python::start_python),
        lang if lang.is_script() => (SCRIPT_KEYS_AC.as_ref().is_some_and(|ac| ac.is_match(parsed.bytes()))
            && parsed.text.contains('{'))
        .then(|| Box::new(ScriptSettingsVisitor::default()) as Box<dyn FileVisitor<'a> + 'a>),
        _ => None,
    }
}

pub fn run(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
