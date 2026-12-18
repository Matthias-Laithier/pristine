mod declarations;
mod extract;

pub use crate::reports::outcomes::RustImport;
pub use extract::{external_crates_in_imports, extract_rust_imports, is_rust_test_support};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::paths::{basename, dirname, join, normpath, splitext};

pub fn read_rust_split_edges(
    files: &[SourceFile],
    imports_by_path: &FxHashMap<String, Vec<RustImport>>,
) -> (Vec<ImportEdge>, Vec<ImportEdge>) {
    let records = module_records(files);
    let index = module_index(&records);
    let paths: FxHashSet<&str> = records.iter().map(|record| record.path.as_str()).collect();
    let use_edges = resolved_edges(&records, &index, &paths, imports_by_path, false);
    let mod_edges = resolved_edges(&records, &index, &paths, imports_by_path, true);
    (use_edges, mod_edges)
}

pub fn read_rust_edges(files: &[SourceFile], imports_by_path: &FxHashMap<String, Vec<RustImport>>) -> Vec<ImportEdge> {
    let (mut edges, mod_edges) = read_rust_split_edges(files, imports_by_path);
    edges.extend(mod_edges);
    edges.sort_unstable();
    edges.dedup();
    edges
}

fn resolved_edges(
    records: &[ModuleRecord],
    index: &FxHashMap<String, Vec<usize>>,
    paths: &FxHashSet<&str>,
    imports_by_path: &FxHashMap<String, Vec<RustImport>>,
    is_mod_decl: bool,
) -> Vec<ImportEdge> {
    let mut edges = Vec::new();
    for record in records {
        let imports = imports_by_path.get(&record.path).map(Vec::as_slice).unwrap_or(&[]);
        edges.extend(
            imports
                .iter()
                .filter(|import| !import.in_test && import.is_mod_decl == is_mod_decl)
                .filter_map(|import| import_edge(record, import, records, index, paths)),
        );
    }
    edges.sort_unstable();
    edges.dedup();
    edges
}

fn import_edge(
    record: &ModuleRecord,
    import: &RustImport,
    records: &[ModuleRecord],
    index: &FxHashMap<String, Vec<usize>>,
    paths: &FxHashSet<&str>,
) -> Option<ImportEdge> {
    let target = if import.is_mod_decl {
        mod_target(record, &import.path, paths)?
    } else {
        use_target(record, &import.path, records, index)?
    };
    Some(ImportEdge::new(record.path.as_str(), target, import.line))
}

fn mod_target(source: &ModuleRecord, name: &str, paths: &FxHashSet<&str>) -> Option<String> {
    [
        normpath(&join(dirname(&source.path), name)),
        join(&source.dir, &format!("{name}.rs")),
        join(&source.dir, &join(name, "mod.rs")),
    ]
    .into_iter()
    .find(|path| paths.contains(path.as_str()))
}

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
        Some(src) => (format!("src:{src}"), module_path(path, src), module_dir(path)),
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

fn crate_src_dir(path: &str) -> Option<&str> {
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

pub(super) fn module_dir(path: &str) -> String {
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
        .or_else(|| candidates.first().map(|position| &records[*position]))
        .map(|candidate| candidate.path.clone())
}
