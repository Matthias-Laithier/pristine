from collections.abc import Callable, Sequence
from pathlib import Path

from pristine.files.classification import BINARY_SNIFF_BYTES, is_generated, is_minified, skip_reason
from pristine.reports.outcomes import (
    Checked,
    CloneBlockRecord,
    Outcome,
    PythonImportRecord,
    ScriptSpecifierRecord,
    Skipped,
    Unchecked,
    Unsupported,
)
from pristine.services.grammars import SCRIPT_LANGUAGES, GrammarError, language_for
lazy from pristine.checks import registry as check_registry
lazy from pristine.checks.core.readability.function_clones import (
    is_compared_python,
    is_compared_script,
    script_blocks_from_parsed,
    text_blocks,
)
lazy from pristine.checks.definitions import FileCheck
lazy from pristine.engine.file_reads import RECORDER
lazy from pristine.engine.read_digests import observed_read
lazy from pristine.engine.suppressions import apply_suppressions
lazy from pristine.imports.python_statements import python_imports
lazy from pristine.imports.script_imports import raw_script_specifiers
lazy from pristine.syntax.nodes import ParsedFile
lazy from pristine.syntax.parsing import parse_file

_PYTHON = "python"
file_checks: Callable[[], Sequence[FileCheck]] | None = None

type WorkerFacts = tuple[
    tuple[CloneBlockRecord, ...],
    tuple[PythonImportRecord, ...],
    tuple[ScriptSpecifierRecord, ...],
    tuple[CloneBlockRecord, ...],
]


def _worker_facts(
    shown_path: str, text: str, language: str, parsed: ParsedFile, source_bytes: bytes | None
) -> WorkerFacts:
    if language == _PYTHON:
        py_imports = tuple((item.line, item.level, item.module, item.names) for item in python_imports(text))
        py_blocks = (
            tuple((block.line, block.key) for block in text_blocks(shown_path, text))
            if is_compared_python(shown_path)
            else ()
        )
        return (), py_imports, (), py_blocks
    if language in SCRIPT_LANGUAGES:
        clone_blocks = script_blocks_from_parsed(parsed, source_bytes) if is_compared_script(shown_path) else ()
        return clone_blocks, (), tuple(raw_script_specifiers(text)), ()
    return (), (), (), ()


def run_checks(shown_path: str, text: str, language: str, source_bytes: bytes | None = None) -> Outcome:
    try:
        parsed = parse_file(shown_path, text, language, source_bytes)
    except GrammarError as error:
        return Unchecked(f"could not parse as {language}: {error}")
    if parsed.root.has_error:
        return Unchecked(f"could not parse as {language}: the parser recovered from a syntax error")
    checks = check_registry.file_checks_for(language) if file_checks is None else file_checks()
    with RECORDER.recording() as reads:
        raw_findings = [finding for check in checks for finding in check.run(parsed)]
        findings = apply_suppressions(parsed, raw_findings)
    untraceable = RECORDER.untraceable
    suppressed = len(raw_findings) - len(findings)
    clone_blocks, py_imports, script_specs, py_blocks = _worker_facts(shown_path, text, language, parsed, source_bytes)
    observed = (
        None
        if untraceable
        else {p: observed_read(p, listed=a.listed, signature=a.signature) for p, a in sorted(reads.items())}
    )
    return Checked(findings, observed, suppressed, clone_blocks, py_imports, script_specs, py_blocks)


def _read_head(path: Path) -> bytes:
    with path.open("rb") as source:
        return source.read(BINARY_SNIFF_BYTES)


def inspect_file(shown_path: str) -> Outcome:
    path = Path(shown_path)
    language = language_for(path)
    name_skip = skip_reason(path, b"")
    try:
        if language is None or name_skip is not None:
            reason = skip_reason(path, _read_head(path))
            return Skipped(reason) if reason is not None else Unsupported("no grammar for this file type")
        content = path.read_bytes()
    except OSError as error:
        return Unchecked(f"could not read the file: {error.strerror}")
    reason = skip_reason(path, content)
    if reason is not None:
        return Skipped(reason)
    try:
        text = content.decode()
        source_bytes: bytes | None = content
    except UnicodeDecodeError:
        text = content.decode(errors="replace")
        source_bytes = None
    if is_generated(text) or is_minified(path, text):
        return Skipped("generated file")
    return run_checks(shown_path, text, language, source_bytes)
