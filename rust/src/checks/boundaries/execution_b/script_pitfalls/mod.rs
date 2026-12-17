mod arrays;
mod runtime;
mod types_and_errors;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;

const CHECK_ID: &str = "SAFE-39";
const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];

pub fn check_script_pitfalls(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.language.is_script()
        || parsed.is_test
        || DECLARATION_SUFFIXES.iter().any(|suffix| parsed.path.ends_with(suffix))
    {
        return Vec::new();
    }
    let mut findings = Vec::new();
    findings.extend(runtime::runtime_findings(parsed));
    findings.extend(arrays::array_findings(parsed));
    findings.extend(types_and_errors::types_and_error_findings(parsed));
    if findings.len() > 1 {
        findings.sort_by_key(|finding| finding.line);
    }
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "TypeScript & JavaScript Async, Runtime, and Type Hygiene",
    summary: "JS/TS async, runtime, and type pitfalls: forEach(async ...), new Promise(async ...), module-level /g or /y RegExp .test()/.exec() in functions, O(n^2) accumulator spread in reduce(), 0-arg sort(), and non-unknown chained double casts (error); mutating sort()/reverse() inside React components or use* hooks, runtime TypeScript enum/namespace, object-literal type assertions, redundant pass-through catch blocks, and wrapped Error throws that drop the caught cause (warning). Test files and declaration files (.d.ts/.d.mts/.d.cts) are exempt.",
    languages: CheckLanguages::ScriptOnly,
    run: check_script_pitfalls,
};
