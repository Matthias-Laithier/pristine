mod calls;
mod modules;
mod sql;
mod trust;
mod values;

pub(super) use calls::{EVALUATING_BUILTINS, call_injection, scan_eval_only};
pub(super) use values::assigned_values;

use std::collections::HashMap;

use tree_sitter::Node;

use super::CHECK_ID;
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;

pub(super) type Bindings = HashMap<String, String>;
pub(super) const PYTHON_KINDS: &[&str] = &["call"];

struct PythonInjectionVisitor<'a> {
    sql: bool,
    execution: bool,
    calls: Vec<Node<'a>>,
}

impl<'a> FileVisitor<'a> for PythonInjectionVisitor<'a> {
    fn visit(&mut self, _parsed: &'a ParsedFile, call: Node<'a>) {
        self.calls.push(call);
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if self.calls.is_empty() {
            return;
        }
        let mut raw = Vec::new();
        if self.sql {
            sql::scan_sql(parsed, &self.calls, &mut raw);
        }
        if self.execution {
            modules::scan_execution(parsed, &self.calls, &mut raw);
        }
        out.extend(
            raw.into_iter()
                .map(|(line, message)| Finding::code(parsed.path.clone(), line, CHECK_ID, Severity::Error, message)),
        );
    }
}

pub(super) fn start_python<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let sql = sql::may_scan_sql(parsed);
    let execution = modules::may_scan_execution(parsed);
    if !sql && !execution {
        return None;
    }
    Some(Box::new(PythonInjectionVisitor {
        sql,
        execution,
        calls: Vec::new(),
    }))
}
