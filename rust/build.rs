use std::collections::BTreeSet;
use std::env;
use std::fs::{self, DirEntry};
use std::path::PathBuf;

const RULES_REL_DIR: &str = "rust/src/checks/rules";
const RESERVED_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn",
    "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self",
    "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while", "abstract", "become",
    "box", "do", "final", "gen", "macro", "override", "priv", "try", "typeof", "unsized", "virtual", "yield",
];

fn is_valid_module_ident(name: &str) -> bool {
    if name == "_" {
        return false;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let valid_head = first == '_' || first.is_ascii_alphabetic();
    valid_head && chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric()) && !RESERVED_KEYWORDS.contains(&name)
}

fn rule_name(entry: DirEntry) -> std::io::Result<Option<String>> {
    let file_name = entry.file_name();
    let name = file_name
        .to_str()
        .ok_or_else(|| std::io::Error::other("non-UTF-8 rule filename"))?;
    if name.starts_with('.') || name == "mod.rs" {
        return Ok(None);
    }
    let kind = entry.file_type()?;
    if kind.is_dir() {
        assert!(entry.path().join("mod.rs").is_file(), "{name} must contain mod.rs");
        return Ok(Some(name.to_string()));
    }
    assert!(kind.is_file(), "expected a regular file or directory: {name}");
    Ok(name.strip_suffix(".rs").map(str::to_string))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=rust/build.rs");
    println!("cargo:rerun-if-changed={RULES_REL_DIR}");
    let mut names = BTreeSet::new();
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
    for entry in fs::read_dir(root.join(RULES_REL_DIR))? {
        let Some(name) = rule_name(entry?)? else {
            continue;
        };
        assert!(is_valid_module_ident(&name), "invalid Rust rule module name: {name:?}");
        assert!(names.insert(name.clone()), "duplicate rule module: {name}");
    }
    let modules = names.into_iter().collect::<Vec<_>>().join(", ");
    let source = format!("macro_rules! discovered_rules {{ () => {{ register_rules!({modules}); }}; }}\n");
    let target = PathBuf::from(env::var("OUT_DIR")?).join("discovered_rules.rs");
    if fs::read_to_string(&target).ok().as_deref() != Some(source.as_str()) {
        fs::write(target, source)?;
    }
    Ok(())
}
