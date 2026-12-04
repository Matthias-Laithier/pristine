import os

from pristine.checks.definitions import PathCheck
from pristine.imports.cycles import ImportCycle, dependency_graph, import_cycles
from pristine.imports.repository import FULL_GRAPH_READERS, repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-3"
CYCLE_FIXES = (
    "move the shared contract into a lower-level module that depends on neither side, invert one dependency "
    "through a contract wired at the composition root, or merge modules that cannot be separated"
)


def cycle_finding(cycle: ImportCycle, line: int) -> Finding:
    description = " -> ".join(cycle.path)
    if cycle.component_size != len(cycle.path) - 1:
        description = f"{description}, one of the cycles among {cycle.component_size} mutually dependent files"
    return Finding(cycle.path[0], line, CHECK_ID, Severity.ERROR, f"import cycle {description}; {CYCLE_FIXES}")


def check_import_cycles(paths: list[str]) -> list[Finding]:
    if not any(os.path.splitext(path)[1] in FULL_GRAPH_READERS for path in paths):
        return []
    _, edges = repository_import_graph(paths)
    cycles = import_cycles(dependency_graph(edges), set(paths))
    if not cycles:
        return []
    needed = {(cycle.path[0], cycle.path[1]) for cycle in cycles}
    lines: dict[tuple[str, str], int] = {}
    for edge in edges:
        pair = (edge.source, edge.target)
        if pair in needed and (pair not in lines or edge.line < lines[pair]):
            lines[pair] = edge.line
    return [cycle_finding(cycle, lines[cycle.path[0], cycle.path[1]]) for cycle in cycles]


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Import Cycles",
    summary=(
        "Import cycles between files. Python imports, including lazy, dynamic with literal names, and "
        "TYPE_CHECKING ones, and relative TS and JS imports, including type-only ones, that resolve with "
        "certainty to a file of the repository. Cycles are reported when they pass through a checked file."
    ),
    run=check_import_cycles,
)
