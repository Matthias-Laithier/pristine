use std::borrow::Cow;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::core::placement::cohesion::shared::Set;
use crate::checks::definitions::PathCheckContext;
use crate::imports::edges::SourceFile;
use crate::imports::python_statements::{PythonImport, python_imports};
use crate::imports::script_imports::specifiers::{MAX_NAMED_IMPORT_LINES, raw_script_specifiers, script_named_at};
use crate::reports::outcomes::{CheckedOutcome, Outcome};

pub(crate) fn cohesion_import_names(table: &str, line: usize, symbols: &Set) -> Option<Vec<String>> {
    let needle = format!("\n{line}:");
    let position = table.find(&needle)?;
    let start = position + needle.len();
    let end = table[start..]
        .find('\n')
        .map(|offset| start + offset)
        .unwrap_or(table.len());
    let names = &table[start..end];
    Some(if names.is_empty() {
        Vec::new()
    } else {
        names
            .split(',')
            .filter(|name| symbols.contains(*name))
            .map(str::to_string)
            .collect()
    })
}

fn statement_names(statement: &PythonImport, symbols: &Set, stem: &str) -> Option<Vec<String>> {
    let matched: Vec<String> = statement
        .names
        .iter()
        .filter(|name| symbols.contains(*name))
        .cloned()
        .collect();
    if !matched.is_empty() {
        return Some(matched);
    }
    if statement.names.is_empty() || statement.names.iter().any(|name| name == stem) {
        return None;
    }
    Some(Vec::new())
}

fn python_names_at(statements: &[PythonImport], line: usize, symbols: &Set, stem: &str) -> Option<Vec<String>> {
    let mut imported = Vec::new();
    for statement in statements.iter().filter(|statement| statement.line == line) {
        let matched = statement_names(statement, symbols, stem)?;
        imported.extend(matched);
    }
    Some(imported)
}

fn outcome_imports(outcome: &CheckedOutcome) -> Vec<PythonImport> {
    outcome
        .py_imports
        .iter()
        .map(|(line, level, module, names)| PythonImport {
            line: *line,
            level: *level,
            module: module.clone(),
            names: names.clone(),
        })
        .collect()
}

fn load_python(ctx: &PathCheckContext, source: &SourceFile) -> Vec<PythonImport> {
    match ctx.outcomes.get(&source.path) {
        Some(Outcome::Checked(outcome)) => outcome_imports(outcome),
        _ => python_imports(source.text()),
    }
}

pub(crate) struct SymbolCache<'ctx, 'a> {
    ctx: &'ctx PathCheckContext<'a>,
    python: FxHashMap<String, Vec<PythonImport>>,
}

impl<'ctx, 'a> SymbolCache<'ctx, 'a> {
    pub(crate) fn new(ctx: &'ctx PathCheckContext<'a>) -> Self {
        Self {
            ctx,
            python: FxHashMap::default(),
        }
    }

    pub(crate) fn python_names(
        &mut self,
        source: &SourceFile,
        line: usize,
        symbols: &Set,
        stem: &str,
    ) -> Option<Vec<String>> {
        let ctx = self.ctx;
        let statements = self
            .python
            .entry(source.path.clone())
            .or_insert_with(|| load_python(ctx, source));
        python_names_at(statements, line, symbols, stem)
    }

    pub(crate) fn script_names(&self, source: &SourceFile, line: usize, symbols: &Set) -> Option<Vec<String>> {
        Some(
            names_at(&mut Cursor::new(source.text()), line)?
                .into_iter()
                .filter(|name| symbols.contains(name))
                .collect(),
        )
    }
}

struct Cursor<'a> {
    text: &'a str,
    lines: std::str::Lines<'a>,
    current: usize,
}

impl<'a> Cursor<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            lines: text.lines(),
            current: 1,
        }
    }

    fn seek(&mut self, target: usize) -> bool {
        if target < self.current {
            self.lines = self.text.lines();
            self.current = 1;
        }
        while self.current < target {
            if self.lines.next().is_none() {
                break;
            }
            self.current += 1;
        }
        self.current == target
    }

    fn window(&self) -> Vec<String> {
        self.lines
            .clone()
            .take(MAX_NAMED_IMPORT_LINES)
            .map(str::to_string)
            .collect()
    }
}

fn names_at(cursor: &mut Cursor<'_>, line: usize) -> Option<Vec<String>> {
    cursor.seek(line.max(1)).then(|| script_named_at(&cursor.window(), 1))?
}

#[cfg(test)]
pub(crate) fn named_imports_at(text: &str, line: usize) -> Option<Vec<String>> {
    names_at(&mut Cursor::new(text), line)
}

fn import_row(cursor: &mut Cursor<'_>, line: usize) -> Option<String> {
    Some(format!("{line}:{}", names_at(cursor, line)?.join(",")))
}

pub(crate) fn encoded_script_imports(text: &str, specs: Option<&[(String, usize)]>) -> String {
    let found = specs.map_or_else(|| Cow::Owned(raw_script_specifiers(text)), Cow::Borrowed);
    if found.is_empty() {
        return String::new();
    }
    let mut cursor = Cursor::new(text);
    let mut seen = FxHashSet::default();
    let mut rows = Vec::new();
    for (_, line) in found.iter() {
        if !seen.insert(*line) {
            continue;
        }
        if let Some(row) = import_row(&mut cursor, *line) {
            rows.push(row);
        }
    }
    if rows.is_empty() {
        String::new()
    } else {
        format!("\n{}\n", rows.join("\n"))
    }
}
