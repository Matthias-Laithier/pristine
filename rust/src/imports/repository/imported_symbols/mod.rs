mod names;
mod reader;

pub use reader::{ImportedSymbolReader, ROW_FIELDS, SlotRow};
#[cfg(test)]
pub(crate) use reader::{decode_slots, fast_slot_hit};

#[cfg(test)]
mod tests {
    use rustc_hash::FxHashMap;

    use super::{ImportedSymbolReader, decode_slots, fast_slot_hit};
    use crate::imports::edges::SourceFile;
    use crate::imports::repository::session::StatMap;

    #[test]
    fn imported_symbols_and_slot_validation() {
        let sources = FxHashMap::from_iter([(
            "a.ts".to_string(),
            SourceFile::new("a.ts", "import { Alpha, Beta } from './mod';\n"),
        )]);
        let python_session = FxHashMap::default();
        let script_session = FxHashMap::default();
        let stats = StatMap::default();
        let mut reader = ImportedSymbolReader::new(&sources, &stats, &python_session, &script_session, None);
        let names = FxHashMap::from_iter([("Alpha".to_string(), 1), ("Beta".to_string(), 1)]);
        assert_eq!(
            reader.script_names_at("a.ts", 1, &names),
            Some(vec!["Alpha".into(), "Beta".into()])
        );
        let raw = serde_json::json!(["a", "\n1:Alpha\n"]);
        let (row, value) = fast_slot_hit(&raw, 1).expect("hit");
        assert!(row[0].as_deref() == Some("a") && value == "\n1:Alpha\n");
        assert!(fast_slot_hit(&serde_json::json!(["a", "bad"]), 1).is_none());
        assert_eq!(
            decode_slots(&serde_json::json!([null, ""])),
            Some([None, Some(String::new())])
        );
    }
}
