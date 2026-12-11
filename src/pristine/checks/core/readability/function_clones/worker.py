import hashlib
import json
import os
import sys
from collections.abc import Callable
from functools import lru_cache
from pathlib import Path

lazy from tree_sitter import Query, QueryCursor

from pristine.checks.core.readability.function_clones.bodies import (
    SCRIPT_FUNCTIONS,
    long_script_bodies,
    script_body_records,
)
from pristine.checks.core.readability.function_clones.script_shapes import table_for
from pristine.checks.core.readability.function_clones.scripts import SYNTAX_RECOVERY_REASON
from pristine.files.classification import is_generated
from pristine.imports.import_cache import stat_signature
from pristine.reports.findings import Finding, Severity
from pristine.reports.outcome_lines import encoded_outcome
from pristine.reports.outcomes import Checked, FileRead, Outcome, Unchecked
from pristine.services.grammars import SCRIPT_LANGUAGES, GrammarError, language_for, parser_for
from pristine.syntax.nodes import SyntaxNode

_SCRIPT_LANGUAGE_SET = frozenset(SCRIPT_LANGUAGES)


@lru_cache(maxsize=len(SCRIPT_LANGUAGES))
def function_query(language: str) -> Query:
    grammar = parser_for(language).language
    if grammar is None:
        raise GrammarError(f"parser for {language} has no language attached")
    named = True
    patterns = " ".join(
        f"({kind})" for kind in sorted(SCRIPT_FUNCTIONS) if grammar.id_for_node_kind(kind, named) is not None
    )
    return Query(grammar, f"[{patterns}] @function")


def read_script(path: str) -> tuple[bytes, dict[str, FileRead] | None]:
    with Path(path).open("rb") as source:
        before = stat_signature(os.fstat(source.fileno()))
        raw = source.read()
        after = stat_signature(os.fstat(source.fileno()))
    digest = "file:" + hashlib.sha256(raw).hexdigest()
    reads = {path: FileRead(listed=False, digest=digest, signature=before)} if before == after else None
    return raw, reads


def parse_script_functions(
    path: str, check_id: str
) -> tuple[str, bytes, list[SyntaxNode], dict[str, FileRead] | None] | Outcome:
    try:
        file_path = Path(path)
        raw, reads = read_script(path)
        if not raw:
            return Checked([], reads)
        try:
            text, content = raw.decode(), raw
        except UnicodeDecodeError:
            text = raw.decode(errors="replace")
            content = text.encode()
        if is_generated(text):
            return Checked([], reads)
        language = language_for(file_path)
        if language not in _SCRIPT_LANGUAGE_SET:
            return Unchecked("clone extraction has no JS/TS grammar for this path")
        tree = parser_for(language).parse(content)
    except (OSError, GrammarError, RecursionError) as error:
        return Unchecked(f"clone extraction failed: {error}")
    if tree.root_node.has_error:
        return Checked([Finding(path, 1, check_id, Severity.ERROR, SYNTAX_RECOVERY_REASON)], reads)
    functions = QueryCursor(function_query(language)).captures(tree.root_node).get("function", [])
    return language, content, functions, reads


def inspect(path: str) -> Outcome:
    parsed = parse_script_functions(path, "STR-10")
    if not isinstance(parsed, tuple):
        return parsed
    language, content, functions, reads = parsed
    table = table_for(language)
    bodies = long_script_bodies(functions, table, full_count=False)
    bodies.sort(key=lambda pair: (pair[0].start_byte, -pair[0].end_byte))
    return Checked([], reads, clone_blocks=script_body_records(bodies, content, table))


def run_worker_loop(inspector: Callable[[str], Outcome]) -> None:
    for line in sys.stdin:
        path: object = json.loads(line)
        if not isinstance(path, str):
            raise TypeError("worker input must be a JSON string")
        sys.stdout.write(encoded_outcome(path, inspector(path)))
        sys.stdout.flush()


def main() -> None:
    run_worker_loop(inspect)


if __name__ == "__main__":
    main()
