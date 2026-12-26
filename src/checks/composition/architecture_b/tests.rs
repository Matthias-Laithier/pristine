pub(crate) mod support;

use crate::checks::registry::path_checks;
use crate::checks::rules::{
    dep_12_dead_modules, dep_13_contract_strings, dep_14_fullstack_parity, dep_15_declared_deps,
};

#[test]
fn exports_all_four_checks_in_id_order() {
    let expected = [
        (&dep_12_dead_modules::CHECK, "DEP-12", "Unreachable Production Modules"),
        (&dep_13_contract_strings::CHECK, "DEP-13", "Scattered Contract Strings"),
        (
            &dep_14_fullstack_parity::CHECK,
            "DEP-14",
            "Full-Stack API and Settings Parity",
        ),
        (&dep_15_declared_deps::CHECK, "DEP-15", "Declared Package Dependencies"),
    ];
    let checks = path_checks();
    let mut positions = Vec::with_capacity(expected.len());
    for (rule, id, title) in expected {
        assert_eq!(rule.check_id, id);
        assert_eq!(rule.title, title, "{id}");
        let index = checks
            .iter()
            .position(|check| check.check_id == id)
            .unwrap_or_else(|| panic!("{id} missing from path_checks"));
        assert_eq!(checks[index].title, title, "{id}");
        positions.push(index);
    }
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn python_string_value_handles_non_ascii_escape_without_panicking() {
    use super::common::{python_string_value, strip_js_comments};
    use crate::syntax::{Language, ParsedFile};

    for (src, expected) in [("\"\\é\"", "\\é"), ("\"a\\n\\é\\x41\"", "a\n\\éA")] {
        let parsed = ParsedFile::parse("a.py".into(), Language::Python, src.into(), false).unwrap();
        let node = parsed.nodes_of(&["string"])[0];
        assert_eq!(python_string_value(&parsed.text, node).as_deref(), Some(expected));
    }
    assert_eq!(
        strip_js_comments("const s = \"//keep\"; // drop\n"),
        "const s = \"//keep\"; \n"
    );
}
