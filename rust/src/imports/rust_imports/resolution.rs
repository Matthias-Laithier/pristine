use std::path::Path;

use rustc_hash::FxHashMap;

use crate::imports::edges::SourceFile;
use crate::imports::paths::{basename, dirname, join, splitext};

pub(super) struct ModuleRecord {
    pub(super) path: String,
    pub(super) crate_key: String,
    pub(super) module: String,
    pub(super) dir: String,
}

pub(super) fn module_records(files: &[SourceFile]) -> Vec<ModuleRecord> {
    let mut ordered: Vec<&SourceFile> = files.iter().filter(|file| file.path.ends_with(".rs")).collect();
    ordered.sort_by(|left, right| left.path.cmp(&right.path));
    ordered.into_iter().map(|file| module_record(&file.path)).collect()
}

fn module_record(path: &str) -> ModuleRecord {
    let (crate_key, module, dir) = match crate_src_dir(path) {
        Some(src) => (format!("src:{src}"), module_path(path, &src), module_dir(path)),
        None => (format!("file:{path}"), String::from("crate"), dirname(path).to_string()),
    };
    ModuleRecord {
        path: path.to_string(),
        crate_key,
        module,
        dir,
    }
}

pub(super) fn module_index(records: &[ModuleRecord]) -> FxHashMap<String, Vec<usize>> {
    let mut index: FxHashMap<String, Vec<usize>> = FxHashMap::default();
    for (position, record) in records.iter().enumerate() {
        index.entry(record.module.clone()).or_default().push(position);
    }
    index
}

fn crate_src_dir(path: &str) -> Option<String> {
    manifest_src_dir(path).or_else(|| lexical_src_dir(path).map(str::to_string))
}

fn manifest_src_dir(path: &str) -> Option<String> {
    let src = Path::new(path)
        .parent()?
        .ancestors()
        .find(|dir| dir.join("Cargo.toml").is_file())?
        .join("src");
    Path::new(path)
        .starts_with(&src)
        .then(|| src.to_string_lossy().into_owned())
}

fn lexical_src_dir(path: &str) -> Option<&str> {
    std::iter::successors(Some(dirname(path)), |dir| {
        let parent = dirname(dir);
        (parent != *dir).then_some(parent)
    })
    .find(|dir| basename(dir) == "src")
}

fn module_path(path: &str, src: &str) -> String {
    let relative = path.strip_prefix(src).unwrap_or("").trim_start_matches('/');
    let (stem_path, _) = splitext(relative);
    let mut parts: Vec<&str> = stem_path.split('/').filter(|part| !part.is_empty()).collect();
    let leaf = parts.pop().unwrap_or_default();
    parts.extend((!matches!(leaf, "lib" | "main" | "mod")).then_some(leaf));
    let mut module = String::from("crate");
    for part in parts {
        module.push_str("::");
        module.push_str(part.trim_start_matches("r#"));
    }
    module
}

fn module_dir(path: &str) -> String {
    let directory = dirname(path);
    let stem = splitext(basename(path)).0;
    match stem {
        "lib" | "main" | "mod" => directory.to_string(),
        _ => join(directory, stem),
    }
}

pub(super) fn use_target(
    source: &ModuleRecord,
    path: &str,
    records: &[ModuleRecord],
    index: &FxHashMap<String, Vec<usize>>,
) -> Option<String> {
    let segments: Vec<&str> = path.split("::").filter(|segment| !segment.is_empty()).collect();
    let mut module = resolve_use(source, &segments)?;
    while !module.is_empty() {
        if let Some(target) = lookup(index, records, source, &module) {
            return Some(target);
        }
        module.pop();
    }
    None
}

fn resolve_use(source: &ModuleRecord, segments: &[&str]) -> Option<Vec<String>> {
    let mut module: Vec<String> = source.module.split("::").map(str::to_string).collect();
    let rest = match segments.first().copied() {
        Some("crate") => {
            module.truncate(1);
            &segments[1..]
        }
        Some("self") => &segments[1..],
        Some("super") => ascend(&mut module, segments)?,
        _ => return None,
    };
    let rest = rest.strip_suffix(&["self"]).unwrap_or(rest);
    module.extend(rest.iter().map(|segment| (*segment).to_string()));
    Some(module)
}

fn ascend<'a>(module: &mut Vec<String>, segments: &'a [&'a str]) -> Option<&'a [&'a str]> {
    let mut rest = segments;
    while rest.first().copied() == Some("super") && module.len() > 1 {
        module.pop();
        rest = &rest[1..];
    }
    (rest.first().copied() != Some("super")).then_some(rest)
}

fn lookup(
    index: &FxHashMap<String, Vec<usize>>,
    records: &[ModuleRecord],
    source: &ModuleRecord,
    module: &[String],
) -> Option<String> {
    let candidates = index.get(&module.join("::"))?;
    candidates
        .iter()
        .map(|position| &records[*position])
        .find(|candidate| candidate.crate_key == source.crate_key)
        .map(|candidate| candidate.path.clone())
}
