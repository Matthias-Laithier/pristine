pub(crate) use crate::checks::rules::safe_1_scattered_settings::shared::{ExpiryRange, SkipRanges, TimelineEntry};
use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::LazyLock;
use tree_sitter::Node;
pub const ENV_NONE: i32 = 0;
pub const ENV_INFERRED: i32 = 1;
pub const ENV_PROVEN: i32 = 2;
pub type EnvEvents<'tree> = FxHashMap<String, Vec<TimelineEntry<i32>>>;
pub type EnvScopes<'tree> = FxHashMap<usize, (EnvEvents<'tree>, FxHashSet<String>)>;
pub type Bindings = FxHashMap<String, String>;
pub type LocalBindings = FxHashMap<usize, Bindings>;
pub(crate) type OuterState = (FxHashMap<String, i32>, FxHashSet<String>);
pub(crate) type ParamInfo<'tree> = (Option<String>, Option<String>, Option<Node<'tree>>);
pub(crate) type IfBranchPartition<'tree> = (
    Node<'tree>,
    Vec<Option<Node<'tree>>>,
    Vec<Option<Node<'tree>>>,
    Option<usize>,
);
pub(crate) type TryHandlerPartition<'tree> = (Vec<Option<Node<'tree>>>, Vec<Option<Node<'tree>>>, SkipRanges);
pub(crate) const IMPORT_OWNERS: &[&str] = &["function_definition", "lambda", "class_definition"];
pub(crate) const ENV_MAPPING_BASES: &[&str] = &["Mapping", "MutableMapping", "dict", "Dict", "_Environ"];
pub(crate) const NON_MAPPING_LITERALS: &[&str] = &[
    "string",
    "concatenated_string",
    "integer",
    "float",
    "true",
    "false",
    "list",
    "tuple",
    "set",
];
pub(crate) const WRAPPER_CALLS: &[&str] = &[
    "dict",
    "MappingProxyType",
    "types.MappingProxyType",
    "copy.copy",
    "copy.deepcopy",
];
pub(crate) const STOP_SCOPES: &[&str] = &["function_definition", "lambda", "class_definition"];
pub(crate) const BODY_EVENT_KINDS: &[&str] = &[
    "assignment",
    "augmented_assignment",
    "named_expression",
    "call",
    "for_statement",
    "with_statement",
    "function_definition",
    "class_definition",
    "import_statement",
    "import_from_statement",
];
pub(crate) const OUTER_DECL_KINDS: &[&str] = &["global_statement", "nonlocal_statement"];
pub(crate) const COMPREHENSION_KINDS: &[&str] = &[
    "list_comprehension",
    "set_comprehension",
    "dictionary_comprehension",
    "generator_expression",
];
pub(crate) const PATTERN_CONTAINERS: &[&str] = &[
    "pattern_list",
    "tuple_pattern",
    "list_pattern",
    "list_splat_pattern",
    "splat_pattern",
    "case_pattern",
    "union_pattern",
];
pub(crate) const PATTERN_PARENT_KINDS: &[&str] =
    &["case_pattern", "keyword_pattern", "union_pattern", "as_pattern_target"];
pub(crate) const ENVIRONMENT_CALLS: &[&str] = &[
    "os.environ.get",
    "os.environ.pop",
    "os.environ.setdefault",
    "os.environb.get",
    "os.environb.pop",
    "os.environb.setdefault",
    "os.getenv",
    "os.getenvb",
];
pub(crate) const DISCARDABLE_ENV_CALLS: &[&str] = &[
    "os.environ.pop",
    "os.environ.setdefault",
    "os.environb.pop",
    "os.environb.setdefault",
];
pub(crate) const WRITE_CONTAINERS: &[&str] = &[
    "expression_list",
    "pattern_list",
    "tuple_pattern",
    "list_pattern",
    "parenthesized_expression",
    "list",
    "tuple",
];
pub(crate) const SETTINGS_BASES: &[&str] = &["pydantic_settings", "pydantic.BaseSettings", "pydantic.v1.BaseSettings"];
pub(crate) const INSPECTION_BUILTINS: &[&str] = &[
    "isinstance",
    "issubclass",
    "len",
    "bool",
    "sorted",
    "list",
    "set",
    "frozenset",
    "tuple",
    "iter",
    "type",
    "id",
    "repr",
    "str",
    "hash",
    "dir",
    "vars",
    "enumerate",
    "any",
    "all",
    "dict.fromkeys",
];
pub(crate) static WRAPPER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:typing\.)?(Optional|Annotated|Union)\[(.+)]$").ok());
#[derive(Clone, Copy)]
pub(crate) struct PyFileFlags {
    pub(crate) has_pytest: bool,
    pub(crate) has_global_or_nonlocal: bool,
    pub(crate) has_update: bool,
}
impl PyFileFlags {
    pub(crate) fn from_text(text: &str) -> Self {
        Self {
            has_pytest: text.contains("pytest_"),
            has_global_or_nonlocal: text.contains("global") || text.contains("nonlocal"),
            has_update: text.contains(".update"),
        }
    }
}
