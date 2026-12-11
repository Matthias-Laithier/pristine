from collections import defaultdict
from dataclasses import dataclass
from functools import lru_cache
from pathlib import Path, PurePosixPath

from pristine.checks.core.readability.duplicate_types.python_extract import extract_python_types
from pristine.checks.core.readability.duplicate_types.script_extract import extract_script_types
from pristine.checks.definitions import PathCheck
from pristine.contract.loading import contract_relative, load_contract
from pristine.contract.schema import ContractError
from pristine.files.path_roles import PYTEST_CONFTEST, TEST_FILE_NAME, VENDORED_DIRECTORIES, holds_test_material
from pristine.imports.repository.files import expand_repository_files, path_suffix
from pristine.imports.repository.roots import nearest_manifest_root
from pristine.imports.repository.session import session_read_source
from pristine.reports.findings import Finding, Severity

CHECK_ID = "STR-23"
PYTHON_SUFFIX = ".py"
TS_SUFFIXES = frozenset({".ts", ".tsx", ".mts", ".cts"})
DECLARATION_ENDINGS = (".d.ts", ".d.mts", ".d.cts")
COMPARED_SUFFIXES = frozenset({PYTHON_SUFFIX, *TS_SUFFIXES})
PY_MANIFESTS = ("pyproject.toml", "setup.py", "setup.cfg")
TS_MANIFESTS = ("package.json", "tsconfig.json")
MIN_FIELDS = 3
MIN_RENAMED_FIELDS = 5
JACCARD_THRESHOLD = 0.75
EXEMPT_FOLDERS = frozenset(
    {"alembic", "generated", "vendored", "stories", "fixtures", "examples", "scripts", "template", "templates"}
)
EXEMPT_EXACT_NAMES = frozenset(
    {"props", "state", "options", "config", "settings", "params", "result", "response", "request", "error"}
    | {"payload", "event", "action", "context", "metadata", "filters", "query", "row", "item", "node"}
)
EXEMPT_SUFFIXES = ("props", "state", "context", "contextvalue", "options", "config", "settings", "args", "params")
SUMMARY = (
    f"Python models (BaseModel, dataclass, TypedDict) and TypeScript interfaces or object type aliases with at least "
    f"{MIN_FIELDS} fields that duplicate a type in another file within the same manifest root and ecosystem: either "
    f"matching by name with Jaccard field similarity >= {JACCARD_THRESHOLD:.2f}, or sharing the exact same "
    f"{MIN_RENAMED_FIELDS}+ field names under a different name. Tests, declaration files, migrations, generated code, "
    "generic boilerplate names, distinct inheritance bases, and isolated feature boundaries are exempt."
)


@dataclass(frozen=True, slots=True)
class TypeRecord:
    path: str
    line: int
    name: str
    fields: frozenset[str]
    bases: frozenset[str]
    ecosystem: str
    root: str


@lru_cache(maxsize=8192)
def _compares_directory(directory: str) -> bool:
    parts = directory.split("/")
    return (
        VENDORED_DIRECTORIES.isdisjoint(parts)
        and not any(holds_test_material(part) for part in parts)
        and not any(
            (low := part.lower()) in EXEMPT_FOLDERS or "migration" in low or low.endswith("generated") for part in parts
        )
    )


def _is_exempt_name(name: str) -> bool:
    low = name.lstrip("_").lower()
    return low in EXEMPT_EXACT_NAMES or any(low.endswith(suffix) for suffix in EXEMPT_SUFFIXES)


def _ecosystem_for(path: str) -> str | None:
    lower = path.lower()
    if lower.endswith(DECLARATION_ENDINGS) or ".stories." in lower:
        return None
    suffix = path_suffix(lower)
    eco = "python" if suffix == PYTHON_SUFFIX else ("typescript" if suffix in TS_SUFFIXES else None)
    folder, _, name = path.rpartition("/")
    if eco is None or name == PYTEST_CONFTEST or TEST_FILE_NAME.fullmatch(name) or not _compares_directory(folder):
        return None
    return eco


def _isolated_features(paths: list[str], record_paths: set[str]) -> dict[str, str | None]:
    anchor = next((Path(path) for path in paths if Path(path).exists()), Path("."))
    try:
        contract = load_contract(anchor)
    except ContractError:
        return {}
    if not contract.isolated:
        return {}
    patterns = [(p.rstrip("/"), PurePosixPath(p.rstrip("/")).parts) for p in contract.isolated]
    return {
        path: next(
            (
                str(prefix)
                for pat, pat_parts in patterns
                if len(parts) > len(pat_parts) and (prefix := PurePosixPath(*parts[: len(pat_parts)])).full_match(pat)
            ),
            None,
        )
        for path in record_paths
        if (parts := PurePosixPath(contract_relative(path, contract.root_dir)).parts)
    }


def _file_records(path: str) -> list[TypeRecord]:
    eco = _ecosystem_for(path)
    if eco is None or (source := session_read_source(path)) is None:
        return []
    raw = extract_python_types(path, source.text) if eco == "python" else extract_script_types(source.text)
    if not raw:
        return []
    root = nearest_manifest_root(path, PY_MANIFESTS if eco == "python" else TS_MANIFESTS)
    return [
        TypeRecord(path, line, name, fields, bases, eco, root)
        for name, line, fields, bases in raw
        if not _is_exempt_name(name)
    ]


def _find_root(parent: list[int], node: int) -> int:
    return node if parent[node] == node else _find_root(parent, parent[node])


def _union_find_groups(count: int, edges: list[tuple[int, int]]) -> list[list[int]]:
    parent = list(range(count))
    for left, right in edges:
        if (root_l := _find_root(parent, left)) != (root_r := _find_root(parent, right)):
            parent[root_r] = root_l
    buckets: dict[int, list[int]] = defaultdict(list)
    for idx in range(count):
        buckets[_find_root(parent, idx)].append(idx)
    return [members for members in buckets.values() if len(members) > 1]


def _is_duplicate_pair(left: TypeRecord, right: TypeRecord, features: dict[str, str | None], *, exact: bool) -> bool:
    if left.path == right.path or left.bases != right.bases:
        return False
    left_feat, right_feat = features.get(left.path), features.get(right.path)
    if left_feat is not None and right_feat is not None and left_feat != right_feat:
        return False
    return exact or len(left.fields & right.fields) / len(left.fields | right.fields) >= JACCARD_THRESHOLD


def _bucket_edges(
    records: list[TypeRecord], indices: list[int], features: dict[str, str | None], *, exact: bool
) -> list[tuple[int, int]]:
    return [
        (left_idx, right_idx)
        for pos, left_idx in enumerate(indices)
        for right_idx in indices[pos + 1 :]
        if _is_duplicate_pair(records[left_idx], records[right_idx], features, exact=exact)
    ]


def _duplicate_groups(records: list[TypeRecord], features: dict[str, str | None]) -> list[list[TypeRecord]]:
    by_name: dict[tuple[str, str, str], list[int]] = defaultdict(list)
    by_fields: dict[tuple[str, str, frozenset[str]], list[int]] = defaultdict(list)
    for idx, rec in enumerate(records):
        by_name[(rec.ecosystem, rec.root, rec.name.lower())].append(idx)
        if len(rec.fields) >= MIN_RENAMED_FIELDS:
            by_fields[(rec.ecosystem, rec.root, rec.fields)].append(idx)
    edges = [
        *(e for b in by_name.values() if len(b) > 1 for e in _bucket_edges(records, b, features, exact=False)),
        *(e for b in by_fields.values() if len(b) > 1 for e in _bucket_edges(records, b, features, exact=True)),
    ]
    return [
        sorted((records[idx] for idx in group), key=lambda r: (r.path, r.line, r.name))
        for group in _union_find_groups(len(records), edges)
    ]


def _group_finding(group: list[TypeRecord], checked: set[str]) -> Finding | None:
    reported = next((rec for rec in group if rec.path in checked), None)
    if reported is None or not (counterparts := [rec for rec in group if rec.path != reported.path]):
        return None
    others = ", ".join(f"{rec.name} at {rec.path}:{rec.line}" for rec in counterparts)
    msg = f"type {reported.name} duplicates {others}; consolidate into one shared definition"
    return Finding(reported.path, reported.line, CHECK_ID, Severity.WARNING, msg)


def check_duplicate_types(paths: list[str]) -> list[Finding]:
    if not any(_ecosystem_for(path) is not None for path in paths):
        return []
    checked = set(paths)
    expanded, _ = expand_repository_files(paths, capture_stats=False, suffixes=COMPARED_SUFFIXES)
    records = [rec for path in expanded for rec in _file_records(path)]
    if len(records) <= 1:
        return []
    features = _isolated_features(paths, {rec.path for rec in records})
    findings = [
        finding for grp in _duplicate_groups(records, features) if (finding := _group_finding(grp, checked)) is not None
    ]
    return sorted(findings, key=lambda f: (f.path, f.line, f.check_id, f.message))


CHECK = PathCheck(CHECK_ID, "Duplicate Type and Model Definitions", SUMMARY, check_duplicate_types)
