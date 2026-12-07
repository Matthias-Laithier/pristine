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

CHECK_ID, PYTHON_INIT, EMPTY_EXPORTS = "DEP-8", "__init__.py", frozenset[str]()
FACADE_NAMES = SCRIPT_INDEX_NAMES | {PYTHON_INIT}
ROOT_DIRS, INTERNAL_FOLDERS = frozenset({".", "src", "app", "packages", "apps"}), frozenset({"internal", "_internal"})
SCRIPT_NOISE = re.compile(r"//[^\n]*|/\*.*?\*/|'(?:\\.|[^'\\\n])*'|\"(?:\\.|[^\"\\\n])*\"|`(?:\\.|[^`\\])*`", re.DOTALL)
SCRIPT_EXPORT, SCRIPT_LINE_EXPORT = re.compile(r"\bexport\b"), re.compile(r"(?m)^[ \t]*export\b")
PRIVATE_MSG = "imports private internal module '{}' across directory boundaries; expose a public contract instead"
BYPASS_MSG = "bypasses facade '{}' by importing internal module '{}'; import from the directory facade instead"
SUMMARY = "Cross-directory imports that bypass a directory's public facade (index.{ts,tsx,js,jsx} with exports or a Python subpackage __init__.py re-exporting submodules in __all__) or import private modules (leading underscore files or internal/_internal directories). Tests are exempt."

type Fac = tuple[str, frozenset[str]]
type PotMap = dict[tuple[str, bool], list[str]]
type DirMap = dict[tuple[str, bool], tuple[tuple[str, str, str], ...]]
type DstInfo = tuple[str, str | None, tuple[tuple[str, str, str], ...], bool, bool]
type Ctx = tuple[PotMap, dict[tuple[str, bool], Fac | None], dict[str, SourceFile], dict[str, list[PythonImport]]]


def _is_test(path: str, dcache: dict[str, bool]) -> bool:
    if "//" in path or (slash := path.rfind("/")) == len(path) - 1:
        return is_test_path(PurePosixPath(path))
    name = path[slash + 1 :]
    if name == PYTEST_CONFTEST or (("test" in name or ".spec." in name) and TEST_FILE_NAME.fullmatch(name) is not None):
        return True
    if slash <= 0:
        return False
    par = path[:slash]
    if (test := dcache.get(par)) is None:
        dcache[par] = test = any(holds_test_material(p) for p in par.split("/") if p != ".")
    return test


def _dir_of(p: str) -> str:
    return posixpath.dirname(p) or "." if "//" in p else ("/" if (s := p.rfind("/")) == 0 else p[:s] if s > 0 else ".")


def _py_exports(path: str, text: str, pkg: str) -> frozenset[str]:
    if "__all__" not in text or (mod := parsed_ast(path, text)) is None:
        return EMPTY_EXPORTS
    exports, imports = set[str](), list[ast.ImportFrom]()
    for s in mod.body:
        if isinstance(s, ast.ImportFrom) and (
            s.level == 1 or (not s.level and bool(s.module) and pkg in s.module.split("."))
        ):
            imports.append(s)
            continue
        if not isinstance(s, (ast.Assign, ast.AnnAssign)) or not isinstance(s.value, (ast.List, ast.Tuple)):
            continue
        tgts = s.targets if isinstance(s, ast.Assign) else (s.target,)
        is_all = any(isinstance(t, ast.Name) and t.id == "__all__" for t in tgts)
        if not is_all:
            continue
        exports.update(i.value for i in s.value.elts if isinstance(i, ast.Constant) and isinstance(i.value, str))
    ok = bool(exports) and any((a.asname or a.name) in exports for s in imports for a in s.names)
    return frozenset(exports) if ok else EMPTY_EXPORTS


def _resolve(key: tuple[str, bool], ctx: Ctx) -> Fac | None:
    pot, res, srcs, _ = ctx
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
    return res.setdefault(key, None)


def _private_owner(path: str) -> str | None:
    if ("/_" not in path and "internal" not in path and not path.startswith("_")) or not (
        parts := [p for p in path.split("/") if p and p != "."]
    ):
        return None
    name, dot, pfx, parents = parts[-1], parts[-1].rfind("."), "/" if path.startswith("/") else "", parts[:-1]
    stem = name[:dot] if 0 < dot < len(name) - 1 else name
    if stem.startswith("_") and not (stem.startswith("__") and stem.endswith("__")) and stem != "__root":
        return f"{pfx}{'/'.join(parents)}" if parents else (pfx or ".")
    if "internal" not in path or not (idxs := [i for i, p in enumerate(parents) if p in INTERNAL_FOLDERS]):
        return None
    owner = f"{pfx}{'/'.join(parents[: idxs[-1]])}" if idxs[-1] > 0 else (pfx or ".")
    return f"{pfx}{'/'.join(parents[: idxs[-1] + 1])}" if owner in ROOT_DIRS else owner


def _dir_facades(ddir: str, target: str, pot: PotMap, cache: DirMap, *, py: bool) -> tuple[tuple[str, str, str], ...]:
    if "//" in target or target.startswith(("/", "./")):
        cands = [str(pr) for pr in reversed(PurePosixPath(target).parents)]
        return tuple((d, f"{d}/", p[0] if len(p) == 1 else "") for d in cands if (p := pot.get((d, py))) is not None)
    missing: list[str] = []
    while ddir != "." and (ddir, py) not in cache:
        missing.append(ddir)
        ddir = _dir_of(ddir)
    dirs: tuple[tuple[str, str, str], ...] = cache.get((ddir, py), ())
    for directory in reversed(missing):
        if (p := pot.get((directory, py))) is not None:
            dirs += ((directory, f"{directory}/", p[0] if len(p) == 1 else ""),)
        cache[directory, py] = dirs
    return dirs


def _uses_py(edge: ImportEdge, fdir: str, exports: frozenset[str], ctx: Ctx) -> bool:
    if not (src := edge.source).endswith(".py") or not exports:
        return False
    tdir, tname = _dir_of(edge.target), edge.target[edge.target.rfind("/") + 1 :]
    dot = tname.rfind(".")
    child = tname[:dot] if 0 < dot < len(tname) - 1 else tname
    if tdir != fdir:
        child = tdir[tdir.rfind("/") + 1 :] if tname == PYTHON_INIT and _dir_of(tdir) == fdir else ""
    if not child or child not in exports:
        return False
    srcs, cache = ctx[2], ctx[3]
    if (imports := cache.get(src)) is None and (imports := session_python_imports(src)) is None:
        txt = srcs[src].text
        imports = python_imports(txt, tree=parsed_ast(src, txt))
    cache[src] = imports
    pkg = posixpath.basename(fdir)
    return any(
        s.line == edge.line and child in s.names and (s.module == pkg or s.module.endswith(f".{pkg}")) for s in imports
    )


def _potential_facades(srcs: dict[str, SourceFile], checked: dict[str, str], dt: dict[str, bool]) -> PotMap:
    pot: PotMap = defaultdict(list)
    for path in srcs:
        if (name := path[path.rfind("/") + 1 :]) not in FACADE_NAMES:
            continue
        if (pdir := _dir_of(path)) in ROOT_DIRS or (path not in checked and _is_test(path, dt)):
            continue
        gp = posixpath.dirname(pdir) if name == PYTHON_INIT else ""
        if name != PYTHON_INIT or (f"{gp}/{PYTHON_INIT}" if gp else PYTHON_INIT) in srcs:
            pot[pdir, name == PYTHON_INIT].append(path)
    return pot


def _violation(edge: ImportEdge, sdir: str, info: DstInfo, ctx: Ctx, *, sw: bool) -> Finding | None:
    _, owner, cdirs, is_py, dw = info
    if owner is not None and sdir != owner and not is_ancestor(owner, sdir):
        return Finding(edge.source, edge.line, CHECK_ID, Severity.ERROR, PRIVATE_MSG.format(edge.target))
    for d, d_slash, only in cdirs:
        if sdir == d or sdir.startswith(d_slash) or edge.target == only or ((sw or dw) and is_ancestor(d, sdir)):
            continue
        if (f := _resolve((d, is_py), ctx)) is None or edge.target == f[0]:
            continue
        if _uses_py(edge, d, f[1], ctx):
            return None
        return Finding(edge.source, edge.line, CHECK_ID, Severity.ERROR, BYPASS_MSG.format(f[0], edge.target))
    return None


def _dst_info(dst: str, checked: dict[str, str], dt: dict[str, bool], pot: PotMap, df: DirMap) -> DstInfo | None:
    if dst not in checked and _is_test(dst, dt):
        return None
    ddir, is_py = checked.get(dst) or _dir_of(dst), dst.endswith(".py")
    cdirs = _dir_facades(ddir, dst, pot, df, py=is_py) if pot else ()
    owner = _private_owner(dst)
    return (ddir, owner, cdirs, is_py, "//" in dst or dst.startswith("./")) if owner is not None or cdirs else None


def check_facade_boundaries(paths: list[str]) -> list[Finding]:
    if not paths:
        return []
    srcs, edges = repository_import_graph(paths)
    dt, dcache = dict[str, bool](), dict[str, DstInfo | None]()
    if not (checked := {p: _dir_of(p) for p in paths if p in srcs and not _is_test(p, dt)}):
        return []
    pot, df, tagged = _potential_facades(srcs, checked, dt), {}, dict[tuple[str, int, str], Finding]()
    ctx: Ctx = (pot, {}, srcs, {})
    sget, dget, prev_src, sdir, sw = checked.get, dcache.get, "", None, False
    for edge in edges:
        src, dst = edge.source, edge.target
        if src != prev_src:
            prev_src, sdir = src, sget(src)
            sw = sdir is not None and ("//" in sdir or sdir.startswith("./"))
        if sdir is None or src == dst:
            continue
        if (info := dget(dst)) is None and dst not in dcache:
            dcache[dst] = info = _dst_info(dst, checked, dt, pot, df)
        if info is not None and sdir != info[0] and (f := _violation(edge, sdir, info, ctx, sw=sw)) is not None:
            tagged[src, edge.line, dst] = f
    return [tagged[key] for key in sorted(tagged)]


CHECK = PathCheck(CHECK_ID, "Public Facade and Private Internal Boundaries", SUMMARY, check_facade_boundaries)
