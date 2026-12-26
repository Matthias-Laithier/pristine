use tree_sitter::Node;

use super::imports::script_import_map;
use super::{DEFAULT, NAMESPACE};
use crate::syntax::ParsedFile;
use crate::syntax::fields::{child_by_field_id, field_ids};

const NUMBER_CONVERSIONS: &[&str] = &["Number", "parseInt", "parseFloat"];
const DEFAULT_OBJECT_PACKAGES: &[&str] = &["dompurify", "isomorphic-dompurify", "lodash", "he"];
const ESCAPING_EXPORTS: &[(&str, &str)] = &[
    ("dompurify", "sanitize"),
    ("isomorphic-dompurify", "sanitize"),
    ("sanitize-html", DEFAULT),
    ("escape-html", DEFAULT),
    ("lodash", "escape"),
    ("lodash-es", "escape"),
    ("lodash/escape", DEFAULT),
    ("he", "escape"),
    ("he", "encode"),
];

fn may_import_escaping_api(text: &str) -> bool {
    const PACKAGES: &[&str] = &[
        "dompurify",
        "sanitize-html",
        "escape-html",
        "lodash",
        "\"he\"",
        "'he'",
        "`he`",
    ];
    PACKAGES.iter().any(|needle| text.contains(needle))
}

fn is_escaping_import_call(parsed: &ParsedFile, function: Node<'_>, property: &str) -> bool {
    if !may_import_escaping_api(&parsed.text) {
        return false;
    }
    let imports = script_import_map(parsed);
    if function.kind() == "identifier" {
        let name = parsed.text_of(Some(function)).unwrap_or("");
        return imports
            .get(name)
            .is_some_and(|(source, member)| ESCAPING_EXPORTS.contains(&(source.as_str(), member.as_str())));
    }
    let object = parsed
        .text_of(child_by_field_id(function, field_ids(parsed.language).object))
        .unwrap_or("");
    let Some((source, imported)) = imports.get(object) else {
        return false;
    };
    let is_object =
        imported == NAMESPACE || (imported == DEFAULT && DEFAULT_OBJECT_PACKAGES.contains(&source.as_str()));
    is_object && ESCAPING_EXPORTS.contains(&(source.as_str(), property))
}

pub(super) fn is_escaping_api(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = child_by_field_id(call, field_ids(parsed.language).function) else {
        return false;
    };
    if NUMBER_CONVERSIONS.contains(&parsed.text_of(Some(function)).unwrap_or("")) {
        return true;
    }
    let property = parsed
        .text_of(child_by_field_id(function, field_ids(parsed.language).property))
        .unwrap_or("");
    if function.kind() == "member_expression" && !["sanitize", "escape", "encode", DEFAULT].contains(&property) {
        return false;
    }
    is_escaping_import_call(parsed, function, property)
}
