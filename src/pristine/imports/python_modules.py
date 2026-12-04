import posixpath
from dataclasses import dataclass, field
from functools import lru_cache

from pristine.imports.python_statements import PythonImport

PACKAGE_INIT = "__init__.py"
PYTHON_SUFFIX = ".py"
PARENT_DIRECTORY = ".."
MAX_NAMESPACE_DEPTH = 3
TEST_ROOT_NAMES = frozenset({"tests", "test"})
EMPTY_ROOTS: frozenset[str] = frozenset[str]()


@dataclass(frozen=True, slots=True)
class PythonModule:
    path: str
    name: str
    root: str
    directory: str = field(init=False, compare=False, repr=False)

    def __post_init__(self) -> None:
        object.__setattr__(self, "directory", posixpath.dirname(self.path))


def dotted_prefixes(imports: list[PythonImport]) -> set[str]:
    prefixes: set[str] = set()
    for statement in imports:
        if statement.level != 0:
            continue
        module = statement.module
        if not module:
            continue
        for name in statement.names:
            prefixes.add(f"{module}.{name}")
        current = module
        while current and current not in prefixes:
            prefixes.add(current)
            dot = current.rfind(".")
            current = current[:dot] if dot > 0 else ""
    return prefixes


def package_chain(path: str, package_directories: set[str]) -> tuple[str, list[str]]:
    directory, base = posixpath.split(path)
    parts = [] if base == PACKAGE_INIT else [base[: -len(PYTHON_SUFFIX)]]
    while directory and directory in package_directories:
        directory, name = posixpath.split(directory)
        parts.append(name)
    parts.reverse()
    return directory, parts


def enclosing_namespaces(root: str, top_level: str, imported_prefixes: set[str]) -> list[str]:
    names: list[str] = []
    namespaces: list[str] = []
    directory = root
    for _ in range(MAX_NAMESPACE_DEPTH):
        directory, name = posixpath.split(directory)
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
        root = posixpath.dirname(root)
    return PythonModule(path, ".".join([*namespaces, *parts]), root)


def module_location(path: str) -> str:
    directory, base = posixpath.split(path)
    if base == PACKAGE_INIT:
        return posixpath.normpath(directory)
    return path[: -len(PYTHON_SUFFIX)]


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
        self.by_location = {module_location(module.path): module.path for module in modules}

    def absolute(self, importer: PythonModule, name: str) -> str | None:
        candidates = self.by_name.get(name)
        if candidates is None:
            return None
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
        is_unique = len(depths) == 1 or depths[-2][0] < closest_depth
        return closest_path if is_unique else None

    def relative(self, importer: PythonModule, level: int, name: str) -> str | None:
        package = (
            importer.directory if level == 1 else posixpath.join(importer.directory, *[PARENT_DIRECTORY] * (level - 1))
        )
        joined = posixpath.join(package, name.replace(".", "/")) if name else package
        return self.by_location.get(posixpath.normpath(joined))

    def resolve(self, importer: PythonModule, level: int, name: str) -> str | None:
        if level == 0:
            return self.absolute(importer, name)
        return self.relative(importer, level, name)

    def targets(self, importer: PythonModule, statement: PythonImport) -> list[str]:
        module = statement.module
        level = statement.level
        if not statement.names:
            target = self.resolve(importer, level, module)
            return [] if target is None else [target]
        fallback = self.resolve(importer, level, module)
        resolved: list[str] = []
        seen: set[str] = set()
        for name in statement.names:
            sub = f"{module}.{name}" if module else name
            hit = (
                (self.absolute(importer, sub) if sub in self.by_name else None)
                if level == 0
                else self.relative(importer, level, sub)
            )
            target = hit or fallback
            if target is not None and target not in seen:
                seen.add(target)
                resolved.append(target)
        return resolved
