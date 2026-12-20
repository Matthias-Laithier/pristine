mod declarations;
mod extract;
mod macros;
mod resolution;
mod signals;
#[cfg(test)]
mod tests;
mod use_tree;

pub use crate::reports::outcomes::RustImport;
pub use extract::{external_crates_in_imports, extract_rust_imports, is_rust_test_support};
pub(crate) use use_tree::collect_non_test_use_leaves;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::paths::{dirname, join, normpath};
pub(crate) use resolution::{ModuleRecord, module_index, module_records_with_probes};
use resolution::{module_records, use_target};

pub(crate) fn resolve_record_edges(
    record: &ModuleRecord,
    imports: &[RustImport],
    records: &[ModuleRecord],
    index: &FxHashMap<String, Vec<usize>>,
    paths: &FxHashSet<&str>,
) -> (Vec<ImportEdge>, Vec<ImportEdge>) {
    let mut use_edges = Vec::new();
    let mut mod_edges = Vec::new();
    for import in imports.iter().filter(|import| !import.in_test) {
        let Some(edge) = import_edge(record, import, records, index, paths) else {
            continue;
        };
        let target = if import.is_mod_decl {
            &mut mod_edges
        } else {
            &mut use_edges
        };
        target.push(edge);
    }
    use_edges.sort_unstable();
    use_edges.dedup();
    mod_edges.sort_unstable();
    mod_edges.dedup();
    (use_edges, mod_edges)
}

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
    let direct = normpath(&join(dirname(&source.path), name));
    if paths.contains(direct.as_str()) {
        return Some(direct);
    }
    let sibling = join(&source.dir, &format!("{name}.rs"));
    if paths.contains(sibling.as_str()) {
        return Some(sibling);
    }
    let nested = join(&source.dir, &join(name, "mod.rs"));
    paths.contains(nested.as_str()).then_some(nested)
}
