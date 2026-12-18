mod calls;
mod modules;
mod sql;
mod trust;
mod values;

pub(super) use calls::{EVALUATING_BUILTINS, call_injection, scan_eval_only};
pub(super) use values::assigned_values;

use std::collections::HashMap;

use super::CHECK_ID;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;

pub(super) type Bindings = HashMap<String, String>;

pub fn scan_python(parsed: &ParsedFile) -> Vec<(usize, String)> {
    if !parsed.has_kind("call") {
        return Vec::new();
    }
    let sql = sql::may_scan_sql(parsed);
    let execution = modules::may_scan_execution(parsed);
    if !sql && !execution {
        return Vec::new();
    }
    let calls = parsed.nodes_of(&["call"]);
    let mut out = Vec::new();
    if sql {
        sql::scan_sql(parsed, &calls, &mut out);
    }
    if execution {
        modules::scan_execution(parsed, &calls, &mut out);
    }
    out
}

pub fn findings(parsed: &ParsedFile) -> Vec<Finding> {
    scan_python(parsed)
        .into_iter()
        .map(|(line, message)| Finding::code(parsed.path.clone(), line, CHECK_ID, Severity::Error, message))
        .collect()
}
