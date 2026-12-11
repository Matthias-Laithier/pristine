import os
from collections.abc import Callable, Sequence
from dataclasses import replace
from pathlib import Path

from pristine.files.classification import BINARY_SNIFF_BYTES, is_generated, is_minified, skip_reason
from pristine.reports.outcomes import Checked, Outcome, Skipped, Unchecked, Unsupported
from pristine.services.grammars import SCRIPT_LANGUAGES, GrammarError, language_for
lazy from pristine.checks import registry as check_registry
lazy from pristine.checks.composition.architecture.singleton_resources.file_facts import is_eligible, worker_facts
lazy from pristine.checks.core.placement import module_cohesion
lazy from pristine.checks.core.readability.function_clones.bodies import script_blocks_from_parsed, text_blocks
lazy from pristine.checks.core.readability.function_clones.check import is_compared_python, is_compared_script
lazy from pristine.checks.definitions import FileCheck
lazy from pristine.engine import file_reads
lazy from pristine.engine.suppressions import apply_suppressions
lazy from pristine.imports.python_statements import may_have_imports, parse_python_ast, python_imports
lazy from pristine.imports.script_imports.edges import raw_script_specifiers
lazy from pristine.syntax.parsing import ParsedFile, parse_file

_PYTHON = "python"
file_checks: Callable[[], Sequence[FileCheck]] | None = None


def _source_text(text: str) -> str:
    return text.replace("\r\n", "\n").replace("\r", "\n") if "\r" in text else text


def _script_facts(outcome: Checked, path: str, text: str, parsed: ParsedFile, source_bytes: bytes | None) -> Checked:
    normalized = _source_text(text)
    clones = script_blocks_from_parsed(parsed, source_bytes) if is_compared_script(path) else ()
    structural = check_registry.structural_clones.script_worker_records(path, parsed, source_bytes)
    specs = raw_script_specifiers(text)
    cohesion_specs = raw_script_specifiers(normalized) if normalized is not text else specs
    return replace(
        outcome,
        clone_blocks=clones,
        script_specs=tuple(specs),
        structural_blocks=structural,
        cohesion_facts=module_cohesion.worker_facts(path, normalized, None, cohesion_specs),
        contract_hits=check_registry.contract_strings.worker_hits(path, normalized),
    )


def _python_facts(outcome: Checked, path: str, text: str) -> Checked:
    normalized = _source_text(text)
    has_cohesion = module_cohesion.has_python_declarations(path, text)
    has_singletons = "(" in text and is_eligible(path)
    compared_python = is_compared_python(path)
    need_ast = has_cohesion or has_singletons or may_have_imports(text) or (compared_python and "def " in text)
    tree = parse_python_ast(text) if need_ast else None
    imports = python_imports(text, tree=tree) if tree is not None else ()
    blocks = tuple((block.line, block.key) for block in text_blocks(path, text)) if compared_python else ()
    structural = check_registry.structural_clones.python_worker_records(path, tree) if compared_python else ()
    return replace(
        outcome,
        py_imports=tuple((item.line, item.level, item.module, item.names) for item in imports),
        py_blocks=blocks,
        structural_blocks=structural,
        singleton_facts=worker_facts(path, normalized, tree),
        cohesion_facts=module_cohesion.worker_facts(path, normalized, tree if has_cohesion else None, []),
        contract_hits=check_registry.contract_strings.worker_hits(path, normalized),
    )


def run_checks(shown_path: str, text: str, language: str, source_bytes: bytes | None = None) -> Outcome:
    try:
        parsed = parse_file(shown_path, text, language, source_bytes)
    except GrammarError as error:
        return Unchecked(f"could not parse as {language}: {error}")
    if parsed.root.has_error:
        return Unchecked(f"could not parse as {language}: the parser recovered from a syntax error")
    checks = check_registry.file_checks_for(language) if file_checks is None else file_checks()
    with file_reads.RECORDER.recording() as reads:
        raw_findings = [finding for check in checks for finding in check.run(parsed)]
        findings = apply_suppressions(parsed, raw_findings)
    untraceable = file_reads.RECORDER.untraceable
    suppressed = len(raw_findings) - len(findings)
    observed = (
        None
        if untraceable
        else {p: file_reads.observed_read(p, listed=a.listed, signature=a.signature) for p, a in sorted(reads.items())}
    )
    outcome = Checked(findings, observed, suppressed)
    if language == _PYTHON:
        return _python_facts(outcome, shown_path, text)
    return _script_facts(outcome, shown_path, text, parsed, source_bytes) if language in SCRIPT_LANGUAGES else outcome


def _read_head(path: Path) -> bytes:
    with path.open("rb") as source:
        return source.read(BINARY_SNIFF_BYTES)


def _read_with_signature(path: Path) -> tuple[bytes, tuple[int, int, int, int, int]]:
    with path.open("rb") as source:
        info = os.fstat(source.fileno())
        return source.read(), (info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns)


def inspect_file(shown_path: str) -> Outcome:
    path = Path(shown_path)
    language = language_for(path)
    name_skip = skip_reason(path, b"")
    try:
        if language is None or name_skip is not None:
            reason = skip_reason(path, _read_head(path))
            return Skipped(reason) if reason is not None else Unsupported("no grammar for this file type")
        content, signature = _read_with_signature(path)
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
    outcome = run_checks(shown_path, text, language, source_bytes)
    if isinstance(outcome, Checked) and any(
        facts is not None for facts in (outcome.singleton_facts, outcome.cohesion_facts, outcome.contract_hits)
    ):
        return replace(outcome, source_signature=signature)
    return outcome
