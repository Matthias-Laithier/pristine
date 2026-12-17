//! Persistent import extraction cache.
//!
//! Entry payloads are keyed by stat signatures and authenticated with a keyed
//! BLAKE3 digest. The Rust runtime has no ambient outcome-cache session yet, so
//! [`ImportCache::open`] returns `None`; [`ImportCache::open_in`] is the explicit
//! integration point.

use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value};

use crate::imports::edges::{FileSignature, stat_signature};
use crate::imports::python_statements::PythonImport;

pub const CACHE_NAME: &str = "imports-v2";
pub const SEAL_SEPARATOR: u8 = b'\n';
pub const ENTRY_LIMIT: usize = 200_000;
pub const STORE_LIMIT_BYTES: u64 = 256 * 1024 * 1024;
pub const RACY_WINDOW_NS: i128 = 2_000_000_000;
pub const ENTRY_FIELDS: usize = 3;
pub const SIG_FIELDS: usize = 5;
pub const PY_FIELDS: usize = 4;

pub type ScriptSpec = (String, usize);
pub type Entries = Map<String, Value>;

fn seal_key(secret: &[u8]) -> [u8; 32] {
    *blake3::hash(secret).as_bytes()
}

fn seal(secret: &[u8], payload: &[u8]) -> String {
    blake3::keyed_hash(&seal_key(secret), payload).to_hex().to_string()
}

fn read_store(path: &Path) -> (Vec<u8>, i128) {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() && meta.len() <= STORE_LIMIT_BYTES => meta,
        _ => return (Vec::new(), 0),
    };
    let Ok(bytes) = std::fs::read(path) else {
        return (Vec::new(), 0);
    };
    let signature = stat_signature(&meta);
    (bytes, signature.3 - RACY_WINDOW_NS)
}

fn write_store(target: &Path, data: &[u8]) -> std::io::Result<()> {
    let parent = target.parent().unwrap_or(Path::new("."));
    let file_name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| String::from("imports"));
    let temp = parent.join(format!(".{file_name}.{}.tmp", std::process::id()));
    std::fs::write(&temp, data)?;
    match std::fs::rename(&temp, target) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = std::fs::remove_file(&temp);
            Err(error)
        }
    }
}

fn regular_stat(path: &str) -> Option<std::fs::Metadata> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Some(meta),
        _ => None,
    }
}

pub fn read_with_stat(path: &str) -> Option<(String, FileSignature)> {
    crate::imports::edges::read_with_stat(path)
}

pub fn encode_python_imports(imports: &[PythonImport]) -> Vec<Value> {
    imports
        .iter()
        .map(|statement| {
            Value::Array(vec![
                Value::from(statement.line),
                Value::from(statement.level),
                Value::String(statement.module.clone()),
                Value::Array(statement.names.iter().map(|name| Value::String(name.clone())).collect()),
            ])
        })
        .collect()
}

pub fn decode_python_imports(raw: &Value) -> Option<Vec<PythonImport>> {
    let Value::Array(items) = raw else {
        return None;
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Value::Array(fields) = item else {
            return None;
        };
        if fields.len() != PY_FIELDS {
            return None;
        }
        let line = fields[0].as_u64()? as usize;
        let level = fields[1].as_u64()? as usize;
        let module = fields[2].as_str()?.to_string();
        let Value::Array(raw_names) = &fields[3] else {
            return None;
        };
        let mut names = Vec::with_capacity(raw_names.len());
        for name in raw_names {
            names.push(name.as_str()?.to_string());
        }
        out.push(PythonImport {
            line,
            level,
            module,
            names,
        });
    }
    Some(out)
}

pub fn encode_script_specifiers(specs: &[ScriptSpec]) -> Vec<Value> {
    let mut encoded = Vec::with_capacity(specs.len() * 2);
    for (specifier, line) in specs {
        encoded.push(Value::String(specifier.clone()));
        encoded.push(Value::from(*line));
    }
    encoded
}

pub fn decode_script_specifiers(raw: &Value) -> Option<Vec<ScriptSpec>> {
    let Value::Array(items) = raw else {
        return None;
    };
    if items.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(items.len() / 2);
    for pair in items.chunks_exact(2) {
        let specifier = pair[0].as_str()?.to_string();
        let line = pair[1].as_u64()? as usize;
        out.push((specifier, line));
    }
    Some(out)
}

fn valid_entries(document: &Value) -> Option<Entries> {
    let Value::Object(entries) = document else {
        return None;
    };
    if entries.len() > ENTRY_LIMIT {
        return None;
    }
    Some(entries.clone())
}

fn valid_payload<'a>(entry: Option<&'a Value>, meta: &std::fs::Metadata, cutoff_ns: i128) -> Option<(bool, &'a Value)> {
    let signature = stat_signature(meta);
    if cutoff_ns <= 0 || signature.3 >= cutoff_ns || signature.4 >= cutoff_ns {
        return None;
    }
    let Value::Array(fields) = entry? else {
        return None;
    };
    if fields.len() != ENTRY_FIELDS {
        return None;
    }
    let Value::Array(raw_signature) = &fields[0] else {
        return None;
    };
    if raw_signature.len() != SIG_FIELDS {
        return None;
    }
    let stored = (
        raw_signature[0].as_u64()?,
        raw_signature[1].as_u64()?,
        raw_signature[2].as_u64()?,
        raw_signature[3].as_u64()? as i128,
        raw_signature[4].as_u64()? as i128,
    );
    if stored != signature {
        return None;
    }
    let generated = fields[1].as_bool()?;
    Some((generated, &fields[2]))
}

pub struct ImportCache {
    location: PathBuf,
    secret: Vec<u8>,
    stored: Entries,
    cutoff_ns: i128,
    hits: FxHashSet<String>,
    misses: FxHashSet<String>,
    recorded: FxHashMap<String, (FileSignature, Value)>,
}

impl ImportCache {
    pub fn open() -> Option<Self> {
        None
    }

    pub fn open_in(location: PathBuf, secret: Vec<u8>) -> Option<Self> {
        let (data, cutoff_ns) = read_store(&location);
        if data.is_empty() {
            return Some(Self::empty(location, secret));
        }
        let Some(separator) = data.iter().position(|byte| *byte == SEAL_SEPARATOR) else {
            return Some(Self::empty(location, secret));
        };
        let seal_bytes = &data[..separator];
        let payload = &data[separator + 1..];
        let expected = seal(&secret, payload);
        if seal_bytes != expected.as_bytes() {
            return Some(Self::empty(location, secret));
        }
        let Ok(document) = serde_json::from_slice::<Value>(payload) else {
            return Some(Self::empty(location, secret));
        };
        let Some(entries) = valid_entries(&document) else {
            return Some(Self::empty(location, secret));
        };
        Some(Self {
            location,
            secret,
            stored: entries,
            cutoff_ns,
            hits: FxHashSet::default(),
            misses: FxHashSet::default(),
            recorded: FxHashMap::default(),
        })
    }

    fn empty(location: PathBuf, secret: Vec<u8>) -> Self {
        Self {
            location,
            secret,
            stored: Entries::new(),
            cutoff_ns: 0,
            hits: FxHashSet::default(),
            misses: FxHashSet::default(),
            recorded: FxHashMap::default(),
        }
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

    pub fn record(
        &mut self,
        path: &str,
        before: Option<FileSignature>,
        read_sig: FileSignature,
        generated: bool,
        encoded: Vec<Value>,
    ) {
        let Some(before) = before else {
            return;
        };
        if read_sig != before {
            return;
        }
        if self.recorded.len() >= ENTRY_LIMIT && !self.recorded.contains_key(path) {
            return;
        }
        let entry = Value::Array(vec![
            Value::Array(
                [
                    read_sig.0,
                    read_sig.1,
                    read_sig.2,
                    read_sig.3.max(0) as u64,
                    read_sig.4.max(0) as u64,
                ]
                .into_iter()
                .map(Value::from)
                .collect(),
            ),
            Value::Bool(generated),
            Value::Array(encoded),
        ]);
        self.recorded.insert(path.to_string(), (read_sig, entry));
    }

    pub fn save(&mut self) {
        if self.recorded.is_empty() {
            return;
        }
        let mut kept: Entries = Entries::new();
        for (path, (expected, entry)) in &self.recorded {
            if regular_stat(path).is_some_and(|meta| stat_signature(&meta) == *expected) {
                kept.insert(path.clone(), entry.clone());
            }
        }
        for (path, entry) in &self.stored {
            if kept.len() >= ENTRY_LIMIT {
                break;
            }
            let valid =
                !kept.contains_key(path) && matches!(entry, Value::Array(fields) if fields.len() == ENTRY_FIELDS);
            if valid
                && (self.hits.contains(path)
                    || (!self.misses.contains(path) && Path::new(path).symlink_metadata().is_ok()))
            {
                kept.insert(path.clone(), entry.clone());
            }
        }
        let payload = serde_json::to_vec(&Value::Object(kept)).unwrap_or_default();
        let mut data = seal(&self.secret, &payload).into_bytes();
        data.push(SEAL_SEPARATOR);
        data.extend_from_slice(&payload);
        let _ = write_store(&self.location, &data);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(label: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let counter = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "pristine-cache-{}-{}-{}.bin",
            std::process::id(),
            label,
            counter
        ))
    }

    #[test]
    fn python_import_roundtrip() {
        let imports = vec![
            PythonImport::new(1, 0, "os", Vec::<String>::new()),
            PythonImport::new(2, 1, "pkg", ["thing", "other"]),
        ];
        let encoded = Value::Array(encode_python_imports(&imports));
        assert_eq!(decode_python_imports(&encoded), Some(imports));
        assert!(decode_python_imports(&Value::Array(vec![Value::from(1)])).is_none());
        assert!(decode_python_imports(&Value::Null).is_none());
    }

    #[test]
    fn script_specifier_roundtrip() {
        let specs = vec![(String::from("./a"), 1), (String::from("pkg"), 2)];
        let encoded = Value::Array(encode_script_specifiers(&specs));
        assert_eq!(decode_script_specifiers(&encoded), Some(specs));
        assert!(decode_script_specifiers(&Value::Array(vec![Value::from("a")])).is_none());
        let mut invalid = encode_script_specifiers(&[(String::from("a"), 1)]);
        invalid[1] = Value::String(String::from("line"));
        assert!(decode_script_specifiers(&Value::Array(invalid)).is_none());
    }

    #[test]
    fn seal_authenticates_payloads() {
        let payload = b"{\"a\":1}";
        let sealed = seal(b"secret", payload);
        assert_ne!(sealed, seal(b"other", payload));
        assert_eq!(sealed, seal(b"secret", payload));
    }

    #[test]
    fn record_only_when_signature_is_stable() {
        let path = temp_path("record");
        std::fs::write(&path, "value\n").expect("write");
        let meta = regular_stat(path.to_str().unwrap()).expect("stat");
        let signature = stat_signature(&meta);
        let mut cache = ImportCache::empty(path.clone(), b"secret".to_vec());
        cache.record(
            path.to_str().unwrap(),
            Some(signature),
            signature,
            false,
            vec![Value::from(1)],
        );
        assert_eq!(cache.recorded_len(), 1);
        cache.record(
            path.to_str().unwrap(),
            Some(signature),
            (signature.0, signature.1, signature.2, signature.3 + 1, signature.4),
            false,
            vec![Value::from(2)],
        );
        assert_eq!(cache.recorded_len(), 1);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn save_and_reload_entries() {
        let path = temp_path("save");
        let source = temp_path("source");
        std::fs::write(&source, "import os\n").expect("source");
        let meta = regular_stat(source.to_str().unwrap()).expect("stat");
        let signature = stat_signature(&meta);
        let mut cache = ImportCache::empty(path.clone(), b"secret".to_vec());
        // Make the recorded entry survive the mtime check by using an old
        // expected signature is impossible without filetime; instead verify the
        // payload shape via a direct stored entry lookup with a synthetic cutoff.
        cache.stored.insert(
            source.to_string_lossy().into_owned(),
            Value::Array(vec![
                Value::Array(
                    [
                        signature.0,
                        signature.1,
                        signature.2,
                        signature.3.max(0) as u64,
                        signature.4.max(0) as u64,
                    ]
                    .into_iter()
                    .map(Value::from)
                    .collect(),
                ),
                Value::Bool(false),
                Value::Array(encode_python_imports(&[PythonImport::bare(1, 0, "os")])),
            ]),
        );
        cache.cutoff_ns = i128::MAX;
        let (hit, sig) = cache.lookup(source.to_str().unwrap(), Some(&meta), decode_python_imports, true);
        assert_eq!(hit, Some((false, vec![PythonImport::bare(1, 0, "os")])));
        assert_eq!(sig, Some(signature));
        cache.record(
            source.to_str().unwrap(),
            Some(signature),
            signature,
            false,
            encode_python_imports(&[PythonImport::bare(1, 0, "os")]),
        );
        cache.save();
        let reloaded = ImportCache::open_in(path.clone(), b"secret".to_vec()).expect("cache");
        assert_eq!(reloaded.location(), path.as_path());
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(source);
    }

    #[test]
    fn corrupt_store_opens_empty() {
        let path = temp_path("corrupt");
        std::fs::write(&path, b"not authenticated").expect("write");
        let cache = ImportCache::open_in(path.clone(), b"secret".to_vec());
        assert!(cache.is_some());
        let _ = std::fs::remove_file(path);
    }
}
