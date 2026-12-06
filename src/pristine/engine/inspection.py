from pathlib import Path

from pristine.checks.core.readability.function_clones import is_compared_script, script_blocks_from_parsed
from pristine.checks.registry import file_checks as _default_file_checks
from pristine.checks.registry import file_checks_for
from pristine.engine.file_reads import RECORDER
from pristine.engine.read_digests import observed_read
from pristine.engine.suppressions import apply_suppressions
from pristine.files.classification import BINARY_SNIFF_BYTES, is_generated, is_minified, skip_reason
from pristine.reports.outcomes import Checked, Outcome, Skipped, Unchecked, Unsupported
from pristine.services.grammars import SCRIPT_LANGUAGES, GrammarError, language_for
from pristine.syntax.parsing import parse_file

file_checks = _default_file_checks


def run_checks(shown_path: str, text: str, language: str, source_bytes: bytes | None = None) -> Outcome:
    try:
        parsed = parse_file(shown_path, text, language, source_bytes)
    except GrammarError as error:
        return Unchecked(f"could not parse as {language}: {error}")
    if parsed.root.has_error:
        return Unchecked(f"could not parse as {language}: the parser recovered from a syntax error")
    checks = file_checks_for(language) if file_checks is _default_file_checks else file_checks()
    with RECORDER.recording() as reads:
        raw_findings = [finding for check in checks for finding in check.run(parsed)]
        findings = apply_suppressions(parsed, raw_findings)
    suppressed = len(raw_findings) - len(findings)
    blocks = (
        script_blocks_from_parsed(parsed, source_bytes)
        if language in SCRIPT_LANGUAGES and is_compared_script(shown_path)
        else ()
    )
    observed = (
        None
        if RECORDER.untraceable
        else {
            path: observed_read(path, listed=access.listed, signature=access.signature)
            for path, access in sorted(reads.items())
        }
    )
    return Checked(findings, observed, suppressed=suppressed, clone_blocks=blocks)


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
