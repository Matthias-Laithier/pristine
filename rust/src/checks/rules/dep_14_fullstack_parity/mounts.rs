use std::collections::{BTreeMap, BTreeSet};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::reports::outcomes::Outcome;
pub(super) use crate::reports::outcomes::RustBackendFacts as RustFacts;

use crate::imports::barrels::is_pure_barrel;
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::paths::basename;

pub const CHECK_ID: &str = "DEP-14";
const BARREL_MARKERS: &[&str] = &["import", "__all__", "\"", "'", "#"];

pub(super) type Route = (String, String, String, usize);
pub(super) type Facts = BTreeMap<String, PyFacts>;
pub(super) type Roots = BTreeMap<String, String>;
pub(super) type Mounted = BTreeMap<(String, String), BTreeSet<String>>;
pub(super) type Checked = BTreeSet<String>;
pub(super) type Modules = FxHashSet<String>;
pub(super) type Outcomes = FxHashMap<String, Outcome>;

#[derive(Debug, Clone, Default)]
pub(super) struct PyFacts {
    pub(super) routers: FxHashMap<String, (usize, String)>,
    pub(super) routes: Vec<Route>,
    pub(super) has_include: bool,
    pub(super) mounts: Vec<(String, String)>,
    pub(super) imports: FxHashMap<String, (usize, Option<String>)>,
    pub(super) settings: FxHashMap<String, (usize, String)>,
}

pub(super) type RustFactsMap = BTreeMap<String, RustFacts>;
pub(super) fn is_skipped(outcomes: &Outcomes, path: &str) -> bool {
    !matches!(outcomes.get(path), None | Some(Outcome::Checked(_)))
}

type ByLine = BTreeMap<(String, usize), BTreeSet<String>>;
type BarrelOut = BTreeMap<String, BTreeSet<String>>;

fn is_barrel_source(path: &str, source: &SourceFile) -> bool {
    let text = source.text();
    (text.trim().is_empty() || BARREL_MARKERS.iter().any(|m| text.contains(m))) && is_pure_barrel(path, text)
}

fn is_py_barrel(
    path: &str,
    sources: &FxHashMap<String, SourceFile>,
    outcomes: &Outcomes,
    cache: &mut FxHashMap<String, bool>,
) -> bool {
    *cache.entry(path.to_string()).or_insert_with(|| {
        basename(path) == "__init__.py"
            && !is_skipped(outcomes, path)
            && sources.get(path).is_some_and(|source| is_barrel_source(path, source))
    })
}

fn expand_registered_barrels(
    registered: &mut Modules,
    sources: &FxHashMap<String, SourceFile>,
    edges: &[ImportEdge],
    outcomes: &Outcomes,
) -> Modules {
    let mut cache = FxHashMap::default();
    for edge in edges {
        if registered.contains(&edge.source) && is_py_barrel(&edge.source, sources, outcomes, &mut cache) {
            registered.insert(edge.target.clone());
        }
    }
    registered
        .iter()
        .filter(|path| is_py_barrel(path, sources, outcomes, &mut cache))
        .cloned()
        .collect()
}

pub(super) fn registered_modules(
    facts: &Facts,
    sources: &FxHashMap<String, SourceFile>,
    edges: &[ImportEdge],
    outcomes: &Outcomes,
) -> (Modules, Modules) {
    let apps: Modules = facts
        .iter()
        .filter(|(_, info)| info.has_include)
        .map(|(path, _)| path.clone())
        .collect();
    if apps.is_empty() {
        return (Modules::default(), Modules::default());
    }
    let mut registered: Modules = edges
        .iter()
        .filter(|edge| apps.contains(&edge.source))
        .map(|edge| edge.target.clone())
        .collect();
    let barrels = expand_registered_barrels(&mut registered, sources, edges, outcomes);
    (registered, barrels)
}

fn edge_targets(apps: &Modules, edges: &[ImportEdge], barrels: &Modules) -> (ByLine, BarrelOut) {
    let mut by_line = ByLine::new();
    let mut barrel_out = BarrelOut::new();
    for edge in edges {
        if apps.contains(&edge.source) {
            by_line
                .entry((edge.source.clone(), edge.line))
                .or_default()
                .insert(edge.target.clone());
        }
        if barrels.contains(&edge.source) {
            barrel_out
                .entry(edge.source.clone())
                .or_default()
                .insert(edge.target.clone());
        }
    }
    (by_line, barrel_out)
}

struct Expander<'a> {
    facts: &'a Facts,
    by_line: &'a ByLine,
    barrel_out: &'a BarrelOut,
}

fn split_argument(argument: &str) -> (&str, Option<&str>) {
    argument
        .split_once('.')
        .map_or((argument, None), |(head, tail)| (head, Some(tail)))
}

impl Expander<'_> {
    fn key(&self, module: &str, symbol: Option<&str>) -> String {
        symbol
            .filter(|symbol| {
                self.facts
                    .get(module)
                    .is_some_and(|info| info.routers.contains_key(*symbol))
            })
            .unwrap_or("*")
            .to_string()
    }

    fn entries(&self, path: &str, line: usize, argument: &str, imported: &Option<String>) -> Vec<(String, String)> {
        let (_, tail) = split_argument(argument);
        let symbol = tail
            .map(|tail| tail.rsplit('.').next().unwrap_or("").to_string())
            .or_else(|| imported.clone());
        let targets = self.by_line.get(&(path.to_string(), line));
        let mut expanded = targets.cloned().unwrap_or_default();
        for target in targets.into_iter().flatten() {
            expanded.extend(self.barrel_out.get(target).into_iter().flatten().cloned());
        }
        expanded
            .into_iter()
            .map(|module| {
                let key = self.key(&module, symbol.as_deref());
                (module, key)
            })
            .collect()
    }
}

fn record_mounts(path: &str, info: &PyFacts, expander: &Expander<'_>, mounted: &mut Mounted) {
    for (argument, prefix) in &info.mounts {
        let (head, tail) = split_argument(argument);
        if tail.is_none() && info.routers.contains_key(head) {
            mounted
                .entry((path.to_string(), head.to_string()))
                .or_default()
                .insert(prefix.clone());
        }
        let Some((line, imported)) = info.imports.get(head) else {
            continue;
        };
        for (module, key) in expander.entries(path, *line, argument, imported) {
            mounted.entry((module, key)).or_default().insert(prefix.clone());
        }
    }
}

pub(super) fn mount_prefixes(facts: &Facts, edges: &[ImportEdge], barrels: &Modules) -> Mounted {
    let apps: Modules = facts
        .iter()
        .filter(|(_, info)| !info.mounts.is_empty())
        .map(|(path, _)| path.clone())
        .collect();
    let (by_line, barrel_out) = edge_targets(&apps, edges, barrels);
    let expander = Expander {
        facts,
        by_line: &by_line,
        barrel_out: &barrel_out,
    };
    let mut mounted = Mounted::new();
    for (path, info) in facts {
        record_mounts(path, info, &expander, &mut mounted);
    }
    mounted
}
