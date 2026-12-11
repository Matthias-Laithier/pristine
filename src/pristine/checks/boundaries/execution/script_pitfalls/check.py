from pristine.checks.boundaries.execution.script_pitfalls.arrays import array_findings
from pristine.checks.boundaries.execution.script_pitfalls.runtime import runtime_findings
from pristine.checks.boundaries.execution.script_pitfalls.types_and_errors import types_and_error_findings
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile

CHECK_ID = "SAFE-39"
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")


def check_script_pitfalls(parsed: ParsedFile) -> list[Finding]:
    if parsed.language not in SCRIPT_LANGUAGES or parsed.is_test or parsed.path.endswith(DECLARATION_SUFFIXES):
        return []
    findings = [*runtime_findings(parsed), *array_findings(parsed), *types_and_error_findings(parsed)]
    return sorted(findings, key=lambda item: item.line) if len(findings) > 1 else findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="TypeScript & JavaScript Async, Runtime, and Type Hygiene",
    summary=(
        "JS/TS async, runtime, and type pitfalls: forEach(async ...), new Promise(async ...), module-level /g or /y "
        "RegExp .test()/.exec() in functions, O(n^2) accumulator spread in reduce(), 0-arg sort(), and non-unknown "
        "chained double casts (error); mutating sort()/reverse() inside React components or use* hooks, runtime "
        "TypeScript enum/namespace, object-literal type assertions, redundant pass-through catch blocks, and wrapped "
        "Error throws that drop the caught cause (warning). Test files and declaration files (.d.ts/.d.mts/.d.cts) "
        "are exempt."
    ),
    run=check_script_pitfalls,
)
