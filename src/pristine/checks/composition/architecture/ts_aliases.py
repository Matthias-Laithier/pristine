import os
import posixpath
from collections.abc import Iterable

from pristine.imports.script_imports import edges, tsconfig


def matches_ts_rule(specifier: str, rule: tsconfig.TsPathRule) -> bool:
    if rule.pattern == "*":
        return has_local_target(rule.base_dir, (target.replace("*", specifier, 1) for target in rule.targets))
    if not rule.has_wildcard:
        return specifier == rule.pattern
    return (
        specifier.startswith(rule.prefix)
        and specifier.endswith(rule.suffix)
        and len(specifier) >= len(rule.prefix) + len(rule.suffix)
    )


def has_local_target(base: str, targets: Iterable[str]) -> bool:
    candidates = (posixpath.normpath(posixpath.join(base, target)) for target in targets)
    return any(os.path.isfile(path) for cand in candidates for path in edges.candidate_paths(cand))


def is_ts_alias(specifier: str, config: tsconfig.TsPathConfig) -> bool:
    return any(matches_ts_rule(specifier, rule) for rule in config.rules) or any(
        has_local_target(base, (specifier,)) for base in config.base_dirs
    )
