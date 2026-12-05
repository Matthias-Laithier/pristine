import os
import posixpath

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

_MISS = object()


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
        self.configs: dict[str, TsPathConfig | None] = {}
        self.relative: dict[tuple[str, str], str | None] = {}
        self.aliases: dict[tuple[TsPathConfig, str], str | None] = {}

    def config_for(self, directory: str) -> TsPathConfig | None:
        cached = self.configs.get(directory, _MISS)
        if cached is not _MISS:
            return cached if isinstance(cached, TsPathConfig) else None
        found = self.lookup.find(directory, base_dir=self.current)
        self.configs[directory] = found
        return found

    def resolve_relative(self, directory: str, specifier: str) -> str | None:
        key = (directory, specifier)
        cached = self.relative.get(key, _MISS)
        if cached is not _MISS:
            return cached if isinstance(cached, str) else None
        found = self.target_index.get(fast_norm(directory, specifier))
        self.relative[key] = found
        return found

    def resolve_alias(self, specifier: str, config: TsPathConfig) -> str | None:
        alias_key = (config, specifier)
        if (cached := self.aliases.get(alias_key, _MISS)) is not _MISS:
            return cached if isinstance(cached, str) else None
        targets = alias_targets(specifier, config, self.current)
        found = next((hit for target in targets if (hit := self.target_index.get(target)) is not None), None)
        self.aliases[alias_key] = found
        return found


def _append_file_edges(
    path: str, specifiers: list[tuple[str, int]], resolver: _EdgeResolver, edges: list[ImportEdge]
) -> None:
    slash = path.rfind("/")
    directory = path[:slash] if slash > 0 else ("/" if slash == 0 else "")
    config = resolver.config_for(directory)
    for specifier, line in specifiers:
        if specifier and specifier[0] == "." and (specifier.startswith(("./", "../")) or specifier in (".", "..")):
            target = resolver.resolve_relative(directory, specifier)
        elif config is not None:
            target = resolver.resolve_alias(specifier, config)
        else:
            continue
        if target is not None:
            edges.append(ImportEdge(path, target, line))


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
