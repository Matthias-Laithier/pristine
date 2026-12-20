use crate::checks::boundaries::frontend_b::common::{
    JsxAttrs, ScriptContext, check_finding, is_static_template, jsx_attributes, tag_name, text, trim_quotes,
};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;
use tree_sitter::Node;

use super::{CHECK_ID, LINK_FIX, STATIC_FILE_SUFFIXES};

fn static_string_attr<'a>(parsed: &'a ParsedFile, value: Option<Node<'a>>) -> Option<&'a str> {
    let value = value?;
    let inner = if value.kind() == "jsx_expression" && value.named_child_count() == 1 {
        value.named_child(0).unwrap_or(value)
    } else {
        value
    };
    match inner.kind() {
        "string" => Some(trim_quotes(text(parsed, Some(inner)))),
        "template_string" if value.kind() == "jsx_expression" && is_static_template(inner) => {
            Some(text(parsed, Some(inner)).trim_matches('`'))
        }
        _ => None,
    }
}

fn flagged_href<'a>(parsed: &'a ParsedFile, attrs: &JsxAttrs<'a, 'a>) -> Option<&'a str> {
    let href = static_string_attr(parsed, attrs.get("href").copied().flatten())?;
    if !href.starts_with('/') || href.starts_with("//") || href.starts_with("/api/") {
        return None;
    }
    let path = href.split(['?', '#']).next().unwrap_or(href).to_lowercase();
    if STATIC_FILE_SUFFIXES.iter().any(|suffix| path.ends_with(suffix)) || attrs.contains_key("download") {
        return None;
    }
    let target = static_string_attr(parsed, attrs.get("target").copied().flatten())
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let external = static_string_attr(parsed, attrs.get("rel").copied().flatten())
        .unwrap_or("")
        .to_lowercase();
    if target == "_blank" || external.split_whitespace().any(|token| token == "external") {
        return None;
    }
    Some(href)
}

pub(super) fn anchor_findings<'a>(cx: &ScriptContext<'a>) -> Vec<Finding> {
    let parsed = cx.parsed;
    cx.jsx_openings()
        .iter()
        .filter(|element| tag_name(parsed, **element) == "a")
        .filter_map(|element| {
            let attrs = jsx_attributes(parsed, *element);
            flagged_href(parsed, &attrs).map(|href| {
                check_finding!(
                    parsed,
                    *element,
                    Severity::Error,
                    format!("internal anchor href='{href}'; {LINK_FIX}")
                )
            })
        })
        .collect()
}
