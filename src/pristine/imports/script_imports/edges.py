import os
import posixpath
import re
from collections.abc import Iterator

from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.script_imports.tsconfig import TsPathConfig, active_tsconfig_lookup, alias_targets

SCRIPT_SUFFIXES = (".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts")
_SCRIPT_SUFFIX_SET = frozenset(SCRIPT_SUFFIXES)
INDEX_MODULE = "index"
TEMPLATE_INTERPOLATION = "${"
RELATIVE_SPECIFIER = re.compile(r"\.\.?(/|$)")
COMPILED_TO_SOURCE_SUFFIXES = {".js": (".ts", ".tsx"), ".jsx": (".tsx",), ".mjs": (".mts",), ".cjs": (".cts",)}
MEMBER_ACCESS_CHARACTERS = frozenset("_$.")
_SPECIFIER_GROUPS = frozenset({"clause", "bare", "call", "url"})
SPECIFIER = r"(?P<{name}_quote>['\"`])(?P<{name}>[^'\"`\n]+)(?P={name}_quote)"
_IDENT = r"(?!import\b|export\b|require\b)[\w$]+"
_STAR_CLAUSE = r"\*(?:\s+as\s+" + _IDENT + r")?"
_NAMED_CLAUSE = r"\{\s*(?:" + _IDENT + r"(?:(?:\s*,\s*|\s+)" + _IDENT + r")*\s*,?\s*)?\}"
_BINDING_CLAUSE = rf"(?:{_STAR_CLAUSE}|{_NAMED_CLAUSE}|{_IDENT}(?:\s*,\s*(?:{_STAR_CLAUSE}|{_NAMED_CLAUSE}))?)"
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
    return position > 0 and ((prev := text[position - 1]).isalnum() or prev in MEMBER_ACCESS_CHARACTERS)


def module_specifier(token: re.Match[str], *, relative_only: bool = True) -> str | None:
    group = token.lastgroup
    specifier = token.group(group) if group in _SPECIFIER_GROUPS else None
    if (
        not isinstance(specifier, str)
        or TEMPLATE_INTERPOLATION in specifier
        or is_member_access(token.string, token.start())
    ):
        return None
    return specifier if not relative_only or RELATIVE_SPECIFIER.match(specifier) else None


def _is_type_only_statement(statement: str) -> bool:
    if TOP_LEVEL_TYPE_IMPORT.match(statement) is not None:
        return True
    named = NAMED_ONLY_IMPORT.match(statement)
    if named is None:
        return False
    items = [item.strip() for item in named.group("body").split(",") if item.strip()]
    return bool(items) and all(TYPE_NAMED_SPECIFIER.fullmatch(item) is not None for item in items)


def _has_script_import_keyword(text: str) -> bool:
    return "import" in text or "export" in text or "require" in text


def _specifier_positions(text: str, *, runtime_only: bool = False) -> Iterator[tuple[str, int]]:
    if not _has_script_import_keyword(text):
        return
    for token in SCRIPT_TOKENS.finditer(text):
        specifier = module_specifier(token, relative_only=False)
        if specifier is None or (runtime_only and _is_type_only_statement(token.group(0))):
            continue
        yield specifier, token.start()


def _all_specifiers(text: str, *, runtime_only: bool = False) -> Iterator[tuple[str, int]]:
    line, previous_start = 1, 0
    for specifier, start in _specifier_positions(text, runtime_only=runtime_only):
        line += text.count("\n", previous_start, start)
        previous_start = start
        yield specifier, line


def raw_script_specifiers(text: str) -> list[tuple[str, int]]:
    return list(_all_specifiers(text))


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
    stem, suffix = posixpath.splitext(target)
    if suffix in _SCRIPT_SUFFIX_SET:
        yield target
    yield from (f"{target}{ext}" for ext in SCRIPT_SUFFIXES)
    yield from (posixpath.join(target, f"{INDEX_MODULE}{ext}") for ext in SCRIPT_SUFFIXES)
    yield from (f"{stem}{source_suffix}" for source_suffix in COMPILED_TO_SOURCE_SUFFIXES.get(suffix, ()))


def _resolve_from_dir(
    directory: str,
    specifier: str,
    known_paths: set[str],
    config: TsPathConfig | None,
    current: str | None,
) -> str | None:
    targets = (
        [_norm(directory, specifier)]
        if RELATIVE_SPECIFIER.match(specifier)
        else ([] if config is None else list(alias_targets(specifier, config, current)))
    )
    return next((path for target in targets for path in candidate_paths(target) if path in known_paths), None)


def resolve_specifier(
    importer: str,
    specifier: str,
    known_paths: set[str],
    config: TsPathConfig | None = None,
    current: str | None = None,
) -> str | None:
    return _resolve_from_dir(posixpath.dirname(importer), specifier, known_paths, config, current)


class _EdgeResolver:
    def __init__(self, known_paths: set[str], current: str) -> None:
        self.known_paths = known_paths
        self.current = current
        self.lookup = active_tsconfig_lookup()
        self.configs: dict[str, TsPathConfig | None] = {}
        self.relative: dict[tuple[str, str], str | None] = {}
        self.aliases: dict[tuple[TsPathConfig | None, str], str | None] = {}

    def config_for(self, directory: str) -> TsPathConfig | None:
        if directory not in self.configs:
            self.configs[directory] = self.lookup.find(directory)
        return self.configs[directory]

    def resolve(self, directory: str, specifier: str, config: TsPathConfig | None) -> str | None:
        if RELATIVE_SPECIFIER.match(specifier):
            key = (directory, specifier)
            if key not in self.relative:
                self.relative[key] = _resolve_from_dir(directory, specifier, self.known_paths, config, self.current)
            return self.relative[key]
        alias_key = (config, specifier)
        if alias_key not in self.aliases:
            self.aliases[alias_key] = _resolve_from_dir(directory, specifier, self.known_paths, config, self.current)
        return self.aliases[alias_key]


def _resolved_edges(path: str, specifiers: list[tuple[str, int]], resolver: _EdgeResolver) -> Iterator[ImportEdge]:
    if not specifiers:
        return
    directory = posixpath.dirname(path)
    config = resolver.config_for(directory)
    for specifier, line in specifiers:
        if (target := resolver.resolve(directory, specifier, config)) is not None:
            yield ImportEdge(path, target, line)


def read_script_edges(
    files: list[SourceFile], *, pre_extracted: dict[str, list[tuple[str, int]]] | None = None
) -> list[ImportEdge]:
    resolver = _EdgeResolver({file.path for file in files}, os.path.realpath(os.getcwd()))
    return [
        edge
        for file in files
        for edge in _resolved_edges(
            file.path,
            pre_extracted[file.path]
            if pre_extracted is not None and file.path in pre_extracted
            else raw_script_specifiers(file.text),
            resolver,
        )
    ]
