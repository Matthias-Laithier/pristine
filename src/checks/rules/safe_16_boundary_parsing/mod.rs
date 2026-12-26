use crate::checks::boundaries::data_flow::common::{extend_findings, finding_at};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::clients::syntax::import_bindings;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};
use rustc_hash::{FxHashMap, FxHashSet};
use script_scan::scoped_boundary_findings;
use tree_sitter::Node;
use zod::{annotated_variable_finding, parse_callee, zod_aliases, zod_any_findings};

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Unvalidated Boundary Parsing",
    summary: "Unvalidated external data parsing: TypeScript type assertions (as T / <T>), direct typed assignments, \
              or two-step casts on JSON.parse, *.json(), *.text(), *.formData(), web storage, searchParams, \
              Object.fromEntries, router loader data, and history.state reads, plus z.any() and discarded Zod \
              .parse()/.parseAsync() results (use an explicit Zod schema and assign its parsed output); Python route \
              handlers accepting raw dict bodies (including Optional/Union/Annotated/list wrappers) or raw *.json() \
              without Pydantic validation, and functions hand-parsing decoded JSON via chained .get().get() or 3+ \
              manual key lookups (use Pydantic BaseModel); Rust web handlers accepting untyped Json<Value> or \
              Query<Map> parameters or parsing HTTP input into serde_json::Value (use typed Deserialize structs). \
              Tests and .d.ts are exempt.",
    languages: CheckLanguages::All,
    run: check_boundary_parsing,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/routes.rs",
    "use axum::Json;\nuse serde_json::Value;\nasync fn create(Json(body): Json<Value>) {\n    let _ = body;\n}\n",
));
const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
const SCRIPT_BOUNDARY_TOKENS: &[&str] = &[
    "JSON",
    "json",
    "text",
    "formData",
    "Storage",
    "searchParams",
    "URLSearchParams",
    "fromEntries",
    "useLoaderData",
    "useRouteLoaderData",
    "history",
];
pub const CHECK_ID: &str = "SAFE-16";
pub(super) const HAND_PARSE_FIX: &str = "parse external JSON with a Pydantic BaseModel (model_validate / model_validate_json) instead of hand-parsing dicts";
pub(super) const PYDANTIC_VALIDATORS: &[&str] = &[
    "model_validate",
    "model_validate_json",
    "validate_python",
    "validate_json",
    "parse_obj",
];
pub(super) const SCOPE_BREAK_KINDS: &[&str] = &["function_definition", "lambda"];
mod python_json;
mod python_route_types;
mod python_routes;
mod rust;
mod script_scan;
#[cfg(test)]
mod tests;
mod zod;
mod zod_boundaries;
fn python_may_parse(parsed: &ParsedFile) -> bool {
    let text = &parsed.text;
    if parsed.is_test || !text.contains("def") {
        return false;
    }
    let has_json = text.contains("json");
    let has_dict = ["dict", "Dict", "Mapping"].iter().any(|token| text.contains(token));
    if !has_json && !has_dict {
        return false;
    }
    let decorated = parsed.has_kind("decorated_definition");
    let json_work = has_json && (decorated || parsed.has_kind("assignment"));
    (json_work || (decorated && has_dict)) && parsed.has_kind("function_definition")
}
fn has_any_findings(parsed: &ParsedFile) -> bool {
    let text = &parsed.text;
    text.contains("any")
        && (text.contains(".any") || text.contains("z.") || text.contains("zod"))
        && parsed.has_kind("call_expression")
}
fn has_assertion_findings(parsed: &ParsedFile) -> bool {
    let text = &parsed.text;
    SCRIPT_BOUNDARY_TOKENS.iter().any(|token| text.contains(token))
        && (parsed.has_kind("as_expression") || parsed.has_kind("type_assertion"))
}
fn has_typed_json(parsed: &ParsedFile) -> bool {
    let text = &parsed.text;
    (text.contains("json") || text.contains("JSON")) && parsed.has_kind("type_annotation")
}
fn parse_statements(parsed: &ParsedFile) -> Vec<Node<'_>> {
    if !parsed.text.contains("parse") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["expression_statement"])
        .into_iter()
        .filter(|node| {
            (parsed.is_ascii()
                || parsed
                    .text
                    .get(node.start_byte()..node.end_byte())
                    .unwrap_or("")
                    .contains("parse"))
                && parse_callee(parsed, *node).is_some()
        })
        .collect()
}
fn scan_flags(parsed: &ParsedFile) -> (bool, ScriptScanFlags<'_>) {
    let flags = ScriptScanFlags {
        has_assertions: has_assertion_findings(parsed),
        has_typed_json: has_typed_json(parsed),
        parse_statements: parse_statements(parsed),
    };
    (has_any_findings(parsed), flags)
}
fn script_boundary_parsing(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    if DECLARATION_SUFFIXES.iter().any(|suffix| parsed.path.ends_with(suffix)) {
        return;
    }
    let (has_any, flags) = scan_flags(parsed);
    let aliases = if has_any || !flags.parse_statements.is_empty() {
        zod_aliases(parsed)
    } else {
        Names::default()
    };
    if has_any {
        zod_any_findings(parsed, &aliases, findings);
    }
    if flags.has_assertions || !flags.parse_statements.is_empty() {
        scoped_boundary_findings(parsed, &aliases, &flags, findings);
    } else if flags.has_typed_json {
        extend_findings(parsed.nodes_of(&["variable_declarator"]), findings, |node| {
            annotated_variable_finding(parsed, node)
        });
    }
}
fn check_boundary_parsing(parsed: &ParsedFile) -> Vec<Finding> {
    let may_parse = match parsed.language {
        Language::Python => python_may_parse(parsed),
        Language::Rust => rust::may_parse(parsed),
        language => language.is_script() && !parsed.is_test,
    };
    if !may_parse {
        return Vec::new();
    }
    if parsed.language == Language::Rust {
        return rust::findings(parsed);
    }
    let mut findings = Vec::new();
    if parsed.language == Language::Python {
        let bindings = import_bindings(parsed);
        python_routes::route_findings(parsed, &bindings, &mut findings);
        if parsed.text.contains("json") && parsed.has_kind("call") {
            python_json::hand_parse_findings(parsed, &bindings, &mut findings);
        }
        findings.sort_by_key(|finding| finding.line);
    } else {
        script_boundary_parsing(parsed, &mut findings);
    }
    findings
}

pub(super) type Bindings = FxHashMap<String, String>;
pub(super) type Names = FxHashSet<String>;
pub(super) struct ScriptScanFlags<'a> {
    pub(super) has_assertions: bool,
    pub(super) has_typed_json: bool,
    pub(super) parse_statements: Vec<Node<'a>>,
}
pub(super) fn error_at(parsed: &ParsedFile, line: usize, message: impl Into<String>) -> Finding {
    Finding::code(&parsed.path, line, CHECK_ID, Severity::Error, message)
}
pub(super) fn error(parsed: &ParsedFile, node: Node<'_>, message: impl Into<String>) -> Finding {
    finding_at(parsed, node, CHECK_ID, Severity::Error, message)
}
