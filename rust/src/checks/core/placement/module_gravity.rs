use rustc_hash::FxHashSet;
use std::collections::BTreeSet;

use crate::checks::core::placement::clusters::{Graph, Set};
use crate::checks::core::placement::common::{
    absolute_path, base_name, dir_of, disk_path, finding, is_test_directory, is_test_name,
};
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::contract::{Contract, contract_relative, load_contract, matches_glob};
use crate::files::paths::is_ancestor;
use crate::imports::barrels::{PACKAGE_INIT, SCRIPT_INDEX_NAMES, pure_barrels};
use crate::imports::edges::{ImportEdge, cwd_realpath};
use crate::imports::repository::graph::build_import_graph_at;
use crate::reports::findings::{Finding, Severity};

const CHECK_ID: &str = "STR-15";
const SERVICES_DIRECTORY: &str = "services";
const SHARED_FOLDER_NAMES: &[&str] = &["shared", "common", "core", "lib", "types", "schemas", "hooks"];
const ROOT_DIRS: &[&str] = &[".", "src", "app", "packages", "apps"];
const ENTRYPOINT_DIR_NAMES: &[&str] = &["cli", "cmd", "bin", "entrypoints"];
const COMPOSITION_ROOT_NAMES: &[&str] = &[
    "main.py",
    "app.py",
    "cli.py",
    "registry.py",
    "App.tsx",
    "index.tsx",
    "__main__.py",
    "routes.py",
    "router.ts",
    "router.tsx",
];

fn directory_of(path: &str) -> &str {
    let directory = dir_of(path);
    if directory.is_empty() { "." } else { directory }
}

fn directory_parts(directory: &str) -> Vec<&str> {
    if directory == "." {
        Vec::new()
    } else {
        directory
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .collect()
    }
}

fn load_optional_contract(paths: &[String], base: &str) -> Option<Contract> {
    let anchor = paths
        .iter()
        .map(|path| disk_path(base, path))
        .find(|path| path.exists())
        .unwrap_or_else(|| disk_path(base, "."));
    load_contract(Some(&anchor)).ok()
}

fn matches_service_entry(absolute: &str, entry: &str, parent_parts: &[&str], contract: &Contract) -> bool {
    let cleaned = entry.trim().trim_matches('/');
    if cleaned.is_empty() {
        return false;
    }
    if !cleaned.contains('/') && !cleaned.contains('*') {
        return parent_parts.contains(&cleaned);
    }
    matches_glob(&contract_relative(absolute, contract.root_dir.as_deref()), cleaned)
}

fn is_in_service_dir(absolute: &str, file_dir: &str, contract: Option<&Contract>) -> bool {
    let parts = directory_parts(file_dir);
    if parts.contains(&SERVICES_DIRECTORY) {
        return true;
    }
    let Some(contract) = contract else {
        return false;
    };
    contract
        .service_dirs
        .iter()
        .any(|entry| matches_service_entry(absolute, entry, &parts, contract))
}

fn build_adjacency(edges: &[ImportEdge], test_paths: &FxHashSet<String>) -> (Graph, Graph) {
    let mut incoming = Graph::default();
    let mut outgoing = Graph::default();
    for edge in edges {
        if edge.source != edge.target && !test_paths.contains(&edge.source) && !test_paths.contains(&edge.target) {
            incoming
                .entry(edge.target.clone())
                .or_default()
                .insert(edge.source.clone());
            outgoing
                .entry(edge.source.clone())
                .or_default()
                .insert(edge.target.clone());
        }
    }
    (incoming, outgoing)
}

fn production_importers(target: &str, incoming: &Graph, barrels: &FxHashSet<String>) -> Vec<String> {
    let mut visited: Set = [target.to_string()].into_iter().collect();
    let mut pending: Vec<String> = incoming.get(target).into_iter().flatten().cloned().collect();
    let mut output = Vec::new();
    while let Some(current) = pending.pop() {
        if !visited.insert(current.clone()) {
            continue;
        }
        if barrels.contains(&current) {
            pending.extend(incoming.get(&current).into_iter().flatten().cloned());
        } else {
            output.push(current);
        }
    }
    output
}

fn single_foreign_consumer(file_dir: &str, importers: &[String]) -> Option<String> {
    let first = importers.first()?;
    let consumer_dir = directory_of(first).to_string();
    if ROOT_DIRS.contains(&consumer_dir.as_str())
        || file_dir == consumer_dir
        || is_ancestor(file_dir, &consumer_dir)
        || is_ancestor(&consumer_dir, file_dir)
        || ENTRYPOINT_DIR_NAMES.contains(&base_name(&consumer_dir).to_lowercase().as_str())
    {
        return None;
    }
    let mut has_feature = !COMPOSITION_ROOT_NAMES.contains(&base_name(first));
    for importer in importers.iter().skip(1) {
        if directory_of(importer) != consumer_dir {
            return None;
        }
        has_feature |= !COMPOSITION_ROOT_NAMES.contains(&base_name(importer));
    }
    has_feature.then_some(consumer_dir)
}

fn skipped_file(name: &str) -> bool {
    COMPOSITION_ROOT_NAMES.contains(&name) || name == PACKAGE_INIT || SCRIPT_INDEX_NAMES.contains(&name)
}

fn module_finding(
    path: &str,
    absolute: &str,
    incoming: &Graph,
    outgoing: &Graph,
    barrels: &FxHashSet<String>,
    test_paths: &FxHashSet<String>,
    contract: Option<&Contract>,
) -> Option<Finding> {
    if test_paths.contains(path)
        || barrels.contains(path)
        || !incoming.contains_key(path)
        || skipped_file(base_name(path))
    {
        return None;
    }
    let file_dir = directory_of(path);
    let importers = production_importers(path, incoming, barrels);
    let consumer_dir = single_foreign_consumer(file_dir, &importers)?;
    if is_in_service_dir(absolute, file_dir, contract) {
        return None;
    }
    if !ROOT_DIRS.contains(&file_dir) && SHARED_FOLDER_NAMES.contains(&base_name(file_dir).to_lowercase().as_str()) {
        return Some(finding(
            path,
            1,
            CHECK_ID,
            Severity::Warning,
            format!(
                "module '{path}' in shared folder is only imported by '{consumer_dir}'; move it into '{consumer_dir}' until a second feature needs it"
            ),
        ));
    }
    if outgoing.get(path).into_iter().flatten().any(|target| {
        let target_dir = directory_of(target);
        target_dir == file_dir || is_ancestor(file_dir, target_dir)
    }) {
        return None;
    }
    Some(finding(
        path,
        1,
        CHECK_ID,
        Severity::Warning,
        format!(
            "module '{path}' is never used locally and only imported by '{consumer_dir}'; move it into '{consumer_dir}'"
        ),
    ))
}

pub(crate) fn check_module_gravity_at(paths: &[String], base: &str) -> Vec<Finding> {
    let graph = build_import_graph_at(paths, base, None);
    if graph.edges.is_empty() {
        return Vec::new();
    }
    let barrels = pure_barrels(&graph.sources);
    let test_paths: FxHashSet<String> = graph
        .sources
        .keys()
        .filter(|path| is_test_name(base_name(path)) || is_test_directory(directory_of(path)))
        .cloned()
        .collect();
    let (incoming, outgoing) = build_adjacency(&graph.edges, &test_paths);
    let contract = load_optional_contract(paths, base);
    let unique: BTreeSet<String> = paths.iter().cloned().collect();
    unique
        .into_iter()
        .filter(|path| graph.sources.contains_key(path))
        .filter_map(|path| {
            let absolute = absolute_path(base, &path);
            module_finding(
                &path,
                &absolute,
                &incoming,
                &outgoing,
                &barrels,
                &test_paths,
                contract.as_ref(),
            )
        })
        .collect()
}

pub(crate) fn check_module_gravity(ctx: &PathCheckContext) -> Vec<Finding> {
    check_module_gravity_at(ctx.files, &cwd_realpath())
}

pub(crate) const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Module Ownership and Gravity",
    summary: "Production modules in shared folders or with zero local directory affinity whose only production importers live in a single distinct foreign feature directory. Tests, pure barrels, service directories, composition roots, and ancestor-descendant relationships are exempt.",
    run: check_module_gravity,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::core::placement::common::test_support::TempRepo;

    #[test]
    fn flags_single_consumer_shared_module() {
        let repo = TempRepo::new("gravity-shared");
        let files = [
            ("src/shared/__init__.py", ""),
            (
                "src/shared/invoice_math.py",
                "def total(amount: int) -> int:\n    return amount\n",
            ),
            ("src/billing/__init__.py", ""),
            (
                "src/billing/service.py",
                "from src.shared.invoice_math import total\ndef run() -> int:\n    return total(5)\n",
            ),
        ];
        for (path, text) in files {
            repo.write(path, text);
        }
        let findings = check_module_gravity_at(&repo.paths(&files.map(|(path, _)| path)), repo.root());
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "src/shared/invoice_math.py");
        assert!(
            findings[0]
                .message
                .contains("in shared folder is only imported by 'src/billing'")
        );
    }

    #[test]
    fn traces_through_script_barrels_and_allows_two_consumers() {
        let repo = TempRepo::new("gravity-barrel");
        let files = [
            ("src/lib/index.ts", "export { formatTax } from './tax';\n"),
            ("src/lib/tax.ts", "export const formatTax = (v: number) => String(v);\n"),
            (
                "src/orders/checkout.ts",
                "import { formatTax } from '../lib';\nexport const out = formatTax(1);\n",
            ),
        ];
        for (path, text) in files {
            repo.write(path, text);
        }
        let findings = check_module_gravity_at(&repo.paths(&files.map(|(path, _)| path)), repo.root());
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "src/lib/tax.ts");

        repo.write(
            "src/billing/charge.ts",
            "import { formatTax } from '../lib';\nexport const charge = formatTax(2);\n",
        );
        let mut paths = repo.paths(&files.map(|(path, _)| path));
        paths.push("src/billing/charge.ts".to_string());
        assert!(check_module_gravity_at(&paths, repo.root()).is_empty());
    }

    #[test]
    fn flags_zero_local_affinity_but_allows_local_outgoing_edges() {
        let repo = TempRepo::new("gravity-affinity");
        let files = [
            ("src/auth/invoice_helper.ts", "export const taxRate = 0.2;\n"),
            ("src/auth/login.ts", "export const login = () => true;\n"),
            (
                "src/billing/checkout.ts",
                "import { taxRate } from '../auth/invoice_helper';\nexport const rate = taxRate;\n",
            ),
        ];
        for (path, text) in files {
            repo.write(path, text);
        }
        let findings = check_module_gravity_at(&repo.paths(&files.map(|(path, _)| path)), repo.root());
        assert_eq!(findings.len(), 1);
        assert!(findings[0].message.contains("never used locally"));

        let local = [
            ("src/auth/tokens.ts", "export const sign = () => 'tok';\n"),
            (
                "src/auth/session.ts",
                "import { sign } from './tokens';\nexport const openSession = () => sign();\n",
            ),
            (
                "src/billing/checkout.ts",
                "import { openSession } from '../auth/session';\nexport const s = openSession();\n",
            ),
        ];
        for (path, text) in local {
            repo.write(path, text);
        }
        assert!(check_module_gravity_at(&repo.paths(&local.map(|(path, _)| path)), repo.root()).is_empty());
    }

    #[test]
    fn exempts_tests_entrypoints_services_and_unchecked_files() {
        let repo = TempRepo::new("gravity-exempt");
        repo.write("pristine.toml", "service_dirs = [\"adapters\"]\n");
        let files = [
            ("src/services/stripe.ts", "export const charge = () => 1;\n"),
            ("src/adapters/mailer.ts", "export const send = () => 1;\n"),
            (
                "src/orders/pay.ts",
                "import { charge } from '../services/stripe';\nimport { send } from '../adapters/mailer';\nexport const paid = charge() + send();\n",
            ),
            ("src/catalog/guide.ts", "export const guide = 'hi';\n"),
            (
                "src/cli/render.ts",
                "import { guide } from '../catalog/guide';\nexport const out = guide;\n",
            ),
        ];
        for (path, text) in files {
            repo.write(path, text);
        }
        assert!(check_module_gravity_at(&repo.paths(&files.map(|(path, _)| path)), repo.root()).is_empty());
    }
}
