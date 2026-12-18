use rustc_hash::FxHashMap;

use super::reader::{ImportedSymbolReader, python_import_names};
use crate::imports::python_statements::{PythonImport, python_imports};
use crate::imports::script_imports::specifiers::{encode_script_named_imports, script_named_at};

fn encoded_names(encoded: &str, line: usize, names_map: &FxHashMap<String, usize>) -> Option<Vec<String>> {
    let needle = format!("\n{line}:");
    let position = encoded.find(&needle)?;
    let start = position + needle.len();
    let end = encoded[start..]
        .find('\n')
        .map(|offset| start + offset)
        .unwrap_or(encoded.len());
    let names = &encoded[start..end];
    if names.is_empty() {
        return Some(Vec::new());
    }
    Some(
        names
            .split(',')
            .filter(|name| names_map.contains_key(*name))
            .map(str::to_string)
            .collect(),
    )
}

impl ImportedSymbolReader<'_> {
    fn uncached_script_names(
        &mut self,
        path: &str,
        line: usize,
        names_map: &FxHashMap<String, usize>,
    ) -> Option<Vec<String>> {
        let lines = self
            .lines
            .entry(path.to_string())
            .or_insert_with(|| self.sources[path].text().lines().map(str::to_string).collect());
        let names = script_named_at(lines, line)?;
        Some(names.into_iter().filter(|name| names_map.contains_key(name)).collect())
    }

    pub fn script_names_at(
        &mut self,
        path: &str,
        line: usize,
        names_map: &FxHashMap<String, usize>,
    ) -> Option<Vec<String>> {
        if self.cache.is_none() {
            return self.uncached_script_names(path, line, names_map);
        }
        if !self.script_encoded.contains_key(path) {
            let specs = self.script_session.get(path).cloned();
            let encoded = self.slot_value(path, 1, |text| encode_script_named_imports(text, specs.as_deref()));
            self.script_encoded.insert(path.to_string(), encoded);
        }
        encoded_names(&self.script_encoded[path], line, names_map)
    }

    pub fn python_names_at(
        &mut self,
        path: &str,
        line: usize,
        names_map: &FxHashMap<String, usize>,
        stem: &str,
    ) -> Option<Vec<String>> {
        if !self.python.contains_key(path) {
            let statements = self
                .python_session
                .get(path)
                .cloned()
                .unwrap_or_else(|| python_imports(self.sources[path].text()));
            let mut grouped: FxHashMap<usize, Vec<PythonImport>> = FxHashMap::default();
            for statement in statements {
                grouped.entry(statement.line).or_default().push(statement);
            }
            self.python.insert(path.to_string(), grouped);
        }
        let statements = self.python[path].get(&line).cloned().unwrap_or_default();
        python_import_names(&statements, names_map, stem)
    }

    pub fn names_at(
        &mut self,
        path: &str,
        line: usize,
        names_map: &FxHashMap<String, usize>,
        is_python: bool,
        stem: &str,
    ) -> Option<Vec<String>> {
        if is_python {
            self.python_names_at(path, line, names_map, stem)
        } else {
            self.script_names_at(path, line, names_map)
        }
    }
}
