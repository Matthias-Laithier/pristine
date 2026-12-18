use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::syntax::Language;

pub const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
pub const SCRIPT_LANGUAGES_SET: &[Language] = &[Language::JavaScript, Language::TypeScript, Language::Tsx];
pub const JSX_LANGUAGES: &[Language] = &[Language::JavaScript, Language::Tsx];
pub const TS_LANGUAGES: &[Language] = &[Language::TypeScript, Language::Tsx];
pub const SCRIPT_FN_KINDS: &[&str] = &["function_declaration", "arrow_function", "function_expression"];
pub const JSX_OPENING_KINDS: &[&str] = &["jsx_opening_element", "jsx_self_closing_element"];
pub const HOC_WRAPPERS: &[&str] = &["memo", "React.memo", "forwardRef", "React.forwardRef"];
pub const CLASS_HELPER_NAMES: &[&str] = &["cn", "clsx", "classNames", "classnames", "twMerge", "twJoin", "cva"];
pub const COMPARISON_OPS: &[&str] = &["==", "===", "!=", "!=="];
pub const DEFAULT_EXPORT_LABEL: &str = "<default export>";
pub static USE_HOOK_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"use[A-Z]").ok());

pub type LazySet = LazyLock<FxHashSet<&'static str>>;
pub type Names<'a> = FxHashSet<&'a str>;
pub type NodeMap<'a> = FxHashMap<usize, Node<'a>>;
pub type JsxAttrs<'text, 'tree> = FxHashMap<&'text str, Option<Node<'tree>>>;
