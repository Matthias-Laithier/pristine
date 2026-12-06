import posixpath
from collections.abc import Iterable
from dataclasses import dataclass, field
from functools import lru_cache

from pristine.imports.python_statements import PythonImport

PACKAGE_INIT = "__init__.py"
PYTHON_SUFFIX = ".py"
PARENT_DIRECTORY = ".."
MAX_NAMESPACE_DEPTH = 3
TEST_ROOT_NAMES = frozenset({"tests", "test"})
EMPTY_ROOTS: frozenset[str] = frozenset[str]()


def _split_path(path: str) -> tuple[str, str]:
    slash = path.rfind("/")
    if slash <= 0:
        return ("/", path[1:]) if slash == 0 else ("", path)
    return (path[:slash], path[slash + 1 :]) if path[slash - 1] != "/" else posixpath.split(path)


def _join_loc(base: str, rel: str) -> str:
    if not rel:
        return base
    if "//" in rel:
        return posixpath.normpath(posixpath.join(base, rel))
    return rel if base == "." else (f"/{rel}" if base == "/" else f"{base}/{rel}")


@dataclass(frozen=True, slots=True)
class PythonModule:
    path: str
    name: str
    root: str
    directory: str = field(init=False, compare=False, repr=False)

    def __post_init__(self) -> None:
        object.__setattr__(self, "directory", _split_path(self.path)[0])


def dotted_prefixes(imports: Iterable[PythonImport]) -> set[str]:
    prefixes: set[str] = set()
    add = prefixes.add
    for statement in imports:
        if statement.level != 0 or not (module := statement.module):
            continue
        for name in statement.names:
            add(f"{module}.{name}")
        current = module
        while current and current not in prefixes:
            add(current)
            dot = current.rfind(".")
            current = current[:dot] if dot > 0 else ""
    return prefixes


def package_chain(path: str, package_directories: set[str]) -> tuple[str, list[str]]:
    directory, base = _split_path(path)
    parts = [] if base == PACKAGE_INIT else [base[: -len(PYTHON_SUFFIX)]]
    while directory and directory in package_directories:
        directory, name = _split_path(directory)
        parts.append(name)
    parts.reverse()
    return directory, parts


def enclosing_namespaces(root: str, top_level: str, imported_prefixes: set[str]) -> list[str]:
    names: list[str] = []
    namespaces: list[str] = []
    directory = root
    for _ in range(MAX_NAMESPACE_DEPTH):
        directory, name = _split_path(directory)
        if not name:
            break
        names.insert(0, name)
        if ".".join([*names, top_level]) in imported_prefixes:
            namespaces = list(names)
    return namespaces


def python_module(path: str, package_directories: set[str], imported_prefixes: set[str]) -> PythonModule | None:
    root, parts = package_chain(path, package_directories)
    if not parts:
        return None
    namespaces = enclosing_namespaces(root, parts[0], imported_prefixes)
    for _ in namespaces:
        root = _split_path(root)[0]
    return PythonModule(path, ".".join([*namespaces, *parts]), root)


def _module_loc(m: PythonModule) -> str:
    return posixpath.normpath(m.directory) if m.path.endswith("/__init__.py") or m.path == PACKAGE_INIT else m.path[:-3]


def shared_depth(first: str, second: str) -> int:
    depth = 0
    for first_part, second_part in zip(first.split("/"), second.split("/"), strict=False):
        if first_part != second_part:
            break
        depth += 1
    return depth


@lru_cache(maxsize=256)
def _sibling_source_roots(root: str) -> frozenset[str]:
    leading = "/" if root.startswith("/") else ""
    parts = [part for part in root.split("/") if part and part != "."]
    for index in range(len(parts) - 1, -1, -1):
        if parts[index].lower() in TEST_ROOT_NAMES:
            prefix = f"{leading}{'/'.join(parts[:index])}"
            return frozenset({posixpath.join(prefix, "src") if prefix else "src", prefix})
    return EMPTY_ROOTS


class ModuleIndex:
    def __init__(self, modules: list[PythonModule]) -> None:
        self.by_name: dict[str, list[PythonModule]] = {}
        for module in modules:
            self.by_name.setdefault(module.name, []).append(module)
            if module.name.startswith("src."):
                src_root = posixpath.join(module.root, "src") if module.root else "src"
                stripped = module.name.removeprefix("src.")
                self.by_name.setdefault(stripped, []).append(PythonModule(module.path, stripped, src_root))
        self.by_location = {_module_loc(m): m.path for m in modules}
        self.parent_modules = {name.rsplit(".", 1)[0] for name in self.by_name if "." in name}
        self._location_parents = {loc.rsplit("/", 1)[0] if "/" in loc else "." for loc in self.by_location}
        self._rel_base: dict[tuple[str, int], str] = {}

    def absolute(self, importer: PythonModule, name: str) -> str | None:
        candidates = self.by_name.get(name)
        if candidates is None:
            return None
        if len(candidates) == 1 and (candidates[0].root == importer.root or "." in name):
            return candidates[0].path
        alt_root = (
            (posixpath.join(importer.root, "src") if importer.root else "src")
            if importer.name.startswith("src.")
            else None
        )
        for candidate in candidates:
            if candidate.root in (importer.root, alt_root):
                return candidate.path
        if sibling_roots := _sibling_source_roots(importer.root):
            sibling_hits = [candidate.path for candidate in candidates if candidate.root in sibling_roots]
            if len(sibling_hits) == 1:
                return sibling_hits[0]
        if "." not in name:
            return None
        depths = sorted((shared_depth(importer.path, candidate.path), candidate.path) for candidate in candidates)
        closest_depth, closest_path = depths[-1]
        return closest_path if len(depths) == 1 or depths[-2][0] < closest_depth else None

    def _relative_base(self, directory: str, level: int) -> str:
        key = (directory, level)
        if (base := self._rel_base.get(key)) is None:
            package = directory if level == 1 else posixpath.join(directory, *[PARENT_DIRECTORY] * (level - 1))
            base = posixpath.normpath(package)
            self._rel_base[key] = base
        return base

    def relative(self, importer: PythonModule, level: int, name: str) -> str | None:
        base = self._relative_base(importer.directory, level)
        return self.by_location.get(_join_loc(base, name.replace(".", "/")) if name else base)

    def resolve(self, importer: PythonModule, level: int, name: str) -> str | None:
        return self.absolute(importer, name) if level == 0 else self.relative(importer, level, name)

    def _collect(
        self, importer: PythonModule, names: tuple[str, ...], module: str, fallback: str | None, mod_loc: str | None
    ) -> list[str]:
        resolved: list[str] = []
        seen: set[str] = set()
        for name in names:
            if mod_loc is not None:
                hit = self.by_location.get(_join_loc(mod_loc, name.replace(".", "/") if "." in name else name))
            else:
                sub = f"{module}.{name}" if module else name
                hit = self.absolute(importer, sub) if sub in self.by_name else None
            if (target := hit or fallback) is not None and target not in seen:
                seen.add(target)
                resolved.append(target)
        return resolved

    def targets(self, importer: PythonModule, statement: PythonImport) -> list[str]:
        module, level, names = statement.module, statement.level, statement.names
        if not names:
            target = self.resolve(importer, level, module)
            return [] if target is None else [target]
        if level == 0:
            fallback = self.absolute(importer, module)
            if module and module not in self.parent_modules:
                return [] if fallback is None else [fallback]
            return self._collect(importer, names, module, fallback, None)
        base = self._relative_base(importer.directory, level)
        mod_loc = _join_loc(base, module.replace(".", "/")) if module else base
        fallback = self.by_location.get(mod_loc)
        if mod_loc not in self._location_parents:
            return [] if fallback is None else [fallback]
        return self._collect(importer, names, module, fallback, mod_loc)
