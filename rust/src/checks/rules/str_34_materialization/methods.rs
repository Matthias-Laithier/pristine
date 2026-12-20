pub(super) const TO_VEC_READ_ZERO_ARG: &[&str] = &["iter", "len", "is_empty"];
pub(super) const LAZY_SINGLE_PASS_ADAPTERS: &[&str] = &[
    "map",
    "filter",
    "filter_map",
    "flat_map",
    "take",
    "skip",
    "enumerate",
    "zip",
    "chain",
    "cloned",
    "copied",
    "inspect",
    "flatten",
    "fuse",
    "step_by",
    "peekable",
];
pub(super) const TERMINAL_SINGLE_PASS_CONSUMERS: &[&str] = &[
    "for_each",
    "try_for_each",
    "fold",
    "try_fold",
    "reduce",
    "count",
    "any",
    "all",
    "find",
    "find_map",
    "position",
    "sum",
    "product",
    "min",
    "max",
    "min_by",
    "max_by",
    "min_by_key",
    "max_by_key",
    "collect",
    "partition",
    "unzip",
];
const BORROW_READ_ZERO_ARG: &[&str] = &[
    "len", "is_empty", "iter", "as_str", "as_slice", "as_bytes", "as_deref", "chars", "bytes", "trim", "first", "last",
    "keys", "values",
];
const BORROW_READ_ONE_ARG: &[&str] = &["contains", "contains_key", "starts_with", "ends_with", "get"];

pub(super) fn is_borrow_read_method(method: &str, arity: usize) -> bool {
    (arity == 0 && BORROW_READ_ZERO_ARG.contains(&method)) || (arity == 1 && BORROW_READ_ONE_ARG.contains(&method))
}

pub(super) fn is_vec_turbofish(text: &str) -> bool {
    let compact: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
    let inner = compact
        .strip_prefix("::<")
        .or_else(|| compact.strip_prefix('<'))
        .unwrap_or(&compact);
    inner.starts_with("Vec<") || inner.starts_with("std::vec::Vec<") || inner.starts_with("alloc::vec::Vec<")
}
