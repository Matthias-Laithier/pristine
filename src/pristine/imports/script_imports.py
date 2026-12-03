import posixpath
import re
from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import Path

from pristine.imports.edges import ImportEdge, SourceFile
from pristine.project.strictness.jsonc import parse_jsonc
from pristine.syntax.match_groups import group_text

SCRIPT_SUFFIXES = (".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts")
TSCONFIG_NAMES = ("tsconfig.json", "tsconfig.app.json", "jsconfig.json")
INDEX_MODULE = "index"
TEMPLATE_INTERPOLATION = "${"
RELATIVE_SPECIFIER = re.compile(r"\.\.?(/|$)")
COMPILED_TO_SOURCE_SUFFIXES = {".js": (".ts", ".tsx"), ".jsx": (".tsx",), ".mjs": (".mts",), ".cjs": (".cts",)}
MEMBER_ACCESS_CHARACTERS = frozenset("_$.")
SPECIFIER = r"(?P<{name}_quote>['\"`])(?P<{name}>[^'\"`\n]+)(?P={name}_quote)"
SCRIPT_TOKENS = re.compile(
    "|".join(
        [
            r"//[^\n]*",
            r"/\*.*?\*/",
            r"(?:import|export|require)(?:"
            + r"\s+[\w$*{}\s,]*?\bfrom\s*"
            + SPECIFIER.format(name="clause")
            + r"|\s*"
            + SPECIFIER.format(name="bare")
            + r"|\s*\(\s*"
            + SPECIFIER.format(name="call")
            + r"\s*[,)])",
            r"'(?:\\.|[^'\\\n])*'",
            r"\"(?:\\.|[^\"\\\n])*\"",
            r"`(?:\\.|[^`\\])*`",
        ]
    ),
    re.DOTALL,
)


def is_member_access(text: str, position: int) -> bool:
    previous = text[position - 1 : position]
    return previous.isalnum() or previous in MEMBER_ACCESS_CHARACTERS


def module_specifier(token: re.Match[str], *, relative_only: bool = True) -> str | None:
    specifier = group_text(token, "clause") or group_text(token, "bare") or group_text(token, "call")
    if specifier is None or TEMPLATE_INTERPOLATION in specifier or is_member_access(token.string, token.start()):
        return None
    if not relative_only:
        return specifier
    return specifier if RELATIVE_SPECIFIER.match(specifier) else None


@dataclass(frozen=True)
class TsPathConfig:
    base_dir: str
    has_base_url: bool
    paths: tuple[tuple[str, tuple[str, ...]], ...]


def _all_specifiers(text: str) -> Iterator[tuple[str, int]]:
    line = 1
    previous_start = 0
    for token in SCRIPT_TOKENS.finditer(text):
        line += text.count("\n", previous_start, token.start())
        previous_start = token.start()
        specifier = module_specifier(token, relative_only=False)
        if specifier is not None:
            yield specifier, line


def relative_specifiers(text: str) -> Iterator[tuple[str, int]]:
    for specifier, line in _all_specifiers(text):
        if RELATIVE_SPECIFIER.match(specifier):
            yield specifier, line


def script_external_imports(text: str) -> list[tuple[str, int]]:
    return [(specifier, line) for specifier, line in _all_specifiers(text) if not RELATIVE_SPECIFIER.match(specifier)]


def _read_tsconfig_json(path: Path) -> dict[str, object] | None:
    try:
        parsed = parse_jsonc(path.read_text(encoding="utf-8", errors="replace"))
    except OSError, ValueError:
        return None
    return dict[str, object](parsed) if isinstance(parsed, dict) else None


def _extract_paths(raw_paths: object) -> tuple[tuple[str, tuple[str, ...]], ...]:
    if not isinstance(raw_paths, dict):
        return ()
    return tuple(
        (pattern, clean)
        for pattern, targets in raw_paths.items()
        if isinstance(pattern, str)
        and isinstance(targets, list)
        and (clean := tuple(item for item in targets if isinstance(item, str)))
    )


def _norm(base_dir: str, relative: str) -> str:
    return posixpath.normpath(posixpath.join(base_dir, relative))


def _load_tsconfig_chain(config_path: Path, seen: frozenset[Path] = frozenset()) -> TsPathConfig | None:
    resolved = config_path.resolve()
    data = None if resolved in seen or not resolved.is_file() else _read_tsconfig_json(resolved)
    if data is None:
        return None
    raw_compiler = data.get("compilerOptions")
    compiler = dict[str, object](raw_compiler) if isinstance(raw_compiler, dict) else {}
    config_dir, raw_base = config_path.parent.as_posix(), compiler.get("baseUrl")
    has_base_url = isinstance(raw_base, str) and bool(raw_base.strip())
    base_dir = _norm(config_dir, raw_base) if isinstance(raw_base, str) else config_dir
    entries, extends = _extract_paths(compiler.get("paths")), data.get("extends")
    if not entries and isinstance(extends, str) and extends.startswith("."):
        parent = extends if extends.endswith(".json") else f"{extends}.json"
        if (inherited := _load_tsconfig_chain(config_path.parent / parent, seen | {resolved})) is not None:
            return inherited
    return TsPathConfig(base_dir, has_base_url, entries) if entries or has_base_url else None


def _dir_ts_config(directory: Path) -> TsPathConfig | None:
    return next((cfg for name in TSCONFIG_NAMES if (cfg := _load_tsconfig_chain(directory / name)) is not None), None)


def _find_ts_config(directory: str, cache: dict[str, TsPathConfig | None]) -> TsPathConfig | None:
    if directory in cache:
        return cache[directory]
    found: TsPathConfig | None = None
    for candidate in (Path(directory or "."), *Path(directory or ".").parents):
        found = _dir_ts_config(candidate)
        if found is not None or (candidate / ".git").exists():
            break
    cache[directory] = found
    return found


def _match_path_pattern(specifier: str, pattern: str, targets: tuple[str, ...], base_dir: str) -> Iterator[str]:
    if "*" not in pattern:
        return iter(_norm(base_dir, target) for target in targets) if specifier == pattern else iter(())
    prefix, suffix = pattern.split("*", 1)
    if not (
        specifier.startswith(prefix) and specifier.endswith(suffix) and len(specifier) >= len(prefix) + len(suffix)
    ):
        return iter(())
    matched = specifier[len(prefix) : len(specifier) - len(suffix) if suffix else None]
    return iter(_norm(base_dir, target.replace("*", matched, 1)) for target in targets)


def _alias_targets(specifier: str, config: TsPathConfig) -> Iterator[str]:
    for pattern, targets in config.paths:
        yield from _match_path_pattern(specifier, pattern, targets, config.base_dir)
    if config.has_base_url:
        yield _norm(config.base_dir, specifier)


def candidate_paths(target: str) -> Iterator[str]:
    if posixpath.splitext(target)[1] in SCRIPT_SUFFIXES:
        yield target
    yield from (f"{target}{suffix}" for suffix in SCRIPT_SUFFIXES)
    yield from (posixpath.join(target, f"{INDEX_MODULE}{suffix}") for suffix in SCRIPT_SUFFIXES)
    stem, suffix = posixpath.splitext(target)
    yield from (f"{stem}{source_suffix}" for source_suffix in COMPILED_TO_SOURCE_SUFFIXES.get(suffix, ()))


def resolve_specifier(
    importer: str, specifier: str, known_paths: set[str], config: TsPathConfig | None = None
) -> str | None:
    targets = (
        [_norm(posixpath.dirname(importer), specifier)]
        if RELATIVE_SPECIFIER.match(specifier)
        else ([] if config is None else list(_alias_targets(specifier, config)))
    )
    return next((path for target in targets for path in candidate_paths(target) if path in known_paths), None)


def read_script_edges(files: list[SourceFile]) -> list[ImportEdge]:
    known_paths = {file.path for file in files}
    config_cache: dict[str, TsPathConfig | None] = {}
    edges: list[ImportEdge] = []
    for file in files:
        config = _find_ts_config(posixpath.dirname(file.path), config_cache)
        resolved = [
            (resolve_specifier(file.path, specifier, known_paths, config), line)
            for specifier, line in _all_specifiers(file.text)
        ]
        edges.extend(ImportEdge(file.path, target, line) for target, line in resolved if target is not None)
    return edges
