import os
import posixpath
import re
from collections.abc import Iterator

from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.script_imports.tsconfig import TsConfigLookup, TsPathConfig, alias_targets
from pristine.syntax.match_groups import group_text

SCRIPT_SUFFIXES = (".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts")
INDEX_MODULE = "index"
TEMPLATE_INTERPOLATION = "${"
RELATIVE_SPECIFIER = re.compile(r"\.\.?(/|$)")
COMPILED_TO_SOURCE_SUFFIXES = {".js": (".ts", ".tsx"), ".jsx": (".tsx",), ".mjs": (".mts",), ".cjs": (".cts",)}
MEMBER_ACCESS_CHARACTERS = frozenset("_$.")
SPECIFIER = r"(?P<{name}_quote>['\"`])(?P<{name}>[^'\"`\n]+)(?P={name}_quote)"
_IDENT = r"(?!import\b|export\b|require\b)[\w$]+"
_STAR_CLAUSE = r"\*(?:\s+as\s+" + _IDENT + r")?"
_NAMED_CLAUSE = r"\{\s*(?:" + _IDENT + r"(?:(?:\s*,\s*|\s+)" + _IDENT + r")*\s*,?\s*)?\}"
_BINDING_CLAUSE = (
    r"(?:"
    + _STAR_CLAUSE
    + r"|"
    + _NAMED_CLAUSE
    + r"|"
    + _IDENT
    + r"(?:\s*,\s*(?:"
    + _STAR_CLAUSE
    + r"|"
    + _NAMED_CLAUSE
    + r"))?)"
)
TOP_LEVEL_TYPE_IMPORT = re.compile(r"^(?:import|export)\s+type\s+(?!from\b)[\w$*{]")
NAMED_ONLY_IMPORT = re.compile(r"^(?:import|export)\s*\{\s*(?P<body>[^}]*)\}\s*from\b")
TYPE_NAMED_SPECIFIER = re.compile(r"type\s+(?:(?!as\b)[\w$]+|[\w$]+\s+as\s+[\w$]+)")
SCRIPT_TOKENS = re.compile(
    "|".join(
        [
            r"//[^\n]*",
            r"/\*.*?\*/",
            r"new\s+URL\s*\(\s*" + SPECIFIER.format(name="url") + r"\s*,\s*import\.meta\.url\s*\)",
            r"(?:import|export)\s+(?:type\s+)?" + _BINDING_CLAUSE + r"\s*\bfrom\s*" + SPECIFIER.format(name="clause"),
            r"import\s*" + SPECIFIER.format(name="bare"),
            r"(?:import|require)\s*\(\s*" + SPECIFIER.format(name="call") + r"\s*[,)]",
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
    specifier = (
        group_text(token, "clause")
        or group_text(token, "bare")
        or group_text(token, "call")
        or group_text(token, "url")
    )
    if specifier is None or TEMPLATE_INTERPOLATION in specifier or is_member_access(token.string, token.start()):
        return None
    if not relative_only:
        return specifier
    return specifier if RELATIVE_SPECIFIER.match(specifier) else None


def _is_type_only_statement(statement: str) -> bool:
    if TOP_LEVEL_TYPE_IMPORT.match(statement) is not None:
        return True
    named = NAMED_ONLY_IMPORT.match(statement)
    if named is None:
        return False
    items = [item.strip() for item in named.group("body").split(",") if item.strip()]
    return bool(items) and all(TYPE_NAMED_SPECIFIER.fullmatch(item) is not None for item in items)


def _all_specifiers(text: str, *, runtime_only: bool = False) -> Iterator[tuple[str, int]]:
    line = 1
    previous_start = 0
    for token in SCRIPT_TOKENS.finditer(text):
        line += text.count("\n", previous_start, token.start())
        previous_start = token.start()
        if runtime_only and _is_type_only_statement(token.group(0)):
            continue
        specifier = module_specifier(token, relative_only=False)
        if specifier is not None:
            yield specifier, line


def relative_specifiers(text: str) -> Iterator[tuple[str, int]]:
    for specifier, line in _all_specifiers(text):
        if RELATIVE_SPECIFIER.match(specifier):
            yield specifier, line


def script_external_imports(text: str, *, runtime_only: bool = False) -> list[tuple[str, int]]:
    return [
        (specifier, line)
        for specifier, line in _all_specifiers(text, runtime_only=runtime_only)
        if not RELATIVE_SPECIFIER.match(specifier)
    ]


def _norm(base_dir: str, relative: str) -> str:
    return posixpath.normpath(posixpath.join(base_dir, relative))


def candidate_paths(target: str) -> Iterator[str]:
    if posixpath.splitext(target)[1] in SCRIPT_SUFFIXES:
        yield target
    yield from (f"{target}{suffix}" for suffix in SCRIPT_SUFFIXES)
    yield from (posixpath.join(target, f"{INDEX_MODULE}{suffix}") for suffix in SCRIPT_SUFFIXES)
    stem, suffix = posixpath.splitext(target)
    yield from (f"{stem}{source_suffix}" for source_suffix in COMPILED_TO_SOURCE_SUFFIXES.get(suffix, ()))


def resolve_specifier(
    importer: str,
    specifier: str,
    known_paths: set[str],
    config: TsPathConfig | None = None,
    current: str | None = None,
) -> str | None:
    targets = (
        [_norm(posixpath.dirname(importer), specifier)]
        if RELATIVE_SPECIFIER.match(specifier)
        else ([] if config is None else list(alias_targets(specifier, config, current)))
    )
    return next((path for target in targets for path in candidate_paths(target) if path in known_paths), None)


def read_script_edges(files: list[SourceFile]) -> list[ImportEdge]:
    known_paths = {file.path for file in files}
    current = os.path.realpath(os.getcwd())
    config_cache: dict[str, TsPathConfig | None] = {}
    lookup = TsConfigLookup()
    edges: list[ImportEdge] = []
    for file in files:
        directory = posixpath.dirname(file.path)
        if directory not in config_cache:
            config_cache[directory] = lookup.find(directory)
        config = config_cache[directory]
        resolved = [
            (resolve_specifier(file.path, specifier, known_paths, config, current), line)
            for specifier, line in _all_specifiers(file.text)
        ]
        edges.extend(ImportEdge(file.path, target, line) for target, line in resolved if target is not None)
    return edges
