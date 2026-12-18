use std::path::Path;
use std::sync::OnceLock;

use rustc_hash::FxHashMap;
use tree_sitter::Language as TsLanguage;

pub const IF_KINDS: &[&str] = &["if_statement", "if_expression"];
pub const ELSE_CONTAINERS: &[&str] = &["else_clause", "else"];
pub const CONTROL_KINDS: &[&str] = &[
    "for_statement",
    "for_in_statement",
    "for_expression",
    "while_statement",
    "while_expression",
    "loop_expression",
    "do_statement",
    "try_statement",
    "with_statement",
    "match_statement",
    "match_expression",
    "switch_statement",
];
pub const COMPREHENSION_KINDS: &[&str] = &[
    "list_comprehension",
    "set_comprehension",
    "dictionary_comprehension",
    "generator_expression",
];
pub const LEVEL_KINDS: &[&str] = &[
    "if_statement",
    "if_expression",
    "for_statement",
    "for_in_statement",
    "for_expression",
    "while_statement",
    "while_expression",
    "loop_expression",
    "do_statement",
    "try_statement",
    "with_statement",
    "match_statement",
    "match_expression",
    "switch_statement",
    "lambda",
    "arrow_function",
    "function_expression",
    "closure_expression",
    "list_comprehension",
    "set_comprehension",
    "dictionary_comprehension",
    "generator_expression",
];
pub const NAMED_FUNCTION_KINDS: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "function_item",
];
pub const ANONYMOUS_FUNCTION_KINDS: &[&str] =
    &["lambda", "arrow_function", "function_expression", "closure_expression"];
pub const FUNCTION_KINDS: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "function_item",
    "lambda",
    "arrow_function",
    "function_expression",
    "closure_expression",
];
pub const NESTED_SCOPE_KINDS: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "function_item",
    "lambda",
    "arrow_function",
    "function_expression",
    "closure_expression",
    "class_definition",
    "impl_item",
    "mod_item",
];
pub const ASYNC_KINDS: &[&str] = &[
    "function_definition",
    "for_statement",
    "with_statement",
    "function_declaration",
    "function_expression",
    "arrow_function",
    "method_definition",
    "function_item",
    "async_block",
];
pub const CALL_KINDS: &[&str] = &["call", "call_expression"];
pub const COMMENT_KINDS: &[&str] = &["comment", "line_comment", "block_comment"];
pub const DOCUMENTATION_PREFIXES: &[&str] = &["///", "//!", "/**", "/*!"];
pub const DOCSTRING_CONTAINERS: &[&str] = &["module", "block"];
pub const NAME_BINDING_KINDS: &[&str] = &[
    "variable_declarator",
    "assignment",
    "assignment_expression",
    "pair",
    "public_field_definition",
    "field_definition",
];
pub const DOCSTRING_LANGUAGES: &[Language] = &[Language::Python];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Python,
    TypeScript,
    Tsx,
    JavaScript,
    Rust,
}

impl Language {
    const EXTENSION_GROUPS: &'static [(&'static [&'static str], Self)] = &[
        (&["py", "pyi"], Self::Python),
        (&["ts", "mts", "cts"], Self::TypeScript),
        (&["tsx"], Self::Tsx),
        (&["js", "jsx", "mjs", "cjs"], Self::JavaScript),
        (&["rs"], Self::Rust),
    ];

    pub fn from_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?;
        Self::EXTENSION_GROUPS
            .iter()
            .find(|(suffixes, _)| suffixes.iter().any(|suffix| extension.eq_ignore_ascii_case(suffix)))
            .map(|(_, language)| *language)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::TypeScript => "typescript",
            Self::Tsx => "tsx",
            Self::JavaScript => "javascript",
            Self::Rust => "rust",
        }
    }

    pub const fn is_script(self) -> bool {
        matches!(self, Self::TypeScript | Self::Tsx | Self::JavaScript)
    }

    pub const fn is_rust(self) -> bool {
        matches!(self, Self::Rust)
    }

    pub fn ts_language(self) -> TsLanguage {
        match self {
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
        }
    }
}

fn kind_id_table(language: Language) -> &'static FxHashMap<String, u16> {
    static TABLES: OnceLock<[OnceLock<FxHashMap<String, u16>>; 5]> = OnceLock::new();
    TABLES.get_or_init(Default::default)[language as usize].get_or_init(|| canonical_kind_ids(language))
}

#[inline]
pub fn kind_id_for(language: Language, kind: &str) -> u16 {
    kind_id_table(language).get(kind).copied().unwrap_or(0)
}

fn canonical_kind_ids(language: Language) -> FxHashMap<String, u16> {
    let ts_language = language.ts_language();
    let count = ts_language.node_kind_count();
    let mut map = FxHashMap::with_capacity_and_hasher(count, Default::default());
    for id in 1..count {
        insert_canonical(&ts_language, &mut map, id as u16);
    }
    map
}

fn insert_canonical(ts_language: &TsLanguage, map: &mut FxHashMap<String, u16>, id: u16) {
    if !ts_language.node_kind_is_named(id) {
        return;
    }
    let Some(name) = ts_language.node_kind_for_id(id) else {
        return;
    };
    let canonical = ts_language.id_for_node_kind(name, true);
    if canonical != 0 {
        map.entry(name.to_string()).or_insert(canonical);
    }
}
