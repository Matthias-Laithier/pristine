import ast
import posixpath
import re
from collections import defaultdict
from pathlib import PurePosixPath

from pristine.checks.composition.directory_direction import is_ancestor
from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path
from pristine.imports.barrels import SCRIPT_INDEX_NAMES
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.python_statements import PythonImport, python_imports
from pristine.imports.repository import parsed_ast, repository_import_graph, session_python_imports
from pristine.reports.findings import Finding, Severity

CHECK_ID, PYTHON_INIT, PYTHON_MAIN = "DEP-8", "__init__.py", "__main__.py"
FACADE_NAMES, EMPTY_EXPORTS = SCRIPT_INDEX_NAMES | {PYTHON_INIT}, frozenset[str]()
ROOT_DIRS, INTERNAL_FOLDERS = frozenset({".", "src", "app", "packages", "apps"}), frozenset({"internal", "_internal"})
SCRIPT_NOISE = re.compile(r"//[^\n]*|/\*.*?\*/|'(?:\\.|[^'\\\n])*'|\"(?:\\.|[^\"\\\n])*\"|`(?:\\.|[^`\\])*`", re.DOTALL)
SCRIPT_EXPORT, SCRIPT_LINE_EXPORT = re.compile(r"\bexport\b"), re.compile(r"(?m)^[ \t]*export\b")
PRIVATE_MSG = "imports private internal module '{}' across directory boundaries; expose a public contract instead"
BYPASS_MSG = "bypasses facade '{}' by importing internal module '{}'; import from the directory facade instead"
SUMMARY = (
    "Cross-directory imports that bypass a directory's public facade (index.{ts,tsx,js,jsx} with exports "
    "or a Python subpackage __init__.py re-exporting submodules in __all__) or import private modules "
    "(leading underscore files or internal/_internal directories). Tests are exempt."
)

type Facade = tuple[str, frozenset[str]]
type PotentialMap = dict[tuple[str, bool], list[str]]
type ResolvedMap = dict[tuple[str, bool], Facade | None]
type ImportCache = dict[str, dict[int, list[PythonImport]]]


def _is_test(path: str, dcache: dict[str, bool]) -> bool:
    if "//" in path or path.endswith("/"):
        return is_test_path(PurePosixPath(path))
    slash, name = path.rfind("/"), path[path.rfind("/") + 1 :]
    if name == PYTEST_CONFTEST or (("test" in name or ".spec." in name) and TEST_FILE_NAME.fullmatch(name) is not None):
        return True
    if slash <= 0:
        return False
    parent = path[:slash]
    if parent not in dcache:
        dcache[parent] = any(holds_test_material(p) for p in parent.split("/") if p != ".")
    return dcache[parent]


def _dir_of(path: str) -> str:
    if "//" in path:
        return posixpath.dirname(path) or "."
    return "." if (s := path.rfind("/")) < 0 else ("/" if s == 0 else path[:s])


def _py_exports(path: str, text: str, pkg: str) -> frozenset[str]:
    if "__all__" not in text or (mod := parsed_ast(path, text)) is None:
        return EMPTY_EXPORTS
    exports: set[str] = set()
    for s in mod.body:
        is_all = (
            isinstance(s, ast.Assign) and any(isinstance(t, ast.Name) and t.id == "__all__" for t in s.targets)
        ) or (isinstance(s, ast.AnnAssign) and isinstance(s.target, ast.Name) and s.target.id == "__all__")
        if not is_all or not isinstance(s.value, (ast.List, ast.Tuple)):
            continue
        exports.update(i.value for i in s.value.elts if isinstance(i, ast.Constant) and isinstance(i.value, str))
    if not exports:
        return EMPTY_EXPORTS
    reexp = {
        a.asname or a.name
        for s in mod.body
        if isinstance(s, ast.ImportFrom)
        and (s.level == 1 or (s.level == 0 and bool(s.module) and pkg in s.module.split(".")))
        for a in s.names
    }
    return frozenset(exports) if exports & reexp else EMPTY_EXPORTS


def _resolve(key: tuple[str, bool], pot: PotentialMap, res: ResolvedMap, srcs: dict[str, SourceFile]) -> Facade | None:
    if key in res:
        return res[key]
    pdir, is_py = key
    for path in reversed(sorted(pot[key]) if len(pot[key]) > 1 else pot[key]):
        text = srcs[path].text
        if is_py and (exports := _py_exports(path, text, posixpath.basename(pdir))):
            return res.setdefault(key, (path, exports))
        if not is_py and "export" in text and "/*" not in text and "`" not in text and SCRIPT_LINE_EXPORT.search(text):
            return res.setdefault(key, (path, EMPTY_EXPORTS))
        if not is_py and "export" in text and SCRIPT_EXPORT.search(SCRIPT_NOISE.sub(" ", text)):
            return res.setdefault(key, (path, EMPTY_EXPORTS))
    res[key] = None
    return None


def _private_owner(path: str) -> str | None:
    if not (parts := [p for p in path.split("/") if p and p != "."]):
        return None
    name, dot, pfx = parts[-1], parts[-1].rfind("."), "/" if path.startswith("/") else ""
    stem = name[:dot] if 0 < dot < len(name) - 1 else name
    priv = stem.startswith("_") and not (stem.startswith("__") and stem.endswith("__")) and stem != "__root"
    if priv and name not in {PYTHON_INIT, PYTHON_MAIN}:
        return f"{pfx}{'/'.join(parts[:-1])}" if len(parts) > 1 else (pfx or ".")
    if "internal" not in path or not (indices := [i for i, p in enumerate(parts[:-1]) if p in INTERNAL_FOLDERS]):
        return None
    idx, parents = indices[-1], parts[:-1]
    owner = f"{pfx}{'/'.join(parents[:idx])}" if idx > 0 else (pfx or ".")
    return f"{pfx}{'/'.join(parents[: idx + 1])}" if owner in ROOT_DIRS else owner


def _target_dirs(target: str, pot: PotentialMap) -> tuple[str, ...]:
    is_py = target.endswith(".py")
    if "//" in target or target.startswith(("/", "./")):
        return tuple(d for p in reversed(PurePosixPath(target).parents) if ((d := str(p)), is_py) in pot)
    dirs, idx = list[str](), target.find("/")
    while idx != -1:
        dirs.extend((d,) if ((d := target[:idx]), is_py) in pot else ())
        idx = target.find("/", idx + 1)
    return tuple(dirs)


def _uses_py(edge: ImportEdge, fdir: str, exports: frozenset[str], srcs: dict[str, SourceFile], c: ImportCache) -> bool:
    if not edge.source.endswith(".py") or not exports:
        return False
    tdir, tname = _dir_of(edge.target), edge.target[edge.target.rfind("/") + 1 :]
    dot = tname.rfind(".")
    child = (tname[:dot] if 0 < dot < len(tname) - 1 else tname) if tdir == fdir else ""
    if tdir != fdir and tname == PYTHON_INIT and _dir_of(tdir) == fdir:
        child = tdir[tdir.rfind("/") + 1 :]
    if not child or child not in exports:
        return False
    if edge.source not in c:
        grouped: dict[int, list[PythonImport]] = defaultdict(list)
        if (stmts := session_python_imports(edge.source)) is None:
            stmts = python_imports(srcs[edge.source].text, tree=parsed_ast(edge.source, srcs[edge.source].text))
        for s in stmts:
            grouped[s.line].append(s)
        c[edge.source] = grouped
    pkg, line_stmts = fdir[fdir.rfind("/") + 1 :], c[edge.source].get(edge.line, ())
    return any(child in s.names and (s.module == pkg or s.module.endswith(f".{pkg}")) for s in line_stmts)


def _potential_facades(sources: dict[str, SourceFile], checked: set[str], dir_tests: dict[str, bool]) -> PotentialMap:
    pot: PotentialMap = defaultdict(list)
    for path in sources:
        if (name := path[path.rfind("/") + 1 :]) not in FACADE_NAMES:
            continue
        pdir = _dir_of(path)
        if pdir in ROOT_DIRS or (path not in checked and _is_test(path, dir_tests)):
            continue
        gp = posixpath.dirname(pdir) if name == PYTHON_INIT else ""
        if name == PYTHON_INIT and (f"{gp}/{PYTHON_INIT}" if gp else PYTHON_INIT) not in sources:
            continue
        pot[pdir, name == PYTHON_INIT].append(path)
    return pot


def _crossed(
    sdir: str, dst: str, dirs: tuple[str, ...], pot: PotentialMap, res: ResolvedMap, srcs: dict[str, SourceFile]
) -> tuple[str, Facade] | None:
    is_py, weird = dst.endswith(".py"), "//" in sdir or sdir.startswith("./") or "//" in dst or dst.startswith("./")
    for d in dirs:
        if sdir == d or (sdir.startswith(d) and len(sdir) > len(d) and sdir[len(d)] == "/"):
            continue
        if (len(pot[d, is_py]) == 1 and pot[d, is_py][0] == dst) or (weird and is_ancestor(d, sdir)):
            continue
        if (facade := _resolve((d, is_py), pot, res, srcs)) is not None and dst != facade[0]:
            return d, facade
    return None


def check_facade_boundaries(paths: list[str]) -> list[Finding]:
    dir_tests: dict[str, bool] = {}
    if not (checked := {path for path in paths if not _is_test(path, dir_tests)}):
        return []
    srcs, edges = repository_import_graph(paths)
    pot = _potential_facades(srcs, checked, dir_tests)
    res: ResolvedMap = {}
    imps: ImportCache = {}
    owners, pdirs, tests = dict[str, str | None](), dict[str, tuple[str, ...]](), dict[str, bool]()
    seen, tagged = set[tuple[str, int, str]](), list[tuple[tuple[str, int, str], Finding]]()
    for edge in edges:
        src, dst = edge.source, edge.target
        if src == dst or src not in checked or (sdir := _dir_of(src)) == _dir_of(dst):
            continue
        if dst not in checked and (tests[dst] if dst in tests else tests.setdefault(dst, _is_test(dst, dir_tests))):
            continue
        if (key := (src, edge.line, dst)) in seen:
            continue
        seen.add(key)
        owner = owners[dst] if dst in owners else owners.setdefault(dst, _private_owner(dst))
        if owner is not None and sdir != owner and not is_ancestor(owner, sdir):
            tagged.append((key, Finding(src, edge.line, CHECK_ID, Severity.ERROR, PRIVATE_MSG.format(dst))))
            continue
        cdirs = pdirs[dst] if dst in pdirs else pdirs.setdefault(dst, _target_dirs(dst, pot))
        c = _crossed(sdir, dst, cdirs, pot, res, srcs)
        if c is not None and not _uses_py(edge, c[0], c[1][1], srcs, imps):
            tagged.append((key, Finding(src, edge.line, CHECK_ID, Severity.ERROR, BYPASS_MSG.format(c[1][0], dst))))
    return [f for _, f in sorted(tagged, key=lambda item: item[0])]


CHECK = PathCheck(CHECK_ID, "Public Facade and Private Internal Boundaries", SUMMARY, check_facade_boundaries)
