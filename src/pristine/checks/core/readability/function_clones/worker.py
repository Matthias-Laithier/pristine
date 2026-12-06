import hashlib
import json
import os
import sys
from pathlib import Path

from pristine.checks.core.readability.function_clones.bodies import SCRIPT_FUNCTIONS, script_block
from pristine.checks.core.readability.function_clones.scripts import SYNTAX_RECOVERY_REASON
from pristine.files.classification import is_generated
from pristine.imports.import_cache import stat_signature
from pristine.reports.findings import Finding, Severity
from pristine.reports.outcome_lines import encoded_outcome
from pristine.reports.outcomes import Checked, FileRead, Outcome, Unchecked
from pristine.services.grammars import SCRIPT_LANGUAGES, GrammarError, language_for, parser_for
from pristine.syntax.parsing import subtree_nodes

_SCRIPT_LANGUAGE_SET = frozenset(SCRIPT_LANGUAGES)


def inspect(path: str) -> Outcome:
    try:
        file_path = Path(path)
        with file_path.open("rb") as source:
            before = stat_signature(os.fstat(source.fileno()))
            raw = source.read()
            after = stat_signature(os.fstat(source.fileno()))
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
    records = (
        script_block(node, content, language) for node in subtree_nodes(tree.root_node) if node.type in SCRIPT_FUNCTIONS
    )
    return Checked([], reads, clone_blocks=tuple(record for record in records if record is not None))


def main() -> None:
    for line in sys.stdin:
        path: object = json.loads(line)
        if not isinstance(path, str):
            raise TypeError("worker input must be a JSON string")
        sys.stdout.write(encoded_outcome(path, inspect(path)))
        sys.stdout.flush()


if __name__ == "__main__":
    main()
