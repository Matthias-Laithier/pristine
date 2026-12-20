use crate::imports::paths::splitext;

pub(super) const CHECK_ID: &str = "STR-9";
pub(super) const TARGET_FILES: usize = 8;
pub(super) const HARD_LIMIT_FILES: usize = 15;
pub(super) const SCRIPT_SUFFIXES: &[&str] = &[".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"];
pub(super) const CODE_SUFFIXES: &[&str] = &[
    ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".py", ".pyi", ".rs",
];
pub(super) const ROUTING_FOLDERS: &[&str] = &["app", "pages", "routes", "functions", "api"];
pub(super) const PRESCRIBED_FOLDERS: &[&str] = &["services", "scripts", "bin", "cmd", "static", "public"];
pub(super) const VAGUE_NAMES: &[&str] = &["common", "misc", "helpers", "utils", "util"];

pub(super) fn is_code_name(name: &str) -> bool {
    let Some(dot) = name.rfind('.') else {
        return false;
    };
    if dot == 0 || name.ends_with(".d.ts") || name.contains(".stories.") {
        return false;
    }
    let suffix = if name.starts_with('.') {
        splitext(name).1
    } else {
        &name[dot..]
    };
    if CODE_SUFFIXES.contains(&suffix) {
        return true;
    }
    if suffix.is_ascii() && !suffix.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return false;
    }
    CODE_SUFFIXES.contains(&suffix.to_lowercase().as_str())
}
