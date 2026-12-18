use super::eagerness::{deferred_ranges, is_eager, outside};
use super::matching::{match_work, patterns_for};
use super::patterns::{CHECK_ID, ENTRYPOINT_PATH, JS_KINDS, PREVIEW_LENGTH, PY_KINDS, WorkSpec};
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile, line_of};

pub(super) type Hit = (usize, usize, WorkSpec);

struct ScanFacts<'a> {
    active: &'a [&'a str],
    skips: &'a [(usize, usize)],
    filter_python: bool,
    python: bool,
    guard: bool,
}

fn active_kind(parsed: &ParsedFile, kind: &str, python: bool) -> bool {
    match kind {
        "attribute" if python => parsed.text.contains("environ"),
        "member_expression" | "subscript_expression" | "variable_declarator" if !python => {
            parsed.text.contains("process") && parsed.text.contains("env")
        }
        "expression_statement" | "import_statement" if !python => parsed.text.contains("dotenv"),
        _ => true,
    }
}

fn active_kinds(parsed: &ParsedFile, python: bool) -> Vec<&'static str> {
    let kinds = if python { PY_KINDS } else { JS_KINDS };
    kinds
        .iter()
        .copied()
        .filter(|kind| parsed.has_kind(kind) && active_kind(parsed, kind, python))
        .collect()
}

fn collect_hits(parsed: &ParsedFile, facts: &ScanFacts<'_>) -> Vec<Hit> {
    let mut bindings = None;
    let mut hits = Vec::new();
    for kind in facts.active {
        let Some(specs) = patterns_for(parsed.language, kind) else {
            continue;
        };
        hits.extend(
            outside(parsed.nodes_of(&[kind]), facts.skips)
                .into_iter()
                .filter_map(|node| {
                    let work = match_work(parsed, node, specs, &mut bindings, facts.filter_python)?;
                    is_eager(parsed, node, facts.python, facts.guard).then_some((
                        node.start_byte(),
                        line_of(node),
                        work,
                    ))
                }),
        );
    }
    hits
}

pub(super) fn render(parsed: &ParsedFile, mut hits: Vec<Hit>) -> Vec<Finding> {
    hits.sort_by_key(|(start, _, _)| *start);
    hits.dedup_by_key(|(_, line, _)| *line);
    hits.into_iter()
        .map(|(_, line, work)| {
            let preview: String = parsed
                .line_str(line)
                .unwrap_or("")
                .trim()
                .chars()
                .take(PREVIEW_LENGTH)
                .collect();
            let message = format!(
                "{} at import time ('{preview}'); move it into a function the entrypoint calls",
                work.kind
            );
            Finding::code(parsed.path.clone(), line, CHECK_ID, work.severity, message)
        })
        .collect()
}

fn excluded(parsed: &ParsedFile) -> bool {
    let supported = parsed.language == Language::Python || parsed.language.is_script();
    let entrypoint = ENTRYPOINT_PATH
        .as_ref()
        .is_some_and(|regex| regex.is_match(&parsed.path));
    !supported || parsed.is_test || parsed.text.starts_with("#!") || entrypoint
}

fn filter_python(parsed: &ParsedFile) -> bool {
    parsed.language == Language::Python
        && !parsed.has_kind("aliased_import")
        && !(parsed.text.contains("logging") && parsed.text.contains("config"))
}

pub fn check_import_time_work(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Rust {
        return super::rust::check(parsed);
    }
    if excluded(parsed) {
        return Vec::new();
    }
    let python = parsed.language == Language::Python;
    let active = active_kinds(parsed, python);
    if active.is_empty() {
        return Vec::new();
    }
    let skips = deferred_ranges(parsed, python);
    let guard = parsed.text.contains(if python { "__main__" } else { "module" });
    let facts = ScanFacts {
        active: &active,
        skips: &skips,
        filter_python: filter_python(parsed),
        python,
        guard,
    };
    render(parsed, collect_hits(parsed, &facts))
}
