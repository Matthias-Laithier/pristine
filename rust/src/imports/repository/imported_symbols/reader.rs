use rustc_hash::FxHashMap;
use serde_json::Value;

use crate::imports::edges::{FileSignature, SourceFile, read_with_stat, regular_stat, stat_signature};
use crate::imports::import_cache::ImportCache;
use crate::imports::python_statements::PythonImport;

pub const ROW_FIELDS: usize = 2;
pub type SlotRow = [Option<String>; ROW_FIELDS];

fn valid_import_slot(value: Option<&str>) -> bool {
    value.is_none_or(|value| value.is_empty() || (value.starts_with('\n') && value.ends_with('\n')))
}

fn decode_slot(value: &Value) -> Option<Option<String>> {
    match value {
        Value::Null => Some(None),
        Value::String(value) => Some(Some(value.clone())),
        _ => None,
    }
}

pub(crate) fn decode_slots(raw: &Value) -> Option<SlotRow> {
    let Value::Array(fields) = raw else {
        return None;
    };
    let [first, second] = fields.as_slice() else {
        return None;
    };
    let row = [decode_slot(first)?, decode_slot(second)?];
    valid_import_slot(row[1].as_deref()).then_some(row)
}

pub(super) fn decode_slot_vec(raw: &Value) -> Option<Vec<Option<String>>> {
    decode_slots(raw).map(|row| row.to_vec())
}

pub(crate) fn fast_slot_hit(raw: &Value, slot: usize) -> Option<(SlotRow, String)> {
    let Value::Array(fields) = raw else {
        return None;
    };
    let [first, second] = fields.as_slice() else {
        return None;
    };
    let value = fields.get(slot)?.as_str()?;
    if slot == 1 && !valid_import_slot(Some(value)) {
        return None;
    }
    let row = [first.as_str().map(str::to_string), second.as_str().map(str::to_string)];
    Some((row, value.to_string()))
}

fn matches_stem(statement: &PythonImport, stem: &str) -> bool {
    statement.names.is_empty() || statement.names.iter().any(|name| name == stem)
}

pub(super) fn python_import_names(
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
        } else if matches_stem(statement, stem) {
            return None;
        }
    }
    Some(imported)
}

type StatMap = FxHashMap<String, Option<std::fs::Metadata>>;

fn decoded_hit(hit: Option<(bool, Vec<Option<String>>)>) -> Option<SlotRow> {
    hit.and_then(|(_, decoded)| decoded.try_into().ok())
}

pub struct ImportedSymbolReader<'a> {
    pub(super) sources: &'a FxHashMap<String, SourceFile>,
    pub(super) stats: &'a StatMap,
    pub(super) python_session: &'a FxHashMap<String, Vec<PythonImport>>,
    pub(super) script_session: &'a FxHashMap<String, Vec<(String, usize)>>,
    pub(super) cache: Option<&'a mut ImportCache>,
    pub(super) entries: FxHashMap<String, (SlotRow, Option<FileSignature>)>,
    pub(super) script_encoded: FxHashMap<String, String>,
    pub(super) lines: FxHashMap<String, Vec<String>>,
    pub(super) python: FxHashMap<String, FxHashMap<usize, Vec<PythonImport>>>,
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
            meta_owned = regular_stat(path);
            meta_owned.as_ref()
        };
        let mut signature = None;
        let mut row: SlotRow = [None, None];
        if let Some(cache) = self.cache.as_deref_mut() {
            let (hit, sig) = cache.lookup(path, meta, decode_slot_vec, true);
            signature = sig.or_else(|| meta.map(stat_signature));
            if let Some(decoded) = decoded_hit(hit) {
                row = decoded;
            }
        } else if let Some(meta) = meta {
            signature = Some(stat_signature(meta));
        }
        self.entries.insert(path.to_string(), (row.clone(), signature));
        (row, signature)
    }

    fn fast_lookup(&mut self, path: &str, slot: usize) -> Option<String> {
        let meta = self.stats.get(path).and_then(Option::as_ref);
        let raw = self.cache.as_deref_mut()?.raw_hit(path, meta)?;
        if let Some((row, value)) = fast_slot_hit(&raw, slot) {
            if slot == 1 || !value.is_empty() {
                self.entries.insert(path.to_string(), (row, None));
            }
            return Some(value);
        }
        self.entry_for(path);
        None
    }

    fn load_text(&self, path: &str) -> (String, Option<FileSignature>) {
        match read_with_stat(path) {
            Some((text, signature)) => (text, Some(signature)),
            None => (self.sources[path].text().to_string(), None),
        }
    }

    fn record_read(
        &mut self,
        path: &str,
        signature: Option<FileSignature>,
        read_signature: Option<FileSignature>,
        row: &SlotRow,
    ) {
        let Some(read_signature) = read_signature else {
            return;
        };
        let encoded = vec![Value::from(row[0].clone()), Value::from(row[1].clone())];
        if let Some(cache) = self.cache.as_deref_mut() {
            cache.record(path, signature, read_signature, false, encoded);
        }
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
        let (mut row, signature) = self.entries.get(path).cloned().unwrap_or_else(|| self.entry_for(path));
        if let Some(value) = &row[slot] {
            return value.clone();
        }
        let (text, read_signature) = self.load_text(path);
        let value = compute(&text);
        row[slot] = Some(value.clone());
        self.record_read(path, signature, read_signature, &row);
        self.entries.insert(path.to_string(), (row, signature));
        value
    }
}
