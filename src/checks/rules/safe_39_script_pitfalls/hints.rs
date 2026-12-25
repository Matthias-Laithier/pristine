use crate::syntax::{Language, ParsedFile};

pub(super) const JS_KINDS: &[&str] = &["call_expression", "new_expression", "catch_clause"];
pub(super) const TS_KINDS: &[&str] = &[
    "call_expression",
    "new_expression",
    "catch_clause",
    "enum_declaration",
    "internal_module",
    "module",
    "as_expression",
    "type_assertion",
];

pub(super) struct TextHints {
    pub(super) calls: bool,
    pub(super) promises: bool,
    pub(super) catches: bool,
    pub(super) runtime_ts: bool,
    pub(super) assertions: bool,
}

impl TextHints {
    pub(super) fn from_parsed(parsed: &ParsedFile) -> Self {
        let text = &parsed.text;
        let is_ts = matches!(parsed.language, Language::TypeScript | Language::Tsx);
        Self {
            calls: needs_calls(text),
            promises: text.contains("Promise") && text.contains("async"),
            catches: text.contains("catch"),
            runtime_ts: is_ts && (text.contains("enum") || text.contains("namespace") || text.contains("module")),
            assertions: is_ts && (text.contains("as") || text.contains('<')),
        }
    }

    pub(super) fn any(&self) -> bool {
        self.calls || self.promises || self.catches || self.runtime_ts || self.assertions
    }
}

pub(super) struct KindIds {
    pub(super) call: u16,
    pub(super) new_expr: u16,
    pub(super) catch_clause: u16,
    pub(super) enum_decl: u16,
    pub(super) internal_module: u16,
    pub(super) module: u16,
    pub(super) as_expr: u16,
    pub(super) type_assertion: u16,
}

impl KindIds {
    pub(super) fn for_language(language: Language) -> Self {
        let ts = language.ts_language();
        Self {
            call: ts.id_for_node_kind("call_expression", true),
            new_expr: ts.id_for_node_kind("new_expression", true),
            catch_clause: ts.id_for_node_kind("catch_clause", true),
            enum_decl: ts.id_for_node_kind("enum_declaration", true),
            internal_module: ts.id_for_node_kind("internal_module", true),
            module: ts.id_for_node_kind("module", true),
            as_expr: ts.id_for_node_kind("as_expression", true),
            type_assertion: ts.id_for_node_kind("type_assertion", true),
        }
    }
}

fn needs_calls(text: &str) -> bool {
    (text.contains("forEach") && text.contains("async"))
        || text.contains(".catch(")
        || text.contains("sort")
        || text.contains("reverse")
        || (text.contains("reduce") && text.contains("..."))
        || ((text.contains("test") || text.contains("exec")) && (text.contains("RegExp") || text.contains('/')))
}
