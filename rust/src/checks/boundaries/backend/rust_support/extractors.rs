use tree_sitter::Node;

use super::{compact, path_matches};
use crate::syntax::ParsedFile;

const GENERIC_EXTRACTORS: &[&str] = &["State", "Json", "Path", "Query"];
const AXUM_GENERIC_EXTRACTORS: &[&str] = &["Extension", "ConnectInfo", "Form", "TypedHeader"];

pub(super) fn has_extractor_param(parsed: &ParsedFile, parameters: Node<'_>, axum: bool, actix: bool) -> bool {
    let mut cursor = parameters.walk();
    parameters
        .named_children(&mut cursor)
        .filter(|param| param.kind() == "parameter")
        .filter_map(|param| param.child_by_field_name("type"))
        .any(|ty| is_extractor_type(parsed, ty, axum, actix))
}

fn unwrap_extractor_type<'tree>(parsed: &ParsedFile, mut ty: Node<'tree>) -> Node<'tree> {
    while ty.kind() == "reference_type" {
        let Some(inner) = ty.child_by_field_name("type") else {
            break;
        };
        ty = inner;
    }
    if ty.kind() != "generic_type" {
        return ty;
    }
    let base = compact(parsed, ty.child_by_field_name("type"));
    let leaf = base.trim_start_matches("::").rsplit("::").next().unwrap_or("");
    if !matches!(leaf, "Option" | "Result") {
        return ty;
    }
    ty.child_by_field_name("type_arguments")
        .and_then(|args| {
            let mut cursor = args.walk();
            args.named_children(&mut cursor).next()
        })
        .map(|inner| unwrap_extractor_type(parsed, inner))
        .unwrap_or(ty)
}

fn is_extractor_type(parsed: &ParsedFile, ty: Node<'_>, axum: bool, actix: bool) -> bool {
    let ty = unwrap_extractor_type(parsed, ty);
    if ty.kind() == "generic_type" {
        let raw = compact(parsed, ty.child_by_field_name("type"));
        let base = raw.trim_start_matches("::");
        let leaf = base.rsplit("::").next().unwrap_or(base);
        return base.starts_with("axum::extract::")
            || GENERIC_EXTRACTORS.contains(&leaf)
            || path_matches(base, "web::Data")
            || path_matches(base, "web::Form")
            || (axum && AXUM_GENERIC_EXTRACTORS.contains(&leaf))
            || (actix && leaf == "Data");
    }
    if matches!(ty.kind(), "type_identifier" | "scoped_type_identifier") {
        let raw = compact(parsed, Some(ty));
        let base = raw.trim_start_matches("::");
        let leaf = base.rsplit("::").next().unwrap_or(base);
        return base.starts_with("axum::extract::")
            || leaf == "HttpRequest"
            || path_matches(base, "web::Payload")
            || (axum && leaf == "Multipart");
    }
    false
}
