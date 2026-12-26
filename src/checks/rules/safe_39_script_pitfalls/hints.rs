use crate::syntax::{Language, ParsedFile, kind_id_for};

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
        Self {
            call: kind_id_for(language, "call_expression"),
            new_expr: kind_id_for(language, "new_expression"),
            catch_clause: kind_id_for(language, "catch_clause"),
            enum_decl: kind_id_for(language, "enum_declaration"),
            internal_module: kind_id_for(language, "internal_module"),
            module: kind_id_for(language, "module"),
            as_expr: kind_id_for(language, "as_expression"),
            type_assertion: kind_id_for(language, "type_assertion"),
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
