use std::path::Path;
use std::sync::{Arc, PoisonError, RwLock};

use rustc_hash::FxHashMap;

use crate::imports::paths::{join, normpath};
use crate::imports::script_imports::targets::candidate_paths;
use crate::imports::script_imports::tsconfig_loader::{TsPathConfig, TsPathRule};

pub(super) type LocalTargetCache = Arc<RwLock<FxHashMap<String, bool>>>;

fn has_local_candidate(candidate: &str, cache: &LocalTargetCache) -> bool {
    if let Some(&hit) = cache.read().unwrap_or_else(PoisonError::into_inner).get(candidate) {
        return hit;
    }
    let exists = candidate_paths(candidate).iter().any(|path| Path::new(path).is_file());
    cache
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(candidate.to_string(), exists);
    exists
}

fn has_local_target(base: &str, targets: impl IntoIterator<Item = String>, cache: &LocalTargetCache) -> bool {
    targets.into_iter().any(|target| {
        let candidate = normpath(&join(base, &target));
        has_local_candidate(&candidate, cache)
    })
}

fn matches_ts_rule(specifier: &str, rule: &TsPathRule, cache: &LocalTargetCache) -> bool {
    if rule.pattern == "*" {
        return has_local_target(
            &rule.base_dir,
            rule.targets.iter().map(|target| target.replacen('*', specifier, 1)),
            cache,
        );
    }
    if !rule.has_wildcard {
        return specifier == rule.pattern;
    }
    specifier.starts_with(&rule.prefix)
        && specifier.ends_with(&rule.suffix)
        && specifier.chars().count() >= rule.prefix.chars().count() + rule.suffix.chars().count()
}

pub(super) fn is_alias(specifier: &str, config: Option<&TsPathConfig>, cache: &LocalTargetCache) -> bool {
    let Some(config) = config else {
        return false;
    };
    config.rules.iter().any(|rule| matches_ts_rule(specifier, rule, cache))
        || config
            .base_dirs
            .iter()
            .any(|base| has_local_target(base, [specifier.to_string()], cache))
}
