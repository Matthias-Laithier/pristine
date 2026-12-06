import os
import posixpath
from dataclasses import dataclass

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

type AliasResolver = tuple[TsPathConfig, dict[str, str | None]]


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
        self.alias_resolvers: dict[str, AliasResolver | None] = {}
        self.relative: dict[str, dict[str, str | None]] = {}
        self.aliases: dict[int, dict[str, str | None]] = {}

    def aliases_in(self, directory: str) -> AliasResolver | None:
        if directory in self.alias_resolvers:
            return self.alias_resolvers[directory]
        config = self.lookup.find(directory, base_dir=self.current)
        entry = None if config is None else (config, self.aliases_for(config))
        self.alias_resolvers[directory] = entry
        return entry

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
        targets = alias_targets(specifier, config, self.current)
        target = next((hit for item in targets if (hit := self.target_index.get(item)) is not None), None)
        alias_cache[specifier] = target
        return target


@dataclass(slots=True)
class _DirState:
    directory: str
    rel_cache: dict[str, str | None] | None = None
    aliases: AliasResolver | None = None
    aliases_loaded: bool = False


def _resolve_relative_miss(specifier: str, state: _DirState, resolver: _EdgeResolver) -> str | None:
    rel_cache = state.rel_cache
    if rel_cache is None:
        rel_cache = state.rel_cache = resolver.relative_for(state.directory)
    if specifier in rel_cache:
        return rel_cache[specifier]
    target = rel_cache[specifier] = resolver.target_index.get(fast_norm(state.directory, specifier))
    return target


def _resolve_alias_miss(specifier: str, state: _DirState, resolver: _EdgeResolver) -> str | None:
    if not state.aliases_loaded:
        state.aliases = resolver.aliases_in(state.directory)
        state.aliases_loaded = True
    if state.aliases is None:
        return None
    config, alias_cache = state.aliases
    return (
        alias_cache[specifier] if specifier in alias_cache else resolver.resolve_alias(config, alias_cache, specifier)
    )


def _append_file_edges(
    path: str, specifiers: list[tuple[str, int]], state: _DirState, resolver: _EdgeResolver, edges: list[ImportEdge]
) -> None:
    append_edge, edge_cls = edges.append, ImportEdge
    rel_cache, aliases = state.rel_cache, state.aliases
    for specifier, line in specifiers:
        if specifier and specifier[0] == "." and (specifier.startswith(("./", "../")) or specifier in {".", ".."}):
            target = (
                rel_cache[specifier]
                if rel_cache is not None and specifier in rel_cache
                else _resolve_relative_miss(specifier, state, resolver)
            )
            rel_cache = state.rel_cache
        elif aliases is not None and specifier in aliases[1]:
            target = aliases[1][specifier]
        elif state.aliases_loaded and aliases is None:
            continue
        else:
            target = _resolve_alias_miss(specifier, state, resolver)
            aliases = state.aliases
        if target is not None:
            append_edge(edge_cls(path, target, line))


def read_script_edges(
    files: list[SourceFile], *, pre_extracted: dict[str, list[tuple[str, int]]] | None = None
) -> list[ImportEdge]:
    resolver = _EdgeResolver({file.path for file in files}, os.path.realpath(os.getcwd()))
    edges: list[ImportEdge] = []
    state: _DirState | None = None
    for file in files:
        path = file.path
        specs = pre_extracted.get(path) if pre_extracted is not None else None
        if specs is None:
            specs = raw_script_specifiers(file.text)
        if not specs:
            continue
        slash = path.rfind("/")
        directory = path[:slash] if slash > 0 else ("/" if slash == 0 else "")
        if state is None or state.directory != directory:
            state = _DirState(directory)
        _append_file_edges(path, specs, state, resolver, edges)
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
