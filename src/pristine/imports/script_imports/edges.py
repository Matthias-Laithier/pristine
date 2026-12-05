import os
import posixpath
from collections.abc import Callable
from functools import partial

from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.script_imports.specifiers import (
    RELATIVE_SPECIFIER,
    is_relative_specifier,
    raw_script_specifiers,
    relative_specifiers,
    script_external_imports,
)
from pristine.imports.script_imports.targets import SCRIPT_SUFFIXES, build_target_index, candidate_paths, fast_norm
from pristine.imports.script_imports.tsconfig import TsPathConfig, active_tsconfig_lookup, alias_targets


def resolve_specifier(
    importer: str,
    specifier: str,
    known_paths: set[str],
    config: TsPathConfig | None = None,
    current: str | None = None,
) -> str | None:
    directory = posixpath.dirname(importer)
    targets = (
        [fast_norm(directory, specifier)]
        if is_relative_specifier(specifier)
        else ([] if config is None else list(alias_targets(specifier, config, current)))
    )
    return next((path for target in targets for path in candidate_paths(target) if path in known_paths), None)


class _EdgeResolver:
    def __init__(self, known_paths: set[str], current: str) -> None:
        self.target_index = build_target_index(known_paths)
        self.current = current
        self.lookup = active_tsconfig_lookup()
        self.alias_resolvers: dict[str, Callable[[str], str | None] | None] = {}
        self.relative: dict[str, dict[str, str | None]] = {}
        self.aliases: dict[int, dict[str, str | None]] = {}

    def aliases_in(self, directory: str) -> Callable[[str], str | None] | None:
        if directory in self.alias_resolvers:
            return self.alias_resolvers[directory]
        config = self.lookup.find(directory, base_dir=self.current)
        resolve = None if config is None else partial(self.resolve_alias, config, self.aliases_for(config))
        self.alias_resolvers[directory] = resolve
        return resolve

    def relative_for(self, directory: str) -> dict[str, str | None]:
        cached = self.relative.get(directory)
        if cached is None:
            cached = {}
            self.relative[directory] = cached
        return cached

    def aliases_for(self, config: TsPathConfig) -> dict[str, str | None]:
        key = id(config)
        cached = self.aliases.get(key)
        if cached is None:
            cached = {}
            self.aliases[key] = cached
        return cached

    def resolve_alias(self, config: TsPathConfig, alias_cache: dict[str, str | None], specifier: str) -> str | None:
        target = alias_cache.get(specifier)
        if target is None and specifier not in alias_cache:
            targets = alias_targets(specifier, config, self.current)
            target = next((hit for item in targets if (hit := self.target_index.get(item)) is not None), None)
            alias_cache[specifier] = target
        return target

    def resolve_relative(self, directory: str, specifier: str, cache: dict[str, str | None]) -> str | None:
        if specifier not in cache:
            cache[specifier] = self.target_index.get(fast_norm(directory, specifier))
        return cache[specifier]


def _append_file_edges(
    path: str, specifiers: list[tuple[str, int]], resolver: _EdgeResolver, edges: list[ImportEdge]
) -> None:
    slash = path.rfind("/")
    directory = path[:slash] if slash > 0 else ("/" if slash == 0 else "")
    rel_cache: dict[str, str | None] | None = None
    aliases: Callable[[str], str | None] | None = None
    aliases_loaded = False
    append_edge, edge_cls = edges.append, ImportEdge
    for specifier, line in specifiers:
        if specifier and specifier[0] == "." and (specifier.startswith(("./", "../")) or specifier in (".", "..")):
            rel_cache = resolver.relative_for(directory) if rel_cache is None else rel_cache
            target = resolver.resolve_relative(directory, specifier, rel_cache)
        elif aliases_loaded:
            target = None if aliases is None else aliases(specifier)
        else:
            aliases = resolver.aliases_in(directory)
            aliases_loaded = True
            target = None if aliases is None else aliases(specifier)
        if target is not None:
            append_edge(edge_cls(path, target, line))


def read_script_edges(
    files: list[SourceFile], *, pre_extracted: dict[str, list[tuple[str, int]]] | None = None
) -> list[ImportEdge]:
    resolver = _EdgeResolver({file.path for file in files}, os.path.realpath(os.getcwd()))
    edges: list[ImportEdge] = []
    for file in files:
        path = file.path
        specs = pre_extracted.get(path) if pre_extracted is not None else None
        if specs is None:
            specs = raw_script_specifiers(file.text)
        if specs:
            _append_file_edges(path, specs, resolver, edges)
    return edges


__all__ = [
    "RELATIVE_SPECIFIER",
    "SCRIPT_SUFFIXES",
    "candidate_paths",
    "raw_script_specifiers",
    "read_script_edges",
    "relative_specifiers",
    "resolve_specifier",
    "script_external_imports",
]
