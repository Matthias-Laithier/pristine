import hashlib
import json
import os
import sys
from pathlib import Path

lazy from tree_sitter import Node

from pristine.checks.core.readability.function_clones.bodies import MINIMUM_STATEMENTS
from pristine.checks.core.readability.function_clones.scripts import SYNTAX_RECOVERY_REASON
from pristine.engine.read_digests import signature_of
from pristine.files.classification import is_generated
from pristine.reports.findings import Finding, Severity
from pristine.reports.outcome_lines import encoded_outcome
from pristine.reports.outcomes import Checked, FileRead, Outcome, Unchecked
from pristine.services.grammars import SCRIPT_LANGUAGES, GrammarError, language_for, parser_for
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import function_name, line_of, subtree_nodes
from pristine.syntax.python_scopes import own_nodes

FUNCTIONS = FUNCTION_KINDS | {"generator_function"}
OWN_BOUNDARIES = FUNCTION_KINDS | {"class_declaration", "class"}
STATEMENTS = frozenset({"lexical_declaration", "variable_declaration"})
IGNORED = frozenset({"comment", ";"})
_SCRIPT_LANGUAGE_SET = frozenset(SCRIPT_LANGUAGES)


def _hash_shape(root: Node, content: bytes) -> str:
    digest = hashlib.sha256()
    update = digest.update
    stack: list[Node | None] = [root]
    pop, append, extend = stack.pop, stack.append, stack.extend
    while stack:
        node = pop()
        if node is None:
            update(b")")
            continue
        update(b"(" + node.type.encode() + b"\x00")
        kept = [child for child in node.children if child.type not in IGNORED] if node.child_count else []
        if kept:
            append(None)
            kept.reverse()
            extend(kept)
        else:
            raw = content[node.start_byte : node.end_byte]
            update(b":" + len(raw).to_bytes(4, "big") + raw + b")")
    return digest.hexdigest()


def candidate(path: str, function: Node, content: bytes) -> Finding | None:
    body = function.child_by_field_name("body")
    if body is None or body.type != "statement_block":
        return None
    count = sum(node.type.endswith("_statement") or node.type in STATEMENTS for node in own_nodes(body, OWN_BOUNDARIES))
    if count < MINIMUM_STATEMENTS:
        return None
    payload = json.dumps({"name": function_name(function), "shape": _hash_shape(body, content)})
    return Finding(path, line_of(function), "STR-10", Severity.WARNING, payload)


def inspect(path: str) -> Outcome:
    try:
        file_path = Path(path)
        with file_path.open("rb") as source:
            before = signature_of(os.fstat(source.fileno()))
            raw = source.read()
            after = signature_of(os.fstat(source.fileno()))
        digest = "file:" + hashlib.sha256(raw).hexdigest()
        reads = {path: FileRead(listed=False, digest=digest, signature=before)} if before == after else None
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
        return Checked([Finding(path, 1, "STR-10", Severity.ERROR, SYNTAX_RECOVERY_REASON)], reads)
    records = (candidate(path, node, content) for node in subtree_nodes(tree.root_node) if node.type in FUNCTIONS)
    return Checked([record for record in records if record is not None], reads)


def main() -> None:
    for line in sys.stdin:
        path: object = json.loads(line)
        if not isinstance(path, str):
            raise TypeError("worker input must be a JSON string")
        sys.stdout.write(encoded_outcome(path, inspect(path)))
        sys.stdout.flush()


if __name__ == "__main__":
    main()
