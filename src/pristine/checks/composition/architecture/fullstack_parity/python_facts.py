import ast
import re
from collections.abc import Iterator
from pathlib import PurePosixPath
from typing import NamedTuple

from pristine.checks.composition.ast_names import dotted_name as dotted
from pristine.imports.python_statements import parse_python_ast

HTTP_METHODS = frozenset({"get", "post", "put", "patch", "delete"})
DIRECT_PY_PREFILTER = ("APIRouter", "include_router", "BaseSettings")
ROUTE_PY_PREFILTER = (".get(", ".post(", ".put(", ".patch(", ".delete(", ".api_route(")
PARAM_RE = re.compile(r"(?:\$\{[^}]+\}|\{[^}]+\}|\[[^\]]+\])")
FILE_ROUTER_MARKER = "/routers/api/"
FILE_ROUTER_NAMES = frozenset({"route.py"})
_BODY_ONLY = (
    ast.FunctionDef,
    ast.AsyncFunctionDef,
    ast.ClassDef,
    ast.With,
    ast.AsyncWith,
    ast.ExceptHandler,
    ast.match_case,
)
_BODY_ORELSE = (ast.If, ast.For, ast.AsyncFor, ast.While)
_TRY_NODES = (ast.Try, ast.TryStar)


def has_py_signal(text: str) -> bool:
    return any(t in text for t in DIRECT_PY_PREFILTER) or ("@" in text and any(t in text for t in ROUTE_PY_PREFILTER))


def norm_route(*parts: str) -> str:
    joined = "/".join(p.split("?", 1)[0].strip("/") for p in parts if p)
    return re.sub(r"/+", "/", f"/{PARAM_RE.sub('{}', joined)}").rstrip("/") or "/"


def file_router_prefix(path: str) -> str | None:
    normalized, pure = f"/{path.lstrip('/')}", PurePosixPath(path)
    if FILE_ROUTER_MARKER in normalized:
        parts = list(PurePosixPath(normalized.split(FILE_ROUTER_MARKER, 1)[1]).with_suffix("").parts)
        return norm_route("api", *(parts[:-1] if parts and parts[-1] == "route" else parts))
    if pure.name in FILE_ROUTER_NAMES or any(part.startswith("[") and part.endswith("]") for part in pure.parts):
        return norm_route(*pure.with_suffix("").parts)
    return None


class PyFacts(NamedTuple):
    routers: dict[str, tuple[int, str]]
    routes: list[tuple[str, str, str, int]]
    has_include: bool
    mounts: list[tuple[str, str]]
    imports: dict[str, tuple[int, str | None]]
    settings: dict[str, tuple[int, str]]


def _iter_stmts(body: list[ast.stmt]) -> Iterator[ast.AST]:
    pending: list[ast.AST] = list(reversed(body))
    while pending:
        node = pending.pop()
        yield node
        if isinstance(node, _BODY_ONLY):
            pending.extend(reversed(node.body))
        elif isinstance(node, _BODY_ORELSE):
            pending.extend((*reversed(node.orelse), *reversed(node.body)))
        elif isinstance(node, _TRY_NODES):
            pending.extend(
                (*reversed(node.finalbody), *reversed(node.orelse), *reversed(node.handlers), *reversed(node.body))
            )
        elif isinstance(node, ast.Match):
            pending.extend(reversed(node.cases))


def _str_const(node: ast.AST | None) -> str:
    return node.value if isinstance(node, ast.Constant) and isinstance(node.value, str) else ""


def _kw_str(call: ast.Call, name: str) -> str:
    return _str_const(next((kw.value for kw in call.keywords if kw.arg == name), None))


def _dec_routes(dec: ast.Call) -> list[tuple[str, str, str, int]]:
    if not isinstance(dec.func, ast.Attribute) or (recv := dotted(dec.func.value)) is None:
        return []
    raw = (_str_const(dec.args[0]) if dec.args else "") or _kw_str(dec, "path")
    if dec.func.attr in HTTP_METHODS:
        return [(recv, dec.func.attr.upper(), raw, dec.lineno)]
    kw = next((k.value for k in dec.keywords if k.arg == "methods"), None) if dec.func.attr == "api_route" else None
    elts = kw.elts if isinstance(kw, (ast.List, ast.Tuple, ast.Set)) else ()
    return [(recv, val.upper(), raw, dec.lineno) for e in elts if (val := _str_const(e))]


def _assign_pair(stmt: ast.stmt) -> tuple[str, ast.expr | None] | None:
    if isinstance(stmt, ast.Assign) and len(stmt.targets) == 1 and isinstance(stmt.targets[0], ast.Name):
        return stmt.targets[0].id, stmt.value
    return (
        (stmt.target.id, stmt.value) if isinstance(stmt, ast.AnnAssign) and isinstance(stmt.target, ast.Name) else None
    )


def _config_prefix(body: list[ast.stmt]) -> str:
    return next((v for s in body if (p := _assign_pair(s)) and p[0] == "env_prefix" and (v := _str_const(p[1]))), "")


def _dict_env_prefix(node: ast.Dict) -> str:
    pairs = zip(node.keys, node.values, strict=False)
    return next((v for k, val in pairs if _str_const(k) == "env_prefix" and (v := _str_const(val))), "")


def _env_prefix(cls: ast.ClassDef) -> str:
    for stmt in cls.body:
        if isinstance(stmt, ast.ClassDef) and stmt.name == "Config" and (prefix := _config_prefix(stmt.body)):
            return prefix
        if (pair := _assign_pair(stmt)) is None or pair[0] != "model_config":
            continue
        if isinstance(pair[1], ast.Call):
            return _kw_str(pair[1], "env_prefix")
        if isinstance(pair[1], ast.Dict):
            return _dict_env_prefix(pair[1])
    return ""


def _record_settings_class(cls: ast.ClassDef, fields: dict[str, tuple[int, str]]) -> None:
    if not any((dotted(b) or "").endswith("BaseSettings") for b in cls.bases):
        return
    prefix = _env_prefix(cls)
    for stmt in cls.body:
        if not isinstance(stmt, ast.AnnAssign) or not isinstance(stmt.target, ast.Name):
            continue
        ann = stmt.annotation.value if isinstance(stmt.annotation, ast.Subscript) else stmt.annotation
        if (
            (dotted(ann) or "").rsplit(".", 1)[-1] != "ClassVar"
            and not stmt.target.id.startswith("_")
            and stmt.target.id != "model_config"
        ):
            fields.setdefault(f"{prefix}{stmt.target.id}".lower(), (stmt.lineno, stmt.target.id))


def _router_decl(stmt: ast.stmt) -> tuple[str, int, str] | None:
    target = stmt.targets[0] if isinstance(stmt, ast.Assign) and stmt.targets else getattr(stmt, "target", None)
    val = getattr(stmt, "value", None)
    if isinstance(target, ast.Name) and isinstance(val, ast.Call) and (dotted(val.func) or "").endswith("APIRouter"):
        return target.id, stmt.lineno, _kw_str(val, "prefix")
    return None


def _include_router_target(call: ast.Call) -> str | None:
    arg = call.args[0] if call.args else next((kw.value for kw in call.keywords if kw.arg == "router"), None)
    return dotted(arg) if arg is not None else None


def _record_imports(node: ast.AST, imps: dict[str, tuple[int, str | None]]) -> None:
    if isinstance(node, ast.Import):
        imps.update((a.asname or a.name.split(".")[0], (node.lineno, None)) for a in node.names)
    elif isinstance(node, ast.ImportFrom):
        imps.update((a.asname or a.name, (node.lineno, a.name)) for a in node.names if a.name != "*")


def _fn_routes(stmt: ast.FunctionDef | ast.AsyncFunctionDef) -> list[tuple[str, str, str, int]]:
    return [r for d in stmt.decorator_list if isinstance(d, ast.Call) for r in _dec_routes(d)]


def _collect_stmt_facts(
    body: list[ast.stmt], *, want_routes: bool, want_settings: bool, want_include: bool
) -> tuple[list[tuple[str, str, str, int]], dict[str, tuple[int, str]], dict[str, tuple[int, str | None]]]:
    routes: list[tuple[str, str, str, int]] = []
    settings: dict[str, tuple[int, str]] = {}
    imps: dict[str, tuple[int, str | None]] = {}
    for stmt in _iter_stmts(body):
        if want_routes and isinstance(stmt, (ast.FunctionDef, ast.AsyncFunctionDef)) and stmt.decorator_list:
            routes.extend(_fn_routes(stmt))
        elif want_settings and isinstance(stmt, ast.ClassDef):
            _record_settings_class(stmt, settings)
        elif want_include:
            _record_imports(stmt, imps)
    return routes, settings, imps


def analyze_python(text: str, *, tree: ast.Module | None = None) -> PyFacts | None:
    if (parsed := parse_python_ast(text) if tree is None else tree) is None:
        return None
    routers = (
        {name: (ln, pfx) for stmt in parsed.body if (decl := _router_decl(stmt)) for name, ln, pfx in (decl,)}
        if "APIRouter" in text
        else {}
    )
    want_r, want_s, want_i = "@" in text, "BaseSettings" in text, "include_router" in text
    routes, settings, imps = (
        _collect_stmt_facts(parsed.body, want_routes=want_r, want_settings=want_s, want_include=want_i)
        if want_r or want_s or want_i
        else ([], {}, {})
    )
    inc = (
        [n for n in ast.walk(parsed) if isinstance(n, ast.Call) and (dotted(n.func) or "").endswith("include_router")]
        if want_i
        else []
    )
    mounts = [(t, _kw_str(c, "prefix")) for c in inc if (t := _include_router_target(c)) is not None]
    return PyFacts(routers, routes, bool(inc), mounts, imps, settings)
