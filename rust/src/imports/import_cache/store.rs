use std::path::Path;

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

pub(super) fn seal(secret: &[u8], payload: &[u8]) -> String {
    blake3::keyed_hash(blake3::hash(secret).as_bytes(), payload)
        .to_hex()
        .to_string()
}

pub(super) fn read_store(path: &Path) -> (Vec<u8>, i128) {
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

pub(super) fn write_store(target: &Path, data: &[u8]) -> std::io::Result<()> {
    let parent = target.parent().unwrap_or(Path::new("."));
    let file_name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| String::from("imports"));
    let temp = parent.join(format!(".{file_name}.{}.tmp", std::process::id()));
    std::fs::write(&temp, data)?;
    std::fs::rename(&temp, target).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

pub(super) fn valid_entries(document: &Value) -> Option<Entries> {
    let Value::Object(entries) = document else {
        return None;
    };
    (entries.len() <= ENTRY_LIMIT).then(|| entries.clone())
}

fn stored_signature(raw: &Value) -> Option<FileSignature> {
    let Value::Array(fields) = raw else {
        return None;
    };
    let [dev, ino, size, mtime, ctime] = fields.as_slice() else {
        return None;
    };
    Some((
        dev.as_u64()?,
        ino.as_u64()?,
        size.as_u64()?,
        mtime.as_u64()? as i128,
        ctime.as_u64()? as i128,
    ))
}

pub(super) fn valid_payload<'a>(
    entry: Option<&'a Value>,
    meta: &std::fs::Metadata,
    cutoff_ns: i128,
) -> Option<(bool, &'a Value)> {
    let signature = stat_signature(meta);
    if cutoff_ns <= 0 || signature.3 >= cutoff_ns || signature.4 >= cutoff_ns {
        return None;
    }
    let Value::Array(fields) = entry? else {
        return None;
    };
    let [stored, generated, payload] = fields.as_slice() else {
        return None;
    };
    if stored_signature(stored)? != signature {
        return None;
    }
    Some((generated.as_bool()?, payload))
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

fn decode_python_import(item: &Value) -> Option<PythonImport> {
    let Value::Array(fields) = item else {
        return None;
    };
    let [line, level, module, Value::Array(raw_names)] = fields.as_slice() else {
        return None;
    };
    let names = raw_names
        .iter()
        .map(|name| name.as_str().map(str::to_string))
        .collect::<Option<Vec<_>>>()?;
    Some(PythonImport {
        line: usize::try_from(line.as_u64()?).ok()?,
        level: usize::try_from(level.as_u64()?).ok()?,
        module: module.as_str()?.to_string(),
        names,
    })
}

pub fn decode_python_imports(raw: &Value) -> Option<Vec<PythonImport>> {
    raw.as_array()?.iter().map(decode_python_import).collect()
}

pub fn encode_script_specifiers(specs: &[ScriptSpec]) -> Vec<Value> {
    let mut encoded = Vec::with_capacity(specs.len() * 2);
    for (specifier, line) in specs {
        encoded.extend([Value::String(specifier.clone()), Value::from(*line)]);
    }
    encoded
}

pub fn decode_script_specifiers(raw: &Value) -> Option<Vec<ScriptSpec>> {
    let (pairs, remainder) = raw.as_array()?.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|pair| Some((pair[0].as_str()?.to_string(), usize::try_from(pair[1].as_u64()?).ok()?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::{ImportCache, cache_entry};
    use super::*;
    use crate::imports::edges::regular_stat;
    use crate::imports::tests::temp_path;

    fn file_signature(path: &Path) -> FileSignature {
        stat_signature(&regular_stat(path.to_str().unwrap_or("")).expect("stat"))
    }
    #[test]
    fn codecs_roundtrip() {
        let imports = vec![
            PythonImport::bare(1, 0, "os"),
            PythonImport::new(2, 1, "pkg", ["thing"]),
        ];
        let encoded = Value::Array(encode_python_imports(&imports));
        assert_eq!(decode_python_imports(&encoded), Some(imports));
    }
    #[test]
    fn records_and_reloads_stable_entries() {
        let path = temp_path("record");
        std::fs::write(&path, "value\n").expect("write");
        let signature = file_signature(&path);
        let mut cache = ImportCache::empty(path.clone(), b"secret".to_vec());
        let path = path.to_string_lossy().into_owned();
        cache.record(&path, Some(signature), signature, false, vec![Value::from(1)]);
        let changed = (signature.0, signature.1, signature.2, signature.3 + 1, signature.4);
        cache.record(&path, Some(signature), changed, false, vec![Value::from(2)]);
        assert_eq!(cache.recorded_len(), 1);
        let _ = std::fs::remove_file(path);
        let path = temp_path("save");
        let source = temp_path("source");
        std::fs::write(&source, "import os\n").expect("source");
        let signature = file_signature(&source);
        let mut cache = ImportCache::empty(path.clone(), b"secret".to_vec());
        let encoded = encode_python_imports(&[PythonImport::bare(1, 0, "os")]);
        let source_path = source.to_string_lossy().into_owned();
        cache
            .stored
            .insert(source_path.clone(), cache_entry(signature, false, encoded.clone()));
        cache.cutoff_ns = i128::MAX;
        cache.record(&source_path, Some(signature), signature, false, encoded);
        cache.save();
        let reloaded = ImportCache::open_in(path.clone(), b"secret".to_vec()).expect("cache");
        assert_eq!(reloaded.location(), path.as_path());
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(source);
    }
}
