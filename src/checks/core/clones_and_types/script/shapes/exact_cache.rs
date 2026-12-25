use std::cell::RefCell;

use tree_sitter::Node;

use super::build::ShapeTable;
use super::exact::serialize_body_key;

type SpanKey = ((u32, u32), String);

thread_local! {
    static EXACT_KEYS: RefCell<Option<(usize, u64, Vec<SpanKey>)>> = const { RefCell::new(None) };
}

pub fn content_fingerprint(content: &[u8]) -> u64 {
    blake3::hash(content).as_bytes()[..8]
        .try_into()
        .map(u64::from_le_bytes)
        .unwrap_or_default()
}

pub fn remember_exact_key(table: &ShapeTable, fingerprint: u64, span: (u32, u32), key: String) {
    let address = std::ptr::from_ref(table) as usize;
    EXACT_KEYS.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entry = cache.get_or_insert_with(|| (address, fingerprint, Vec::new()));
        if entry.0 != address || entry.1 != fingerprint {
            *entry = (address, fingerprint, Vec::new());
        }
        entry.2.push((span, key));
    });
}

pub fn exact_body_key(body: Node<'_>, content: &[u8], table: &ShapeTable, fingerprint: u64) -> String {
    let span = (body.start_byte() as u32, body.end_byte() as u32);
    let address = std::ptr::from_ref(table) as usize;
    let cached = EXACT_KEYS.with(|cache| {
        let cache = cache.borrow();
        let (cached_table, cached_fingerprint, keys) = cache.as_ref()?;
        if *cached_table != address || *cached_fingerprint != fingerprint {
            return None;
        }
        keys.iter()
            .find(|(cached_span, _)| *cached_span == span)
            .map(|(_, key)| key.clone())
    });
    cached.unwrap_or_else(|| serialize_body_key(body, content, table))
}
