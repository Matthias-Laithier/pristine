mod store;

pub use store::{
    CACHE_NAME, ENTRY_FIELDS, ENTRY_LIMIT, Entries, PY_FIELDS, RACY_WINDOW_NS, SEAL_SEPARATOR, SIG_FIELDS,
    STORE_LIMIT_BYTES, ScriptSpec, decode_python_imports, decode_script_specifiers, encode_python_imports,
    encode_script_specifiers,
};

pub use crate::imports::edges::read_with_stat;

use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

use self::store::{read_store, seal, valid_entries, valid_payload, write_store};
use crate::imports::edges::{FileSignature, regular_stat, stat_signature};

pub struct ImportCache {
    pub(super) location: PathBuf,
    pub(super) secret: Vec<u8>,
    pub(super) stored: Entries,
    pub(super) cutoff_ns: i128,
    pub(super) hits: FxHashSet<String>,
    pub(super) misses: FxHashSet<String>,
    pub(super) recorded: FxHashMap<String, (FileSignature, Value)>,
}

fn cache_entry(read_sig: FileSignature, generated: bool, encoded: Vec<Value>) -> Value {
    Value::Array(vec![
        Value::Array(vec![
            Value::from(read_sig.0),
            Value::from(read_sig.1),
            Value::from(read_sig.2),
            Value::from(read_sig.3.max(0) as u64),
            Value::from(read_sig.4.max(0) as u64),
        ]),
        Value::Bool(generated),
        Value::Array(encoded),
    ])
}

fn signature_matches(path: &str, expected: &FileSignature) -> bool {
    regular_stat(path).is_some_and(|meta| stat_signature(&meta) == *expected)
}

fn stored_entries(data: &[u8], secret: &[u8]) -> Option<Entries> {
    let separator = data.iter().position(|byte| *byte == SEAL_SEPARATOR)?;
    let payload = &data[separator + 1..];
    (data.get(..separator)? == seal(secret, payload).as_bytes()).then_some(())?;
    let document = serde_json::from_slice::<Value>(payload).ok()?;
    valid_entries(&document)
}

impl ImportCache {
    pub fn open() -> Option<Self> {
        None
    }

    pub fn open_in(location: PathBuf, secret: Vec<u8>) -> Option<Self> {
        let (data, cutoff_ns) = read_store(&location);
        Some(match stored_entries(&data, &secret) {
            Some(entries) => Self::from_parts(location, secret, entries, cutoff_ns),
            None => Self::empty(location, secret),
        })
    }

    fn from_parts(location: PathBuf, secret: Vec<u8>, stored: Entries, cutoff_ns: i128) -> Self {
        Self {
            location,
            secret,
            stored,
            cutoff_ns,
            hits: FxHashSet::default(),
            misses: FxHashSet::default(),
            recorded: FxHashMap::default(),
        }
    }

    pub(super) fn empty(location: PathBuf, secret: Vec<u8>) -> Self {
        Self::from_parts(location, secret, Entries::new(), 0)
    }

    pub fn raw_hit(&mut self, path: &str, meta: Option<&std::fs::Metadata>) -> Option<Value> {
        let meta = meta?;
        let (_, payload) = valid_payload(self.stored.get(path), meta, self.cutoff_ns)?;
        self.hits.insert(path.to_string());
        Some(payload.clone())
    }

    pub fn lookup<T>(
        &mut self,
        path: &str,
        meta: Option<&std::fs::Metadata>,
        decode: impl FnOnce(&Value) -> Option<Vec<T>>,
        need_sig: bool,
    ) -> (Option<(bool, Vec<T>)>, Option<FileSignature>) {
        let Some(meta) = meta else {
            self.misses.insert(path.to_string());
            return (None, None);
        };
        let signature = stat_signature(meta);
        let Some((generated, payload)) = valid_payload(self.stored.get(path), meta, self.cutoff_ns) else {
            self.misses.insert(path.to_string());
            return (None, Some(signature));
        };
        let decoded = if generated { Some(Vec::new()) } else { decode(payload) };
        let Some(decoded) = decoded else {
            self.misses.insert(path.to_string());
            return (None, Some(signature));
        };
        self.hits.insert(path.to_string());
        (
            Some((generated, decoded)),
            if need_sig { Some(signature) } else { None },
        )
    }

    fn can_record(&self, path: &str, before: Option<FileSignature>, read_sig: FileSignature) -> bool {
        before.is_some_and(|before| {
            read_sig == before && (self.recorded.len() < ENTRY_LIMIT || self.recorded.contains_key(path))
        })
    }

    pub fn record(
        &mut self,
        path: &str,
        before: Option<FileSignature>,
        read_sig: FileSignature,
        generated: bool,
        encoded: Vec<Value>,
    ) {
        if !self.can_record(path, before, read_sig) {
            return;
        }
        let entry = cache_entry(read_sig, generated, encoded);
        self.recorded.insert(path.to_string(), (read_sig, entry));
    }

    fn recorded_entries(&self) -> Entries {
        self.recorded
            .iter()
            .filter(|(path, (expected, _))| signature_matches(path, expected))
            .map(|(path, (_, entry))| (path.clone(), entry.clone()))
            .collect()
    }

    fn should_keep_stored(&self, path: &str, entry: &Value, kept: &Entries) -> bool {
        !kept.contains_key(path)
            && matches!(entry, Value::Array(fields) if fields.len() == ENTRY_FIELDS)
            && (self.hits.contains(path) || (!self.misses.contains(path) && Path::new(path).symlink_metadata().is_ok()))
    }

    fn write_entries(&self, kept: Entries) {
        let payload = match serde_json::to_vec(&Value::Object(kept)) {
            Ok(payload) => payload,
            Err(error) => {
                eprintln!("pristine: cannot serialize import cache: {error}");
                return;
            }
        };
        let mut data = seal(&self.secret, &payload).into_bytes();
        data.push(SEAL_SEPARATOR);
        data.extend_from_slice(&payload);
        let _ = write_store(&self.location, &data);
    }

    pub fn save(&mut self) {
        if self.recorded.is_empty() {
            return;
        }
        let mut kept = self.recorded_entries();
        for (path, entry) in &self.stored {
            if kept.len() >= ENTRY_LIMIT {
                break;
            }
            if self.should_keep_stored(path, entry, &kept) {
                kept.insert(path.clone(), entry.clone());
            }
        }
        self.write_entries(kept);
    }

    pub fn location(&self) -> &Path {
        &self.location
    }

    pub fn recorded_len(&self) -> usize {
        self.recorded.len()
    }

    pub fn stored_len(&self) -> usize {
        self.stored.len()
    }
}
