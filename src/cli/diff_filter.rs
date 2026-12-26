use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rustc_hash::FxHashMap;

use crate::catalog::check_listing::finding_scope;
use crate::checks::definitions::FindingScope;
use crate::files::path_roles::is_test_path;
use crate::reports::findings::{Finding, FindingKind};
use crate::reports::report::Report;
use crate::syntax::{FunctionSpan, Language, ParsedFile};

pub type LineRanges = BTreeMap<String, Option<BTreeSet<u32>>>;

pub fn filter_by_diff_lines(mut report: Report, line_ranges: &LineRanges) -> Report {
    let mut spans: FxHashMap<String, Vec<FunctionSpan>> = FxHashMap::default();
    report
        .findings
        .retain(|finding| keep_diff_finding(finding, line_ranges, &mut spans));
    report
}

fn keep_diff_finding(
    finding: &Finding,
    line_ranges: &LineRanges,
    spans: &mut FxHashMap<String, Vec<FunctionSpan>>,
) -> bool {
    if finding.kind == FindingKind::Verification {
        return true;
    }
    let Some(allowed) = line_ranges.get(&finding.path) else {
        return false;
    };
    let Some(allowed) = allowed else {
        return true;
    };
    if u32::try_from(finding.line).is_ok_and(|line| allowed.contains(&line)) {
        return true;
    }
    match finding_scope(&finding.check_id) {
        FindingScope::Line | FindingScope::FileOnFirstLine => false,
        FindingScope::File | FindingScope::FileWithLine => true,
        scope @ (FindingScope::Function | FindingScope::EnclosingFunction) => cached_spans(spans, &finding.path)
            .iter()
            .any(|span| span_covers(span, finding, scope) && touches_allowed_line(span, allowed)),
    }
}

fn cached_spans<'a>(spans: &'a mut FxHashMap<String, Vec<FunctionSpan>>, path: &str) -> &'a [FunctionSpan] {
    spans.entry(path.to_string()).or_insert_with(|| function_spans(path))
}

fn function_spans(path: &str) -> Vec<FunctionSpan> {
    let file = Path::new(path);
    let (Some(language), Ok(bytes)) = (Language::from_path(file), std::fs::read(file)) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    ParsedFile::parse(path.to_string(), language, text, is_test_path(file))
        .map(|parsed| parsed.functions())
        .unwrap_or_default()
}

fn span_covers(span: &FunctionSpan, finding: &Finding, scope: FindingScope) -> bool {
    if scope == FindingScope::EnclosingFunction {
        span.start_line <= finding.line && finding.line <= span.end_line
    } else {
        span.start_line == finding.line
    }
}

fn touches_allowed_line(span: &FunctionSpan, allowed: &BTreeSet<u32>) -> bool {
    let Ok(start) = u32::try_from(span.start_line) else {
        return false;
    };
    let end = u32::try_from(span.end_line).unwrap_or(u32::MAX);
    start <= end && allowed.range(start..=end).next().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reports::findings::Severity;

    #[test]
    fn changed_lines_respect_finding_anchors() {
        let path = "app.rs";
        let lines = LineRanges::from([(path.into(), Some(BTreeSet::from([5])))]);
        let span = FunctionSpan {
            name: "app".into(),
            start_line: 2,
            end_line: 7,
        };
        let mut spans = FxHashMap::default();
        spans.insert(path.into(), vec![span]);
        let mut keep = |id, line| {
            let finding = Finding::code(path, line, id, Severity::Error, "example");
            keep_diff_finding(&finding, &lines, &mut spans)
        };
        assert!(keep("STR-1", 1) && keep("DEP-14", 1));
        assert!(keep("STR-2", 2) && !keep("STR-2", 3));
        assert!(keep("STR-3", 3) && !keep("STR-3", 8));
        assert!(keep("STR-4", 5) && !keep("STR-4", 2));
        let gap = Finding::verification("other.rs", 1, "DEP-3", Severity::Warning, "gap");
        assert!(keep_diff_finding(&gap, &lines, &mut spans));
    }
}
