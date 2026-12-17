//! Resolve symbols imported on a specific source line, with a small persistent
//! slot cache for the expensive script/Python extraction paths.

use rustc_hash::FxHashMap;

use crate::imports::edges::{FileSignature, SourceFile, read_with_stat, stat_signature};
use crate::imports::import_cache::ImportCache;
use crate::imports::python_statements::{PythonImport, python_imports};
use crate::imports::repository::session::StatMap;
use crate::imports::script_imports::specifiers::{encode_script_named_imports, script_named_at};
use serde_json::Value;

pub const ROW_FIELDS: usize = 2;
pub type SlotRow = [Option<String>; ROW_FIELDS];

fn valid_import_slot(value: Option<&str>) -> bool {
    match value {
        None => true,
        Some(value) => value.is_empty() || (value.starts_with('\n') && value.ends_with('\n')),
    }
}

fn decode_slots(raw: &Value) -> Option<SlotRow> {
    let Value::Array(fields) = raw else {
        return None;
    };
    if fields.len() != ROW_FIELDS {
        return None;
    }
    let first = match &fields[0] {
        Value::Null => None,
        Value::String(value) => Some(value.clone()),
        _ => return None,
    };
    let second = match &fields[1] {
        Value::Null => None,
        Value::String(value) => Some(value.clone()),
        _ => return None,
    };
    if !valid_import_slot(second.as_deref()) {
        return None;
    }
    Some([first, second])
}

fn decode_slot_vec(raw: &Value) -> Option<Vec<Option<String>>> {
    decode_slots(raw).map(|row| row.to_vec())
}

fn fast_slot_hit(raw: &Value, slot: usize) -> Option<(SlotRow, String)> {
    let Value::Array(fields) = raw else {
        return None;
    };
    if fields.len() != ROW_FIELDS {
        return None;
    }
    let Value::String(value) = &fields[slot] else {
        return None;
    };
    if slot == 1 && !valid_import_slot(Some(value)) {
        return None;
    }
    let row = [
        fields[0].as_str().map(str::to_string),
        fields[1].as_str().map(str::to_string),
    ];
    Some((row, value.clone()))
}

fn python_import_names(
    statements: &[PythonImport],
    names_map: &FxHashMap<String, usize>,
    stem: &str,
) -> Option<Vec<String>> {
    let mut imported = Vec::new();
    for statement in statements {
        let matched: Vec<String> = statement
            .names
            .iter()
            .filter(|name| names_map.contains_key(*name))
            .cloned()
            .collect();
        if !matched.is_empty() {
            imported.extend(matched);
        } else if statement.names.is_empty() || statement.names.iter().any(|name| name == stem) {
            return None;
        }
    }
    Some(imported)
}

pub struct ImportedSymbolReader<'a> {
    sources: &'a FxHashMap<String, SourceFile>,
    stats: &'a StatMap,
    python_session: &'a FxHashMap<String, Vec<PythonImport>>,
    script_session: &'a FxHashMap<String, Vec<(String, usize)>>,
    cache: Option<&'a mut ImportCache>,
    entries: FxHashMap<String, (SlotRow, Option<FileSignature>)>,
    script_encoded: FxHashMap<String, String>,
    lines: FxHashMap<String, Vec<String>>,
    python: FxHashMap<String, FxHashMap<usize, Vec<PythonImport>>>,
}

impl<'a> ImportedSymbolReader<'a> {
    pub fn new(
        sources: &'a FxHashMap<String, SourceFile>,
        stats: &'a StatMap,
        python_session: &'a FxHashMap<String, Vec<PythonImport>>,
        script_session: &'a FxHashMap<String, Vec<(String, usize)>>,
        cache: Option<&'a mut ImportCache>,
    ) -> Self {
        Self {
            sources,
            stats,
            python_session,
            script_session,
            cache,
            entries: FxHashMap::default(),
            script_encoded: FxHashMap::default(),
            lines: FxHashMap::default(),
            python: FxHashMap::default(),
        }
    }

    fn entry_for(&mut self, path: &str) -> (SlotRow, Option<FileSignature>) {
        let meta_owned;
        let meta = if self.stats.contains_key(path) {
            self.stats.get(path).and_then(Option::as_ref)
        } else {
            meta_owned = std::fs::symlink_metadata(path)
                .ok()
                .filter(|meta| meta.file_type().is_file());
            meta_owned.as_ref()
        };
        let mut signature = None;
        let mut row: SlotRow = [None, None];
        if let Some(cache) = self.cache.as_deref_mut() {
            let (hit, sig) = cache.lookup(path, meta, decode_slot_vec, true);
            signature = sig.or_else(|| meta.map(stat_signature));
            if let Some((_, decoded)) = hit {
                if decoded.len() == ROW_FIELDS {
                    row = [decoded[0].clone(), decoded[1].clone()];
                }
            }
        } else if let Some(meta) = meta {
            signature = Some(stat_signature(meta));
        }
        self.entries.insert(path.to_string(), (row.clone(), signature));
        (row, signature)
    }

    fn fast_lookup(&mut self, path: &str, slot: usize) -> Option<String> {
        let meta = self.stats.get(path).and_then(Option::as_ref);
        let raw = {
            let cache = self.cache.as_deref_mut()?;
            cache.raw_hit(path, meta)?
        };
        if let Some((row, value)) = fast_slot_hit(&raw, slot) {
            if slot == 1 || !value.is_empty() {
                self.entries.insert(path.to_string(), (row, None));
            }
            return Some(value);
        }
        self.entry_for(path);
        None
    }

    pub fn slot_value(&mut self, path: &str, slot: usize, compute: impl FnOnce(&str) -> String) -> String {
        if self.cache.is_none() {
            return compute(self.sources[path].text());
        }
        if !self.entries.contains_key(path) {
            if let Some(value) = self.fast_lookup(path, slot) {
                return value;
            }
        }
        let existing = self.entries.get(path).cloned();
        let (mut row, signature) = match existing {
            Some(entry) => entry,
            None => self.entry_for(path),
        };
        if let Some(value) = &row[slot] {
            return value.clone();
        }
        let loaded = read_with_stat(path);
        let (text, read_signature) = match loaded {
            Some((text, signature)) => (text, Some(signature)),
            None => (self.sources[path].text().to_string(), None),
        };
        let value = compute(&text);
        row[slot] = Some(value.clone());
        if let Some(read_signature) = read_signature {
            let encoded = vec![
                row[0].clone().map(Value::String).unwrap_or(Value::Null),
                row[1].clone().map(Value::String).unwrap_or(Value::Null),
            ];
            if let Some(cache) = self.cache.as_deref_mut() {
                cache.record(path, signature, read_signature, false, encoded);
            }
        }
        self.entries.insert(path.to_string(), (row, signature));
        value
    }

    pub fn script_names_at(
        &mut self,
        path: &str,
        line: usize,
        names_map: &FxHashMap<String, usize>,
    ) -> Option<Vec<String>> {
        if self.cache.is_none() {
            if !self.lines.contains_key(path) {
                let lines: Vec<String> = self.sources[path].text().lines().map(str::to_string).collect();
                self.lines.insert(path.to_string(), lines);
            }
            let names = script_named_at(&self.lines[path], line)?;
            return Some(names.into_iter().filter(|name| names_map.contains_key(name)).collect());
        }
        if !self.script_encoded.contains_key(path) {
            let specs = self.script_session.get(path).cloned();
            let encoded = self.slot_value(path, 1, |text| encode_script_named_imports(text, specs.as_deref()));
            self.script_encoded.insert(path.to_string(), encoded);
        }
        let encoded = &self.script_encoded[path];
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

#[cfg(test)]
mod tests {
    use super::*;

    fn map(names: &[&str]) -> FxHashMap<String, usize> {
        names.iter().map(|name| (name.to_string(), 1)).collect()
    }

    fn sources(pairs: &[(&str, &str)]) -> FxHashMap<String, SourceFile> {
        pairs
            .iter()
            .map(|(path, text)| (path.to_string(), SourceFile::new(*path, *text)))
            .collect()
    }

    #[test]
    fn python_names_group_by_line_and_stop_on_whole_module_import() {
        let sources = sources(&[("a.py", "from pkg import first, second\nfrom other import third\n")]);
        let python_session = FxHashMap::default();
        let script_session = FxHashMap::default();
        let stats = StatMap::default();
        let mut reader = ImportedSymbolReader::new(&sources, &stats, &python_session, &script_session, None);
        let names = map(&["first", "second", "third"]);
        assert_eq!(
            reader.python_names_at("a.py", 1, &names, "a"),
            Some(vec!["first".to_string(), "second".to_string()])
        );
        assert_eq!(
            reader.python_names_at("a.py", 2, &names, "a"),
            Some(vec!["third".to_string()])
        );
        assert_eq!(
            reader.python_names_at("a.py", 1, &map(&["missing"]), "a"),
            Some(Vec::new())
        );
    }

    #[test]
    fn python_whole_module_import_returns_none() {
        let sources = sources(&[("a.py", "import pkg.helper\n")]);
        let python_session = FxHashMap::default();
        let script_session = FxHashMap::default();
        let stats = StatMap::default();
        let mut reader = ImportedSymbolReader::new(&sources, &stats, &python_session, &script_session, None);
        assert_eq!(reader.python_names_at("a.py", 1, &map(&["helper"]), "a"), None);
    }

    #[test]
    fn script_names_at_filters_named_imports() {
        let sources = sources(&[
            ("a.ts", "import { Alpha, Beta } from './mod';\n"),
            ("b.ts", "import './side';\n"),
        ]);
        let python_session = FxHashMap::default();
        let script_session = FxHashMap::default();
        let stats = StatMap::default();
        let mut reader = ImportedSymbolReader::new(&sources, &stats, &python_session, &script_session, None);
        assert_eq!(
            reader.script_names_at("a.ts", 1, &map(&["Alpha", "Beta"])),
            Some(vec!["Alpha".to_string(), "Beta".to_string()])
        );
        assert_eq!(reader.script_names_at("a.ts", 1, &map(&["Missing"])), Some(Vec::new()));
    }

    #[test]
    fn slot_value_without_cache_reads_source_text() {
        let sources = sources(&[("a.ts", "import { Alpha } from './mod';\n")]);
        let python_session = FxHashMap::default();
        let script_session = FxHashMap::default();
        let stats = StatMap::default();
        let mut reader = ImportedSymbolReader::new(&sources, &stats, &python_session, &script_session, None);
        let encoded = reader.slot_value("a.ts", 1, |text| encode_script_named_imports(text, None));
        assert!(encoded.contains("1:Alpha"));
    }

    #[test]
    fn fast_slot_hit_validates_shapes() {
        let raw = serde_json::json!(["a", "\n1:Alpha\n"]);
        let (row, value) = fast_slot_hit(&raw, 1).expect("hit");
        assert_eq!(row[0].as_deref(), Some("a"));
        assert_eq!(value, "\n1:Alpha\n");
        let invalid = serde_json::json!(["a", "not-newline-delimited"]);
        assert!(fast_slot_hit(&invalid, 1).is_none());
        assert!(fast_slot_hit(&serde_json::json!(["a"]), 0).is_none());
    }

    #[test]
    fn decode_slots_validates_import_slots() {
        assert_eq!(
            decode_slots(&serde_json::json!([null, ""])),
            Some([None, Some(String::new())])
        );
        assert!(decode_slots(&serde_json::json!(["a", "bad"])).is_none());
        assert!(decode_slots(&serde_json::json!([1, ""])).is_none());
    }
}
