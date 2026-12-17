from collections import Counter
from collections.abc import Iterator

from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of

MAX_LENGTH = 300
MAX_ELEMENTS = 20


def dense_lines(parsed: ParsedFile, check_id: str) -> Iterator[Finding]:
    errors = {
        line: f"Python line has {len(text)} characters (limit {MAX_LENGTH}); split it across lines"
        for line, text in enumerate(parsed.lines, 1)
        if len(text) > MAX_LENGTH
    }
    for literal in parsed.nodes_of("list", "tuple", "set", "dictionary"):
        if literal.named_child_count <= MAX_ELEMENTS:
            continue
        counts = Counter(line_of(item) for item in literal.named_children if item.type != "comment")
        dense = [(line, count) for line, count in counts.items() if count > MAX_ELEMENTS]
        for line, count in dense:
            errors.setdefault(line, f"{count} collection elements on one line (limit {MAX_ELEMENTS}); split the data")
    for line, message in sorted(errors.items()):
        yield Finding(parsed.path, line, check_id, Severity.ERROR, message)
