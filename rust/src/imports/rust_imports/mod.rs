mod declarations;
mod extract;
mod macros;
mod resolution;
#[cfg(test)]
mod tests;

pub use crate::reports::outcomes::RustImport;
pub use extract::{external_crates_in_imports, extract_rust_imports, is_rust_test_support};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::paths::{dirname, join, normpath};
use resolution::{ModuleRecord, module_index, module_records, use_target};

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
