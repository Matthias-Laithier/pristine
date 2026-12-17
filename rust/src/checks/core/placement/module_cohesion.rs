use std::collections::BTreeMap;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::{Node, Tree};

use crate::checks::core::placement::clusters::{
    Graph, MIN_CLUSTER_SIZE, Set, connected_clusters, disjoint_group_count, link_all,
};
use crate::checks::core::placement::common::{base_name, dir_of, finding, is_test_directory, is_test_name};
use crate::checks::core::placement::script_clusters::script_clusters;
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::imports::barrels::{SCRIPT_INDEX_NAMES, is_pure_barrel_source};
use crate::imports::edges::{ImportEdge, SourceFile, cwd_realpath};
use crate::imports::python_statements::{PythonImport, parse_python_ast, python_imports};
use crate::imports::repository::graph::build_import_graph_at;
use crate::imports::script_imports::specifiers::{encode_script_named_imports, script_named_at};
use crate::imports::script_imports::targets::SCRIPT_SUFFIXES;
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CohesionFacts, Outcome};
use crate::syntax::named_children;
use crate::syntax::parsing::{module_statements, unwrapped};

const CHECK_ID: &str = "STR-19";
const MIN_PUBLIC: usize = 4;
const ERROR_CLUSTERS: usize = 3;

fn directory_of(path: &str) -> &str {
    let directory = dir_of(path);
    if directory.is_empty() { "." } else { directory }
}

fn excluded(path: &str) -> bool {
    let name = base_name(path);
    SCRIPT_INDEX_NAMES.contains(&name) || is_test_directory(dir_of(path)) || is_test_name(name)
}

fn plain_identifier(node: Node<'_>) -> bool {
    node.parent()
        .is_none_or(|parent| parent.kind() != "attribute" || parent.child_by_field_name("attribute") != Some(node))
}

fn declaration_name<'a>(text: &'a str, node: Node<'_>) -> Option<&'a str> {
    node.child_by_field_name("name")
        .filter(|name| name.kind() == "identifier")
        .map(|name| &text[name.byte_range()])
}

fn type_alias_name<'a>(text: &'a str, statement: Node<'_>) -> Option<&'a str> {
    let left = statement.child_by_field_name("left")?;
    let name = if left.kind() == "type" {
        if left.named_child_count() != 1 {
            return None;
        }
        left.named_child(0)?
    } else {
        left
    };
    (name.kind() == "identifier").then(|| &text[name.byte_range()])
}

fn assigned_names<'a>(text: &'a str, statement: Node<'_>) -> Vec<&'a str> {
    let statement = unwrapped(statement);
    if statement.kind() == "expression_statement" {
        return named_children(statement)
            .into_iter()
            .flat_map(|child| assigned_names(text, child))
            .collect();
    }
    if matches!(statement.kind(), "function_definition" | "class_definition") {
        return declaration_name(text, statement).into_iter().collect();
    }
    if statement.kind() == "assignment" {
        let annotated = statement.child_by_field_name("type").is_some();
        let mut names = Vec::new();
        let mut current = Some(statement);
        while let Some(assignment) = current {
            if let Some(target) = assignment.child_by_field_name("left")
                && target.kind() == "identifier"
            {
                names.push(&text[target.byte_range()]);
            }
            if annotated {
                break;
            }
            current = assignment
                .child_by_field_name("right")
                .filter(|right| right.kind() == "assignment");
        }
        return names;
    }
    if statement.kind() == "type_alias_statement" {
        return type_alias_name(text, statement).into_iter().collect();
    }
    Vec::new()
}

fn component_root(parents: &mut [usize], mut name: usize) -> usize {
    let mut root = name;
    while parents[root] != root {
        root = parents[root];
    }
    while parents[name] != name {
        let next = parents[name];
        parents[name] = root;
        name = next;
    }
    root
}

fn link_components(parents: &mut [usize], public_counts: &mut [usize], first: usize, second: usize) -> usize {
    let first_root = component_root(parents, first);
    let second_root = component_root(parents, second);
    if first_root == second_root {
        return public_counts[first_root];
    }
    parents[second_root] = first_root;
    public_counts[first_root] += public_counts[second_root];
    public_counts[second_root] = 0;
    public_counts[first_root]
}

fn python_clusters_with_tree(text: &str, tree: &Tree) -> String {
    if tree.root_node().has_error() {
        return String::new();
    }
    let identifier_kind = tree.language().id_for_node_kind("identifier", true);
    let statements = module_statements(tree.root_node());
    let public_names: FxHashSet<&str> = statements
        .iter()
        .copied()
        .filter(|statement| matches!(statement.kind(), "function_definition" | "class_definition"))
        .filter_map(|statement| declaration_name(text, statement))
        .filter(|name| !name.starts_with('_'))
        .collect();
    if public_names.len() < MIN_PUBLIC {
        return String::new();
    }
    let mut declarations: Vec<(Node<'_>, Vec<&str>)> = statements
        .into_iter()
        .filter_map(|statement| {
            let names = assigned_names(text, statement);
            (!names.is_empty()).then_some((statement, names))
        })
        .collect();
    declarations.sort_unstable_by(|(first_node, first_names), (second_node, second_names)| {
        second_names
            .len()
            .cmp(&first_names.len())
            .then_with(|| second_node.byte_range().len().cmp(&first_node.byte_range().len()))
    });
    let declared: FxHashSet<&str> = declarations
        .iter()
        .flat_map(|(_, names)| names.iter().copied())
        .collect();
    let mut indices = FxHashMap::default();
    let mut parents = Vec::with_capacity(declared.len());
    let mut public_counts = Vec::with_capacity(declared.len());
    for (index, name) in declared.iter().enumerate() {
        indices.insert(*name, index);
        parents.push(index);
        public_counts.push(usize::from(public_names.contains(*name)));
    }
    let mut edges = FxHashSet::default();
    let cluster_limit = public_names.len().saturating_sub(MIN_CLUSTER_SIZE);
    for (statement, names) in declarations {
        let mut references = FxHashSet::default();
        let mut pending = vec![statement];
        while let Some(node) = pending.pop() {
            if node.kind_id() == identifier_kind
                && plain_identifier(node)
                && let Some(reference) = text.get(node.byte_range())
                && let Some(reference_index) = indices.get(reference).copied()
                && references.insert(reference_index)
            {
                for name in &names {
                    if *name == reference {
                        continue;
                    }
                    let name_index = indices[*name];
                    let edge = (name_index.min(reference_index), name_index.max(reference_index));
                    if !edges.insert(edge) {
                        continue;
                    }
                    if link_components(&mut parents, &mut public_counts, name_index, reference_index) > cluster_limit {
                        return String::new();
                    }
                }
            }
            let mut cursor = node.walk();
            pending.extend(node.named_children(&mut cursor));
        }
    }
    let mut groups: FxHashMap<usize, Vec<&str>> = FxHashMap::default();
    for &name in &public_names {
        let root = component_root(&mut parents, indices[name]);
        groups.entry(root).or_default().push(name);
    }
    let mut clusters: Vec<Vec<&str>> = groups.into_values().collect();
    if clusters.iter().any(|cluster| cluster.len() > cluster_limit) {
        return String::new();
    }
    for cluster in &mut clusters {
        cluster.sort_unstable();
    }
    clusters.sort_unstable_by(|first, second| first[0].cmp(second[0]));
    clusters
        .iter()
        .map(|cluster| cluster.join(","))
        .collect::<Vec<_>>()
        .join("|")
}

fn python_clusters(text: &str) -> String {
    parse_python_ast(text).map_or_else(String::new, |tree| python_clusters_with_tree(text, &tree))
}

fn worker_facts_with_optional_tree(
    path: &str,
    text: &str,
    specs: Option<&[(String, usize)]>,
    tree: Option<&Tree>,
) -> Option<CohesionFacts> {
    if excluded(path) {
        return None;
    }
    if path.ends_with(".py") && !path.ends_with("__init__.py") {
        let clusters = tree.map_or_else(|| python_clusters(text), |tree| python_clusters_with_tree(text, tree));
        return Some((clusters, String::new()));
    }
    if SCRIPT_SUFFIXES.iter().any(|suffix| path.ends_with(suffix)) && !path.ends_with(".d.ts") {
        return Some((
            script_clusters(text, MIN_PUBLIC),
            encode_script_named_imports(text, specs),
        ));
    }
    None
}

fn worker_facts(path: &str, text: &str, specs: Option<&[(String, usize)]>) -> Option<CohesionFacts> {
    worker_facts_with_optional_tree(path, text, specs, None)
}

pub fn extract_cohesion_facts(path: &str, text: &str) -> Option<CohesionFacts> {
    worker_facts(path, text, None)
}

pub fn extract_cohesion_facts_with_tree(path: &str, text: &str, tree: &Tree) -> Option<CohesionFacts> {
    worker_facts_with_optional_tree(path, text, None, Some(tree))
}

fn cluster_sets(clusters: &[Vec<String>]) -> Graph {
    let mut connected = Graph::default();
    for cluster in clusters {
        if let Some(first) = cluster.first() {
            for name in cluster {
                connected.entry(name.clone()).or_default().insert(first.clone());
            }
        }
    }
    for cluster in clusters {
        if let Some(first) = cluster.first() {
            connected
                .entry(first.clone())
                .or_default()
                .extend(cluster.iter().cloned());
        }
    }
    connected
}

fn cohesion_import_names(table: &str, line: usize, symbols: &Set) -> Option<Vec<String>> {
    let needle = format!("\n{line}:");
    let position = table.find(&needle)?;
    let start = position + needle.len();
    let end = table[start..]
        .find('\n')
        .map(|offset| start + offset)
        .unwrap_or(table.len());
    let names = &table[start..end];
    Some(if names.is_empty() {
        Vec::new()
    } else {
        names
            .split(',')
            .filter(|name| symbols.contains(*name))
            .map(str::to_string)
            .collect()
    })
}

fn python_names_at(statements: &[PythonImport], line: usize, symbols: &Set, stem: &str) -> Option<Vec<String>> {
    let mut imported = Vec::new();
    for statement in statements.iter().filter(|statement| statement.line == line) {
        let matched: Vec<String> = statement
            .names
            .iter()
            .filter(|name| symbols.contains(*name))
            .cloned()
            .collect();
        if !matched.is_empty() {
            imported.extend(matched);
        } else if statement.names.is_empty() || statement.names.iter().any(|name| name == stem) {
            return None;
        }
    }
    Some(imported)
}

fn script_names_at(lines: &[String], line: usize, symbols: &Set) -> Option<Vec<String>> {
    let names = script_named_at(lines, line)?;
    Some(names.into_iter().filter(|name| symbols.contains(name)).collect())
}

struct SymbolCache<'ctx, 'a> {
    ctx: &'ctx PathCheckContext<'a>,
    python: FxHashMap<String, Vec<PythonImport>>,
    script_lines: FxHashMap<String, Vec<String>>,
}

impl<'ctx, 'a> SymbolCache<'ctx, 'a> {
    fn new(ctx: &'ctx PathCheckContext<'a>) -> Self {
        Self {
            ctx,
            python: FxHashMap::default(),
            script_lines: FxHashMap::default(),
        }
    }

    fn python_names(&mut self, source: &SourceFile, line: usize, symbols: &Set, stem: &str) -> Option<Vec<String>> {
        let ctx = self.ctx;
        let statements =
            self.python
                .entry(source.path.clone())
                .or_insert_with(|| match ctx.outcomes.get(&source.path) {
                    Some(Outcome::Checked(outcome)) => outcome
                        .py_imports
                        .iter()
                        .map(|(line, level, module, names)| PythonImport {
                            line: *line,
                            level: *level,
                            module: module.clone(),
                            names: names.clone(),
                        })
                        .collect(),
                    _ => python_imports(source.text()),
                });
        python_names_at(statements, line, symbols, stem)
    }

    fn script_names(&mut self, source: &SourceFile, line: usize, symbols: &Set) -> Option<Vec<String>> {
        let lines = self
            .script_lines
            .entry(source.path.clone())
            .or_insert_with(|| source.text().lines().map(str::to_string).collect());
        script_names_at(lines, line, symbols)
    }
}

fn group_count(by_name: &Set, connected: &Graph, consumers: &Graph) -> usize {
    let groups = connected_clusters(by_name, connected).into_iter().filter_map(|group| {
        if group.len() < MIN_CLUSTER_SIZE {
            return None;
        }
        let mut used = Set::default();
        for name in &group {
            if let Some(directories) = consumers.get(name) {
                used.extend(directories.iter().cloned());
            }
        }
        (!used.is_empty()).then_some(used)
    });
    disjoint_group_count(groups)
}

fn module_finding(
    path: &str,
    encoded: &str,
    incoming: &[ImportEdge],
    sources: &FxHashMap<String, SourceFile>,
    facts: &FxHashMap<String, CohesionFacts>,
    dirs: &FxHashMap<String, String>,
    symbols: &mut SymbolCache,
) -> Option<Finding> {
    let clusters: Vec<Vec<String>> = encoded
        .split('|')
        .map(|part| part.split(',').map(str::to_string).collect())
        .collect();
    let by_name: Set = clusters.iter().flat_map(|cluster| cluster.iter().cloned()).collect();
    let mut connected = cluster_sets(&clusters);
    let mut roots: FxHashMap<String, String> = FxHashMap::default();
    let mut consumers = Graph::default();
    let is_python = path.ends_with(".py");
    let stem = base_name(path).strip_suffix(".py").unwrap_or(base_name(path));
    for edge in incoming {
        let Some(source) = sources.get(&edge.source) else {
            return None;
        };
        let names = if is_python {
            symbols.python_names(source, edge.line, &by_name, stem)
        } else if let Some((_, table)) = facts.get(&edge.source) {
            cohesion_import_names(table, edge.line, &by_name)
        } else {
            symbols.script_names(source, edge.line, &by_name)
        };
        let Some(names) = names else {
            return None;
        };
        if !names.is_empty() {
            let first = roots
                .entry(edge.source.clone())
                .or_insert_with(|| names[0].clone())
                .clone();
            let targets: Set = names
                .iter()
                .filter(|name| name.as_str() != first.as_str())
                .cloned()
                .collect();
            link_all(&mut connected, &first, &targets);
            if let Some(directory) = dirs.get(&edge.source) {
                consumers.entry(first).or_default().insert(directory.clone());
            }
        }
    }
    let groups = group_count(&by_name, &connected, &consumers);
    if groups < MIN_CLUSTER_SIZE {
        return None;
    }
    let severity = if groups >= ERROR_CLUSTERS {
        Severity::Error
    } else {
        Severity::Warning
    };
    Some(finding(
        path,
        1,
        CHECK_ID,
        severity,
        format!(
            "module '{path}' holds {groups} unrelated symbol groups used by disjoint directories; split into focused modules"
        ),
    ))
}

fn incoming_edges(sources: &FxHashMap<String, SourceFile>, edges: &[ImportEdge]) -> BTreeMap<String, Vec<ImportEdge>> {
    let used: FxHashSet<String> = edges
        .iter()
        .filter(|edge| edge.source != edge.target)
        .map(|edge| edge.source.clone())
        .collect();
    let eligible: FxHashSet<String> = used
        .into_iter()
        .filter(|path| !excluded(path) && sources.get(path).is_some_and(|source| !is_pure_barrel_source(source)))
        .collect();
    let mut incoming: BTreeMap<String, Vec<ImportEdge>> = BTreeMap::new();
    for edge in edges {
        if edge.source != edge.target && eligible.contains(&edge.source) {
            incoming.entry(edge.target.clone()).or_default().push(edge.clone());
        }
    }
    incoming
}

fn one_directory(edges: &[ImportEdge], dirs: &FxHashMap<String, String>) -> bool {
    let Some(first) = edges.first().and_then(|edge| dirs.get(&edge.source)) else {
        return true;
    };
    edges.iter().all(|edge| dirs.get(&edge.source) == Some(first))
}

fn facts_for_path(ctx: &PathCheckContext, path: &str, source: &SourceFile) -> Option<CohesionFacts> {
    match ctx.outcomes.get(path) {
        Some(Outcome::Checked(outcome)) => match &outcome.cohesion_facts {
            Some(facts) => Some(facts.clone()),
            None => worker_facts(path, source.text(), Some(&outcome.script_specs)),
        },
        _ => extract_cohesion_facts(path, source.text()),
    }
}

pub(crate) fn check_module_cohesion_at(ctx: &PathCheckContext, base: &str) -> Vec<Finding> {
    let graph = build_import_graph_at(ctx.files, base, None);
    let incoming = incoming_edges(&graph.sources, &graph.edges);
    let dirs: FxHashMap<String, String> = incoming
        .values()
        .flatten()
        .map(|edge| (edge.source.clone(), directory_of(&edge.source).to_string()))
        .collect();
    let checked: FxHashSet<String> = ctx
        .files
        .iter()
        .filter(|path| !path.ends_with("__init__.py") && !path.ends_with(".d.ts") && !excluded(path))
        .cloned()
        .collect();
    let mut facts = FxHashMap::default();
    let mut candidates = Vec::new();
    for (path, edges) in incoming {
        if !checked.contains(&path) || edges.len() < MIN_CLUSTER_SIZE || one_directory(&edges, &dirs) {
            continue;
        }
        let Some(source) = graph.sources.get(&path) else {
            continue;
        };
        let Some(file_facts) = facts_for_path(ctx, &path, source) else {
            continue;
        };
        if !file_facts.0.contains('|') {
            continue;
        }
        facts.insert(path.clone(), file_facts);
        candidates.push((path, edges));
    }
    if candidates.is_empty() {
        return Vec::new();
    }

    let needed: FxHashSet<String> = candidates
        .iter()
        .flat_map(|(_, edges)| edges.iter())
        .map(|edge| edge.source.clone())
        .collect();
    for path in needed {
        if facts.contains_key(&path) {
            continue;
        }
        let Some(source) = graph.sources.get(&path) else {
            continue;
        };
        if let Some(file_facts) = facts_for_path(ctx, &path, source) {
            facts.insert(path, file_facts);
        }
    }

    let mut symbols = SymbolCache::new(ctx);
    let mut findings = Vec::new();
    for (path, edges) in candidates {
        let encoded = &facts[&path].0;
        if let Some(finding) = module_finding(&path, encoded, &edges, &graph.sources, &facts, &dirs, &mut symbols) {
            findings.push(finding);
        }
    }
    findings.sort_by(|first, second| first.path.cmp(&second.path));
    findings
}

pub(crate) fn check_module_cohesion(ctx: &PathCheckContext) -> Vec<Finding> {
    check_module_cohesion_at(ctx, &cwd_realpath())
}

pub(crate) const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Mixed-Concern Modules",
    summary: "Production modules with 4+ public top-level symbols whose intra-file and co-import graph splits into 2+ multi-symbol clusters consumed by disjoint directories (warning for 2 groups, error for 3+).",
    run: check_module_cohesion,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::core::placement::common::test_support::{TempRepo, context, no_outcomes};
    use crate::reports::outcomes::CheckedOutcome;

    #[test]
    fn flags_python_symbol_groups_with_warning_and_error_severities() {
        let repo = TempRepo::new("cohesion-python");
        let files = [
            ("src/__init__.py", ""),
            ("src/shared/__init__.py", ""),
            (
                "src/shared/mixed.py",
                concat!(
                    "def sign_token(user: str) -> str:\n    return f'tok:{user}'\n",
                    "def verify_token(tok: str) -> bool:\n    return tok == sign_token('a')\n",
                    "def calc_tax(amount: int) -> int:\n    return amount // 10\n",
                    "def calc_total(amount: int) -> int:\n    return amount + calc_tax(amount)\n",
                ),
            ),
            ("src/auth/__init__.py", ""),
            (
                "src/auth/login.py",
                "from src.shared.mixed import sign_token, verify_token\nOK = verify_token(sign_token('a'))\n",
            ),
            ("src/billing/__init__.py", ""),
            (
                "src/billing/invoice.py",
                "from src.shared.mixed import calc_total\nCHARGE = calc_total(10)\n",
            ),
        ];
        for (path, text) in files {
            repo.write(path, text);
        }
        let paths = repo.paths(&files.map(|(path, _)| path));
        let outcomes = no_outcomes();
        let findings = check_module_cohesion_at(&context(&paths, &outcomes), repo.root());
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].severity, Severity::Warning);
        assert_eq!(
            findings[0].message,
            "module 'src/shared/mixed.py' holds 2 unrelated symbol groups used by disjoint directories; split into focused modules"
        );
    }

    #[test]
    fn flags_typescript_mixed_concerns() {
        let repo = TempRepo::new("cohesion-script");
        let files = [
            (
                "src/shared/mixed.ts",
                concat!(
                    "export interface AuthToken { value: string; }\n",
                    "export function makeToken(value: string): AuthToken { return { value }; }\n",
                    "export const taxRate = 0.2;\n",
                    "export function withTax(amount: number): number { return amount * (1 + taxRate); }\n",
                ),
            ),
            (
                "src/auth/login.ts",
                "import { makeToken } from '../shared/mixed';\nexport const t = makeToken('x');\n",
            ),
            (
                "src/billing/pay.ts",
                "import { withTax } from '../shared/mixed';\nexport const p = withTax(10);\n",
            ),
        ];
        for (path, text) in files {
            repo.write(path, text);
        }
        let paths = repo.paths(&files.map(|(path, _)| path));
        let outcomes = no_outcomes();
        let findings = check_module_cohesion_at(&context(&paths, &outcomes), repo.root());
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "src/shared/mixed.ts");
        assert_eq!(findings[0].severity, Severity::Warning);
    }

    #[test]
    fn allows_private_helpers_overlap_and_small_modules() {
        let repo = TempRepo::new("cohesion-allowed");
        let files = [
            (
                "src/shared/coupled.py",
                concat!(
                    "def _norm(v: str) -> str:\n    return v.strip()\n",
                    "def a1(v: str) -> str:\n    return _norm(v)\n",
                    "def a2(v: str) -> str:\n    return a1(v)\n",
                    "def b1(v: str) -> str:\n    return _norm(v)\n",
                    "def b2(v: str) -> str:\n    return b1(v)\n",
                ),
            ),
            ("src/auth/use.py", "from src.shared.coupled import a2\nX = a2('x')\n"),
            ("src/billing/use.py", "from src.shared.coupled import b2\nY = b2('y')\n"),
            (
                "src/shared/small.ts",
                "export const s1 = 1;\nexport const s2 = 2;\nexport const s3 = 3;\n",
            ),
            (
                "src/alpha/u.ts",
                "import { s1 } from '../shared/small';\nexport const a = s1;\n",
            ),
            (
                "src/beta/u.ts",
                "import { s2 } from '../shared/small';\nexport const b = s2;\n",
            ),
        ];
        for (path, text) in files {
            repo.write(path, text);
        }
        let paths = repo.paths(&files.map(|(path, _)| path));
        let outcomes = no_outcomes();
        assert!(check_module_cohesion_at(&context(&paths, &outcomes), repo.root()).is_empty());
    }

    #[test]
    fn reuses_cohesion_facts_from_checked_outcomes() {
        let repo = TempRepo::new("cohesion-outcomes");
        let files = [
            ("src/__init__.py", ""),
            ("src/shared/__init__.py", ""),
            (
                "src/shared/mixed.py",
                concat!(
                    "def a1() -> int:\n    return 1\n",
                    "def a2() -> int:\n    return a1()\n",
                    "def b1() -> int:\n    return 2\n",
                    "def b2() -> int:\n    return b1()\n",
                ),
            ),
            ("src/auth/__init__.py", ""),
            ("src/auth/use.py", "from src.shared.mixed import a2\nX = a2()\n"),
            ("src/billing/__init__.py", ""),
            ("src/billing/use.py", "from src.shared.mixed import b2\nY = b2()\n"),
        ];
        for (path, text) in files {
            repo.write(path, text);
        }
        let paths = repo.paths(&files.map(|(path, _)| path));
        let mut outcomes = no_outcomes();
        let mut checked = CheckedOutcome::new(Vec::new());
        checked.cohesion_facts = Some(("a1,a2|b1,b2".to_string(), String::new()));
        outcomes.insert("src/shared/mixed.py".to_string(), Outcome::Checked(checked));
        let findings = check_module_cohesion_at(&context(&paths, &outcomes), repo.root());
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "src/shared/mixed.py");

        let Some(Outcome::Checked(checked)) = outcomes.get_mut("src/shared/mixed.py") else {
            panic!("checked outcome");
        };
        checked.cohesion_facts = Some((String::new(), String::new()));
        assert!(check_module_cohesion_at(&context(&paths, &outcomes), repo.root()).is_empty());
    }

    #[test]
    fn flags_three_disjoint_python_groups_as_error() {
        let repo = TempRepo::new("cohesion-three");
        let files = [
            ("src/__init__.py", ""),
            ("src/shared/__init__.py", ""),
            (
                "src/shared/kitchen_sink.py",
                concat!(
                    "def a1() -> int:\n    return 1\n",
                    "def a2() -> int:\n    return a1()\n",
                    "def b1() -> int:\n    return 2\n",
                    "def b2() -> int:\n    return b1()\n",
                    "def c1() -> int:\n    return 3\n",
                    "def c2() -> int:\n    return c1()\n",
                ),
            ),
            ("src/alpha/__init__.py", ""),
            ("src/alpha/use.py", "from src.shared.kitchen_sink import a2\nX = a2()\n"),
            ("src/beta/__init__.py", ""),
            ("src/beta/use.py", "from src.shared.kitchen_sink import b2\nY = b2()\n"),
            ("src/gamma/__init__.py", ""),
            ("src/gamma/use.py", "from src.shared.kitchen_sink import c2\nZ = c2()\n"),
        ];
        for (path, text) in files {
            repo.write(path, text);
        }
        let paths = repo.paths(&files.map(|(path, _)| path));
        let outcomes = no_outcomes();
        let findings = check_module_cohesion_at(&context(&paths, &outcomes), repo.root());
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].severity, Severity::Error);
        assert!(findings[0].message.contains("holds 3 unrelated symbol groups"));
    }

    #[test]
    fn namespace_coimport_and_overlapping_directories_mask_splits() {
        let repo = TempRepo::new("cohesion-masks");
        let files = [
            (
                "src/shared/co.ts",
                "export const a1 = 1;\nexport const a2 = () => a1;\nexport const b1 = 2;\nexport const b2 = () => b1;\n",
            ),
            (
                "src/auth/use.ts",
                "import { a2 } from '../shared/co';\nexport const x = a2();\n",
            ),
            (
                "src/billing/use.ts",
                "import { b2 } from '../shared/co';\nexport const y = b2();\n",
            ),
            (
                "src/orders/both.ts",
                "import * as co from '../shared/co';\nexport const z = co.a2() + co.b2();\n",
            ),
            (
                "src/shared/overlap.ts",
                "export const a1 = 1;\nexport const a2 = () => a1;\nexport const b1 = 2;\nexport const b2 = () => b1;\n",
            ),
            (
                "src/orders/first.ts",
                "import { a2 } from '../shared/overlap';\nexport const x = a2();\n",
            ),
            (
                "src/orders/second.ts",
                "import { b2 } from '../shared/overlap';\nexport const y = b2();\n",
            ),
        ];
        for (path, text) in files {
            repo.write(path, text);
        }
        let paths = repo.paths(&files.map(|(path, _)| path));
        let outcomes = no_outcomes();
        assert!(check_module_cohesion_at(&context(&paths, &outcomes), repo.root()).is_empty());
    }

    #[test]
    fn test_coimport_does_not_mask_production_split() {
        let repo = TempRepo::new("cohesion-test-import");
        let files = [
            ("src/__init__.py", ""),
            ("src/shared/__init__.py", ""),
            (
                "src/shared/mixed.py",
                concat!(
                    "def a1() -> int:\n    return 1\n",
                    "def a2() -> int:\n    return a1()\n",
                    "def b1() -> int:\n    return 2\n",
                    "def b2() -> int:\n    return b1()\n",
                ),
            ),
            ("src/auth/__init__.py", ""),
            ("src/auth/use.py", "from src.shared.mixed import a2\nX = a2()\n"),
            ("src/billing/__init__.py", ""),
            ("src/billing/use.py", "from src.shared.mixed import b2\nY = b2()\n"),
            (
                "tests/test_mixed.py",
                "from src.shared.mixed import a2, b2\nassert a2() + b2() == 3\n",
            ),
        ];
        for (path, text) in files {
            repo.write(path, text);
        }
        let paths = repo.paths(&files.map(|(path, _)| path));
        let outcomes = no_outcomes();
        let findings = check_module_cohesion_at(&context(&paths, &outcomes), repo.root());
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "src/shared/mixed.py");
    }

    #[test]
    fn python_assignments_and_type_aliases_bridge_public_functions() {
        let source = concat!(
            "type ReasonOutcome = encoded_outcome | outcome_record\n",
            "REASON_OUTCOMES: dict[str, type[ReasonOutcome]] = {}\n",
            "OUTCOME_KINDS = REASON_OUTCOMES\n",
            "def encoded_outcome() -> int:\n    return 1\n",
            "def outcome_record() -> int:\n    return 2\n",
            "def decoded_body() -> int:\n    return encoded_outcome()\n",
            "def decoded_checked() -> int:\n    return outcome_record()\n",
            "def decoded_finding() -> dict:\n    return REASON_OUTCOMES\n",
            "def decoded_outcome() -> dict:\n    return OUTCOME_KINDS\n",
        );
        assert_eq!(python_clusters(source), "");
        assert_eq!(
            extract_cohesion_facts("src/pristine/reports/outcome_lines.py", source),
            Some((String::new(), String::new()))
        );
        let actual = include_str!("../../../../../src/pristine/reports/outcome_lines.py");
        assert_eq!(python_clusters(actual), "");
    }

    #[test]
    fn tree_based_extraction_matches_legacy_extraction() {
        let source = concat!(
            "def a1() -> int:\n    return 1\n",
            "def a2() -> int:\n    return a1()\n",
            "def b1() -> int:\n    return 2\n",
            "def b2() -> int:\n    return b1()\n",
        );
        let tree = parse_python_ast(source).expect("parse fixture");
        assert_eq!(
            extract_cohesion_facts_with_tree("src/shared/mixed.py", source, &tree),
            extract_cohesion_facts("src/shared/mixed.py", source)
        );
        assert_eq!(
            extract_cohesion_facts_with_tree("src/shared/mixed.py", source, &tree),
            Some(("a1,a2|b1,b2".to_string(), String::new()))
        );

        for (source, expected) in [
            (
                concat!(
                    "def b2() -> int:\n    return 2\n",
                    "def a2() -> int:\n    return 2\n",
                    "def b1() -> int:\n    return 1\n",
                    "def a1() -> int:\n    return 1\n",
                ),
                "a1|a2|b1|b2",
            ),
            (
                concat!(
                    "def a1() -> int:\n    return 1\n",
                    "def a2() -> int:\n    return a1()\n",
                    "def a3() -> int:\n    return a2()\n",
                    "def a4() -> int:\n    return a3()\n",
                ),
                "",
            ),
            (
                concat!(
                    "def _shared() -> int:\n    return 1\n",
                    "def a1() -> int:\n    return _shared()\n",
                    "def a2() -> int:\n    return _shared()\n",
                    "def b1() -> int:\n    return _shared()\n",
                    "def b2() -> int:\n    return _shared()\n",
                ),
                "",
            ),
        ] {
            let tree = parse_python_ast(source).expect("parse fixture");
            assert_eq!(python_clusters_with_tree(source, &tree), expected);
        }
    }
}
