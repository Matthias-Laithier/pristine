use rustc_hash::FxHashMap;

use crate::checks::core::placement::cohesion::shared::Set;
use crate::checks::definitions::PathCheckContext;
use crate::imports::edges::SourceFile;
use crate::imports::python_statements::{PythonImport, python_imports};
use crate::imports::script_imports::specifiers::{
    MAX_NAMED_IMPORT_LINES, encode_script_named_imports, script_named_at,
};
use crate::reports::outcomes::Outcome;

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

fn matched_names(names: &[String], symbols: &Set, stem: &str) -> Option<Vec<String>> {
    let matched: Vec<String> = names.iter().filter(|name| symbols.contains(*name)).cloned().collect();
    if !matched.is_empty() {
        return Some(matched);
    }
    if names.is_empty() || names.iter().any(|name| name == stem) {
        return None;
    }
    Some(Vec::new())
}

fn python_names_at(statements: &[PythonImport], line: usize, symbols: &Set, stem: &str) -> Option<Vec<String>> {
    let mut imported = Vec::new();
    for statement in statements.iter().filter(|statement| statement.line == line) {
        let matched = matched_names(&statement.names, symbols, stem)?;
        imported.extend(matched);
    }
    Some(imported)
}

fn python_outcome_names_at(
    statements: &[(usize, usize, String, Vec<String>)],
    line: usize,
    symbols: &Set,
    stem: &str,
) -> Option<Vec<String>> {
    let mut imported = Vec::new();
    for (_, _, _, names) in statements.iter().filter(|(stmt_line, _, _, _)| *stmt_line == line) {
        let matched = matched_names(names, symbols, stem)?;
        imported.extend(matched);
    }
    Some(imported)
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
        if let Some(Outcome::Checked(outcome)) = self.ctx.outcomes.get(&source.path) {
            return python_outcome_names_at(&outcome.py_imports, line, symbols, stem);
        }
        let statements = self
            .python
            .entry(source.path.clone())
            .or_insert_with(|| python_imports(source.text()));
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

pub(crate) fn encoded_script_imports(text: &str, specs: Option<&[(String, usize)]>) -> String {
    encode_script_named_imports(text, specs)
}
