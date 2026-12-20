use std::path::Path;

use memchr::memchr;

use crate::files::paths::{python_name, python_suffix};

use super::consts::{
    BINARY_SNIFF_BYTES, IGNORE_LIST_NAME, LOCKFILE_NAMES, PROSE_AND_DATA_NAMES, PROSE_AND_DATA_SUFFIXES,
    SKIP_BINARY_FILE, SKIP_LOCKFILE, SKIP_PROSE_OR_DATA, TEXT_ONLY_BINARY_SIGNATURES,
};
use super::markers::lowered;

fn is_binary(content: &[u8]) -> bool {
    let head = &content[..content.len().min(BINARY_SNIFF_BYTES)];
    memchr(0, head).is_some()
        || TEXT_ONLY_BINARY_SIGNATURES
            .iter()
            .any(|signature| content.starts_with(signature))
}

fn is_prose_or_data(name: &str) -> bool {
    PROSE_AND_DATA_SUFFIXES.contains(lowered(python_suffix(name)).as_ref())
        || PROSE_AND_DATA_NAMES.contains(name)
        || IGNORE_LIST_NAME.is_match(name)
}

pub fn skip_reason(path: &Path, content: &[u8]) -> Option<&'static str> {
    if is_binary(content) {
        return Some(SKIP_BINARY_FILE);
    }
    let path_text = path.to_string_lossy();
    let name = python_name(&path_text);
    if LOCKFILE_NAMES.contains(name) {
        return Some(SKIP_LOCKFILE);
    }
    is_prose_or_data(name).then_some(SKIP_PROSE_OR_DATA)
}
