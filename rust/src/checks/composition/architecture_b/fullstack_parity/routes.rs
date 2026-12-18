use std::collections::{BTreeMap, BTreeSet};

use rustc_hash::FxHashMap;

use super::mounts::{CHECK_ID, Checked, Facts, Modules, Mounted, PyFacts, Roots, Route};
use super::python_facts::{file_router_prefix, norm_route};
use crate::reports::findings::{Finding, Severity};

type Sites = BTreeMap<(String, String, String), Vec<(String, usize)>>;

type SettingsFiles = BTreeMap<String, (usize, String)>;
type SettingsByKey = BTreeMap<(String, String), SettingsFiles>;

fn setting_finding(path: &str, line: usize, raw: &str, files: &SettingsFiles) -> Finding {
    let others = files
        .keys()
        .filter(|other| other.as_str() != path)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    Finding::code(
        path,
        line,
        CHECK_ID,
        Severity::Warning,
        format!("BaseSettings field '{raw}' is also declared in {others}; consolidate env settings"),
    )
}

pub(super) fn duplicate_settings(facts: &Facts, roots: &Roots, checked: &Checked) -> Vec<Finding> {
    let mut by_key = SettingsByKey::new();
    for (path, info) in facts {
        for (key, entry) in &info.settings {
            by_key
                .entry((roots[path].clone(), key.clone()))
                .or_default()
                .insert(path.clone(), entry.clone());
        }
    }
    by_key
        .values()
        .filter(|files| files.len() > 1)
        .flat_map(|files| {
            files
                .iter()
                .filter(|(path, _)| checked.contains(*path))
                .map(|(path, (line, raw))| setting_finding(path, *line, raw, files))
        })
        .collect()
}

struct SiteBuilder<'a> {
    mounted: &'a Mounted,
    roots: &'a Roots,
    file_prefixes: FxHashMap<String, String>,
    sites: Sites,
}

fn prefixes_for(path: &str, receiver: &str, file_prefix: Option<&String>, mounted: &Mounted) -> BTreeSet<String> {
    if let Some(prefix) = file_prefix {
        return BTreeSet::from([prefix.clone()]);
    }
    mounted
        .get(&(path.to_string(), receiver.to_string()))
        .filter(|prefixes| !prefixes.is_empty())
        .or_else(|| {
            mounted
                .get(&(path.to_string(), "*".to_string()))
                .filter(|prefixes| !prefixes.is_empty())
        })
        .cloned()
        .unwrap_or_else(|| BTreeSet::from([String::new()]))
}

impl SiteBuilder<'_> {
    fn add_route(&mut self, path: &str, info: &PyFacts, route: &Route) {
        let (receiver, method, raw, line) = route;
        let router_prefix = info
            .routers
            .get(receiver)
            .map(|(_, prefix)| prefix.as_str())
            .unwrap_or("");
        let file_prefix = self.file_prefixes.get(path);
        let prefixes = prefixes_for(path, receiver, file_prefix, self.mounted);
        for mount in prefixes {
            if !raw.starts_with('/')
                && !router_prefix.starts_with('/')
                && !mount.starts_with('/')
                && file_prefix.is_none()
            {
                continue;
            }
            let normalized = norm_route(&[&mount, router_prefix, raw]);
            let key = (self.roots[path].clone(), method.clone(), normalized);
            self.sites.entry(key).or_default().push((path.to_string(), *line));
        }
    }
}

fn collect_sites(facts: &Facts, mounted: &Mounted, roots: &Roots) -> Sites {
    let file_prefixes = facts
        .iter()
        .filter(|(_, info)| !info.routes.is_empty())
        .filter_map(|(path, _)| file_router_prefix(path).map(|prefix| (path.clone(), prefix)))
        .collect();
    let mut builder = SiteBuilder {
        mounted,
        roots,
        file_prefixes,
        sites: Sites::new(),
    };
    for (path, info) in facts {
        for route in &info.routes {
            builder.add_route(path, info, route);
        }
    }
    builder.sites
}

fn route_finding(method: &str, route: &str, entry: &(String, usize), entries: &[(String, usize)]) -> Finding {
    let (path, line) = entry;
    let mut others: BTreeSet<String> = entries
        .iter()
        .filter(|(other, _)| other != path)
        .map(|(other, _)| other.clone())
        .collect();
    if others.is_empty() {
        others.insert(path.to_string());
    }
    let others = others.into_iter().collect::<Vec<_>>().join(", ");
    Finding::code(
        path,
        *line,
        CHECK_ID,
        Severity::Error,
        format!("duplicate FastAPI route '{method} {route}' (also defined in {others})"),
    )
}

pub(super) fn route_findings(
    facts: &Facts,
    mounted: &Mounted,
    roots: &Roots,
    checked: &Checked,
) -> (Vec<Finding>, Modules) {
    let sites = collect_sites(facts, mounted, roots);
    let findings = sites
        .iter()
        .filter(|(_, entries)| entries.len() > 1)
        .flat_map(|((_, method, route), entries)| {
            entries
                .iter()
                .filter(|entry| checked.contains(&entry.0))
                .map(|entry| route_finding(method, route, entry, entries))
        })
        .collect();
    let backend_paths = sites.keys().map(|(_, _, route)| route.clone()).collect();
    (findings, backend_paths)
}

fn router_findings(path: &str, info: &PyFacts) -> Vec<Finding> {
    info.routers
        .iter()
        .filter(|(router, _)| info.routes.iter().any(|(receiver, _, _, _)| receiver == *router))
        .map(|(router, (line, _))| {
            Finding::code(
                path,
                *line,
                CHECK_ID,
                Severity::Error,
                format!("APIRouter '{router}' defines routes but is never registered with include_router()"),
            )
        })
        .collect()
}

pub(super) fn unregistered_routers(
    facts: &Facts,
    registered: &Modules,
    roots: &Roots,
    checked: &Checked,
) -> Vec<Finding> {
    let static_apps: Modules = facts
        .iter()
        .filter(|(_, info)| info.has_include)
        .map(|(path, _)| roots[path].clone())
        .collect();
    facts
        .iter()
        .filter(|(path, info)| {
            checked.contains(*path)
                && !info.routers.is_empty()
                && !info.has_include
                && !registered.contains(*path)
                && static_apps.contains(&roots[*path])
                && file_router_prefix(path).is_none()
        })
        .flat_map(|(path, info)| router_findings(path, info))
        .collect()
}
