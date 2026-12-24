mod arrays;
mod regex;
mod runtime;
mod types;

use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;

const CHECK_ID: &str = "SAFE-39";
const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
const CALLBACK_KINDS: &[&str] = &["arrow_function", "function_expression"];

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "TypeScript & JavaScript Async, Runtime, and Type Hygiene",
    summary: concat!(
        "JS/TS async, runtime, and type pitfalls: forEach(async ...), new Promise(async ...), module-level /g or /y ",
        "RegExp .test()/.exec() in functions, O(n^2) accumulator spread in reduce(), 0-arg sort(), and non-unknown ",
        "chained double casts (error); mutating sort()/reverse() inside React components or use* hooks, runtime ",
        "TypeScript enum/namespace, object-literal type assertions, redundant pass-through catch blocks, and wrapped ",
        "Error throws that drop the caught cause (warning). Test files and declaration files (.d.ts/.d.mts/.d.cts) are ",
        "exempt."
    ),
    languages: CheckLanguages::ScriptOnly,
    run: check_script_pitfalls,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

fn member_function(call: Node<'_>) -> Option<Node<'_>> {
    call.child_by_field_name("function")
        .filter(|function| function.kind() == "member_expression")
}

fn method_name<'text>(parsed: &'text ParsedFile, call: Node<'_>) -> Option<&'text str> {
    let property = member_function(call)?.child_by_field_name("property")?;
    Some(parsed.node_text(property))
}

fn constructor_name<'text>(parsed: &'text ParsedFile, node: Node<'_>) -> Option<&'text str> {
    let constructor = node.child_by_field_name("constructor")?;
    Some(parsed.node_text(constructor))
}

fn needs_calls(text: &str) -> bool {
    (text.contains("forEach") && text.contains("async"))
        || text.contains(".catch(")
        || text.contains("sort")
        || text.contains("reverse")
        || (text.contains("reduce") && text.contains("..."))
        || ((text.contains("test") || text.contains("exec")) && (text.contains("RegExp") || text.contains('/')))
}

pub fn check_script_pitfalls(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.language.is_script()
        || parsed.is_test
        || DECLARATION_SUFFIXES.iter().any(|suffix| parsed.path.ends_with(suffix))
    {
        return Vec::new();
    }
    let calls = if needs_calls(&parsed.text) {
        parsed.nodes_of(&["call_expression"])
    } else {
        Vec::new()
    };
    let mut findings = runtime::foreach_findings(parsed, &calls);
    findings.extend(runtime::promise_findings(parsed));
    findings.extend(regex::regex_findings(parsed, &calls));
    findings.extend(runtime::silent_catch_findings(parsed, &calls));
    findings.extend(arrays::array_findings(parsed, &calls));
    findings.extend(types::type_findings(parsed));
    findings.extend(runtime::error_findings(parsed));
    if findings.len() > 1 {
        findings.sort_by_key(|finding| finding.line);
    }
    findings
}

#[cfg(test)]
mod tests;
