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
type DstInfo = tuple[str, bool, str | None, tuple[tuple[str, str, str], ...], bool, bool]
type Ctx = tuple[PotMap, dict[tuple[str, bool], Fac | None], dict[str, SourceFile], dict[str, list[PythonImport]]]


def _is_test(path: str, dcache: dict[str, bool]) -> bool:
    if "//" in path or (slash := path.rfind("/")) == len(path) - 1:
        return is_test_path(PurePosixPath(path))
    name = path[slash + 1 :]
    if name == PYTEST_CONFTEST or (("test" in name or ".spec." in name) and TEST_FILE_NAME.fullmatch(name) is not None):
        return True
    if slash <= 0:
        return False
    if (par := path[:slash]) not in dcache:
        dcache[par] = any(holds_test_material(p) for p in par.split("/") if p != ".")
    return dcache[par]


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
    if (cached := cache.get((ddir, py))) is not None:
        return cached
    acc, dirs = "", list[tuple[str, str, str]]()
    for part in () if ddir == "." else ddir.split("/"):
        acc = f"{acc}/{part}" if acc else part
        if (p := pot.get((acc, py))) is not None:
            dirs.append((acc, f"{acc}/", p[0] if len(p) == 1 else ""))
    return cache.setdefault((ddir, py), tuple(dirs))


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
    if src not in cache:
        txt = srcs[src].text
        cache[src] = session_python_imports(src) or python_imports(txt, tree=parsed_ast(src, txt))
    pkg, line_stmts = fdir[fdir.rfind("/") + 1 :], [s for s in cache[src] if s.line == edge.line]
    return any(child in s.names and (s.module == pkg or s.module.endswith(f".{pkg}")) for s in line_stmts)


def _potential_facades(srcs: dict[str, SourceFile], checked: set[str], dt: dict[str, bool]) -> PotMap:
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
    ddir, is_t, owner, cdirs, is_py, dw = info
    if sdir == ddir or is_t or (owner is None and not cdirs):
        return None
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


def _dst_info(dst: str, checked: set[str], dt: dict[str, bool], pot: PotMap, df: DirMap) -> DstInfo:
    ddir, is_py, is_t = _dir_of(dst), dst.endswith(".py"), dst not in checked and _is_test(dst, dt)
    cdirs = () if is_t or not pot else _dir_facades(ddir, dst, pot, df, py=is_py)
    return ddir, is_t, None if is_t else _private_owner(dst), cdirs, is_py, "//" in dst or dst.startswith("./")


def check_facade_boundaries(paths: list[str]) -> list[Finding]:
    if not paths:
        return []
    srcs, edges = repository_import_graph(paths)
    dt, dcache = dict[str, bool](), dict[str, DstInfo]()
    if not (checked := {p for p in paths if p in srcs and not _is_test(p, dt)}):
        return []
    pot, df = _potential_facades(srcs, checked, dt), dict[tuple[str, bool], tuple[tuple[str, str, str], ...]]()
    ctx: Ctx = (pot, {}, srcs, {})
    seen, tagged = set[tuple[str, int, str]](), list[tuple[tuple[str, int, str], Finding]]()
    dget, prev_src, ok, sdir, sslash, slen, sw = dcache.get, "", False, "", "", 0, False
    for edge in edges:
        if (src := edge.source) == (dst := edge.target):
            continue
        if src != prev_src:
            prev_src, ok = src, src in checked
            sdir = _dir_of(src) if ok else ""
            sw = ok and ("//" in sdir or sdir.startswith("./"))
            sslash, slen = ("", 0) if not ok or sdir == "." else (f"{sdir}/", len(sdir) + 1)
        if not ok or (not sw and ((dst.startswith(sslash) and dst.find("/", slen) == -1) if slen else "/" not in dst)):
            continue
        info = dcache[dst] = _dst_info(dst, checked, dt, pot, df) if (cached := dget(dst)) is None else cached
        if (key := (src, edge.line, dst)) not in seen and (f := _violation(edge, sdir, info, ctx, sw=sw)) is not None:
            seen.add(key)
            tagged.append((key, f))
    return [f for _, f in sorted(tagged, key=lambda item: item[0])]


CHECK = PathCheck(CHECK_ID, "Public Facade and Private Internal Boundaries", SUMMARY, check_facade_boundaries)
