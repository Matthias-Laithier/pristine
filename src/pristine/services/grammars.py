import os
from collections.abc import Generator
from contextlib import contextmanager
from contextvars import ContextVar
from functools import lru_cache
from pathlib import Path

lazy from tree_sitter import Parser
lazy from tree_sitter_language_pack import Error, cache_dir, downloaded_languages, get_parser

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
        return get_parser(language)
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
    return frozenset(downloaded_languages()) & SUPPORTED_LANGUAGES


def grammar_library_directory() -> Path:
    return Path(cache_dir())
