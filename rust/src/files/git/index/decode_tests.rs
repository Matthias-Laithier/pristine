use super::*;

fn index_entry(path: &str) -> Vec<u8> {
    let mut entry = vec![0u8; INDEX_ENTRY_BYTES];
    entry.extend_from_slice(path.as_bytes());
    entry.push(0);
    let padding = (INDEX_ALIGNMENT - (entry.len() % INDEX_ALIGNMENT)) % INDEX_ALIGNMENT;
    entry.extend(std::iter::repeat_n(0u8, padding));
    entry
}

fn seal(bytes: &mut Vec<u8>) {
    bytes.extend_from_slice(b"deadbeefdeadbeefdead");
}

fn index_bytes(version: u32, entries: &[&str]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&INDEX_SIGNATURE);
    bytes.extend_from_slice(&version.to_be_bytes());
    bytes.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    for entry in entries {
        bytes.extend_from_slice(&index_entry(entry));
    }
    seal(&mut bytes);
    bytes
}

#[test]
fn index_versions_two_and_three_decode_entries() {
    let bytes = index_bytes(2, &["a.py", "dir/b.py"]);
    assert_eq!(
        parse_index(&bytes),
        Some(vec!["a.py".to_string(), "dir/b.py".to_string()])
    );
    let bytes = index_bytes(3, &["a.py"]);
    assert_eq!(parse_index(&bytes), Some(vec!["a.py".to_string()]));
}

#[test]
fn version_four_prefix_compression_is_decoded() {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&INDEX_SIGNATURE);
    bytes.extend_from_slice(&4u32.to_be_bytes());
    bytes.extend_from_slice(&2u32.to_be_bytes());
    for (strip, suffix) in [(0u8, "dir/one.py"), (6, "two.py")] {
        let mut entry = vec![0u8; INDEX_ENTRY_BYTES];
        entry.push(strip);
        entry.extend_from_slice(suffix.as_bytes());
        entry.push(0);
        bytes.extend_from_slice(&entry);
    }
    seal(&mut bytes);
    assert_eq!(
        parse_index(&bytes),
        Some(vec!["dir/one.py".to_string(), "dir/two.py".to_string()])
    );
}

#[test]
fn unsupported_formats_and_extensions_are_rejected() {
    assert_eq!(parse_index(b""), None);
    assert_eq!(parse_index(b"NOPE00000000"), None);
    let mut bytes = index_bytes(2, &["a.py"]);
    bytes[4..8].copy_from_slice(&5u32.to_be_bytes());
    assert_eq!(parse_index(&bytes), None);

    let mut bytes = index_bytes(2, &["a.py"]);
    let trailer = bytes.split_off(bytes.len() - INDEX_TRAILER_BYTES);
    bytes.extend_from_slice(b"sdir");
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend(trailer);
    assert_eq!(parse_index(&bytes), None);

    let mut bytes = index_bytes(2, &["a.py"]);
    let trailer = bytes.split_off(bytes.len() - INDEX_TRAILER_BYTES);
    bytes.extend_from_slice(b"TREE");
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend(trailer);
    assert_eq!(parse_index(&bytes), Some(vec!["a.py".to_string()]));

    let mut truncated = index_bytes(2, &["a.py"]);
    truncated.truncate(truncated.len() - INDEX_TRAILER_BYTES);
    assert_eq!(parse_index(&truncated), None, "a missing trailer is not an index");
}
