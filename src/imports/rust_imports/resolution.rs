use std::path::Path;

use rustc_hash::FxHashMap;

use crate::imports::edges::SourceFile;
use crate::imports::paths::{basename, dirname, join, splitext};

pub(crate) struct ModuleRecord {
    pub(crate) path: String,
    pub(crate) crate_key: String,
    pub(crate) module: String,
    pub(crate) dir: String,
}

fn module_records_impl(files: &[SourceFile], mut probes: Option<&mut Vec<(String, bool)>>) -> Vec<ModuleRecord> {
    let mut ordered: Vec<&SourceFile> = files.iter().filter(|file| file.path.ends_with(".rs")).collect();
    ordered.sort_by(|left, right| left.path.cmp(&right.path));
    let mut cargo_dirs: FxHashMap<String, Option<String>> = FxHashMap::default();
    ordered
        .into_iter()
        .map(|file| module_record(&file.path, &mut cargo_dirs, probes.as_deref_mut()))
        .collect()
}

pub(crate) fn module_records_with_probes(files: &[SourceFile]) -> (Vec<ModuleRecord>, Vec<(String, bool)>) {
    let mut probes = Vec::new();
    let records = module_records_impl(files, Some(&mut probes));
    (records, probes)
}

pub(super) fn module_records(files: &[SourceFile]) -> Vec<ModuleRecord> {
    module_records_impl(files, None)
}

fn module_record(
    path: &str,
    cargo_dirs: &mut FxHashMap<String, Option<String>>,
    probes: Option<&mut Vec<(String, bool)>>,
) -> ModuleRecord {
    let (crate_key, module, dir) = match crate_src_dir(path, cargo_dirs, probes) {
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

pub(crate) fn module_index(records: &[ModuleRecord]) -> FxHashMap<String, Vec<usize>> {
    let mut index: FxHashMap<String, Vec<usize>> = FxHashMap::default();
    for (position, record) in records.iter().enumerate() {
        index.entry(record.module.clone()).or_default().push(position);
    }
    index
}

fn crate_src_dir(
    path: &str,
    cargo_dirs: &mut FxHashMap<String, Option<String>>,
    probes: Option<&mut Vec<(String, bool)>>,
) -> Option<String> {
    manifest_src_dir(path, cargo_dirs, probes).or_else(|| lexical_src_dir(path).map(str::to_string))
}

fn cached_cargo_root(
    parent: &Path,
    cargo_dirs: &mut FxHashMap<String, Option<String>>,
    mut probes: Option<&mut Vec<(String, bool)>>,
) -> Option<String> {
    let mut visited = Vec::new();
    let mut found = None;
    for dir in parent.ancestors() {
        let key = dir.to_string_lossy();
        if let Some(cached) = cargo_dirs.get(key.as_ref()) {
            found = cached.clone();
            break;
        }
        let owned = key.into_owned();
        let has_manifest = dir.join("Cargo.toml").is_file();
        if let Some(probes) = probes.as_deref_mut() {
            probes.push((owned.clone(), has_manifest));
        }
        visited.push(owned);
        if has_manifest {
            found = Some(dir.join("src").to_string_lossy().into_owned());
            break;
        }
    }
    for dir in visited {
        cargo_dirs.insert(dir, found.clone());
    }
    found
}

fn manifest_src_dir(
    path: &str,
    cargo_dirs: &mut FxHashMap<String, Option<String>>,
    probes: Option<&mut Vec<(String, bool)>>,
) -> Option<String> {
    let parent = Path::new(path).parent()?;
    let src = cached_cargo_root(parent, cargo_dirs, probes)?;
    Path::new(path).starts_with(&src).then_some(src)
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
    let mut candidate = resolve_use(source, &segments)?;
    loop {
        if let Some(target) = lookup(index, records, source, &candidate) {
            return Some(target);
        }
        let split = candidate.rfind("::")?;
        candidate.truncate(split);
    }
}

fn resolve_use(source: &ModuleRecord, segments: &[&str]) -> Option<String> {
    let mut module: Vec<&str> = source.module.split("::").collect();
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
    let extra: usize = rest.iter().map(|segment| segment.len() + 2).sum();
    let mut joined = String::with_capacity(source.module.len() + extra);
    for (position, segment) in module.iter().chain(rest.iter()).enumerate() {
        if position > 0 {
            joined.push_str("::");
        }
        joined.push_str(segment);
    }
    Some(joined)
}

fn ascend<'a>(module: &mut Vec<&str>, segments: &'a [&'a str]) -> Option<&'a [&'a str]> {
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
    module: &str,
) -> Option<String> {
    let candidates = index.get(module)?;
    candidates
        .iter()
        .map(|position| &records[*position])
        .find(|candidate| candidate.crate_key == source.crate_key)
        .map(|candidate| candidate.path.clone())
}
