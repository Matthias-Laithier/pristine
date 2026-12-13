import os
import re
from collections.abc import Generator
from contextlib import contextmanager
from contextvars import ContextVar
from functools import lru_cache
from pathlib import Path

lazy from tree_sitter import Parser, Tree
lazy from tree_sitter_language_pack import Error, Pack

SCRIPT_LANGUAGES = ("javascript", "typescript", "tsx")
LANGUAGE_BY_SUFFIX = {
    ".py": "python",
    ".pyi": "python",
    ".ts": "typescript",
    ".mts": "typescript",
    ".cts": "typescript",
    ".tsx": "tsx",
    ".js": "javascript",
    ".jsx": "javascript",
    ".mjs": "javascript",
    ".cjs": "javascript",
}
SUPPORTED_LANGUAGES = frozenset(LANGUAGE_BY_SUFFIX.values())
_LIB_PREFIXES = ("libtree_sitter_", "tree_sitter_")
ORCHARD_SUFFIX = "_orchard"
_KNOWN_GRAMMAR_DIR: ContextVar[Path | None] = ContextVar("_KNOWN_GRAMMAR_DIR", default=None)
_EXPORT_TYPE_STAR = re.compile(r"(?m)^([ \t]*export[ \t]+)type([ \t]+\*)")
_TYPEOF_IMPORT = re.compile(r"""\btypeof[ \t]+import[ \t]*\([ \t]*(['"])(?:\\.|[^\\'"\n])*\1[ \t]*\)""")
_JSX_AMP_DOUBLE = re.compile(r'(=[ \t]*"[^"\n]*?)(&)([A-Za-z][A-Za-z0-9]*)(?=[^;"\n]*(?:"|&))')
_JSX_AMP_SINGLE = re.compile(r"(=[ \t]*'[^'\n]*?)(&)([A-Za-z][A-Za-z0-9]*)(?=[^;'\n]*(?:'|&))")
_TYPEOF_STUB = "typeof _"
_SCRIPT_NORMALIZE_LANGUAGES = frozenset({"typescript", "tsx"})


class GrammarError(Exception):
    pass


def language_for(path: Path) -> str | None:
    return LANGUAGE_BY_SUFFIX.get(path.suffix.lower())


@contextmanager
def use_known_grammar_dir(directory: Path | None) -> Generator[None]:
    token = _KNOWN_GRAMMAR_DIR.set(directory)
    try:
        yield
    finally:
        _KNOWN_GRAMMAR_DIR.reset(token)


@lru_cache(maxsize=32)
def parser_for(language: str) -> Parser:
    if language not in SUPPORTED_LANGUAGES:
        raise GrammarError(f"unsupported source language: {language}")
    try:
        return Parser(Pack.default().language(language))
    except Error as error:
        raise GrammarError(str(error)) from error


def library_language(stem: str) -> str | None:
    prefix = next((candidate for candidate in _LIB_PREFIXES if stem.startswith(candidate)), None)
    if prefix is None:
        return None
    language = stem.removeprefix(prefix).removesuffix(ORCHARD_SUFFIX)
    return language if language in SUPPORTED_LANGUAGES else None


def _languages_in_directory(directory: Path) -> frozenset[str] | None:
    try:
        entries = list(os.scandir(directory))
    except OSError:
        return None
    found = (lang for entry in entries if (lang := library_language(entry.name.split(".", 1)[0])) is not None)
    return frozenset(found)


def cached_languages() -> frozenset[str]:
    known = _KNOWN_GRAMMAR_DIR.get()
    if known is not None and (found := _languages_in_directory(known)) is not None:
        return found
    return frozenset(Pack.default().downloaded_languages()) & SUPPORTED_LANGUAGES


def grammar_library_directory() -> Path:
    return Path(Pack.default().cache_dir())


def _replace_typeof_import(match: re.Match[str]) -> str:
    pad = len(match.group(0).encode()) - len(_TYPEOF_STUB)
    return _TYPEOF_STUB + (" " * pad)


def _normalize_jsx_amps(text: str) -> str:
    out = text
    for pattern in (_JSX_AMP_DOUBLE, _JSX_AMP_SINGLE):
        while (updated := pattern.sub(r"\1_\3", out)) != out:
            out = updated
    return out


def normalized_script_bytes(text: str, language: str) -> bytes | None:
    if language not in _SCRIPT_NORMALIZE_LANGUAGES:
        return None
    out = _EXPORT_TYPE_STAR.sub(r"\1    \2", text) if "export" in text and "*" in text else text
    if "typeof" in out and "import" in out:
        out = _TYPEOF_IMPORT.sub(_replace_typeof_import, out)
    if language == "tsx" and "&" in out:
        out = _normalize_jsx_amps(out)
    return None if out == text else out.encode()


def parse_tree(text: str, language: str, content: bytes) -> Tree:
    parser = parser_for(language)
    tree = parser.parse(content)
    if (
        tree.root_node.has_error
        and (compat := normalized_script_bytes(text, language)) is not None
        and not (retry := parser.parse(compat)).root_node.has_error
    ):
        return retry
    return tree
