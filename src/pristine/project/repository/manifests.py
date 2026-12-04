import json
import re
import tomllib
from collections.abc import Callable, Iterable, Mapping
from dataclasses import dataclass

from pristine.project.repository.tools import Ecosystem

REQUIREMENT_NAME = re.compile(r"^\s*([A-Za-z0-9][A-Za-z0-9._-]*)")
PYTHON_NAME_SEPARATORS = re.compile(r"[-_.]+")
JAVASCRIPT_RUNTIMES = frozenset({"node", "bun"})
PACKAGE_DEPENDENCY_TABLES = ("dependencies", "devDependencies", "optionalDependencies", "peerDependencies")


@dataclass(frozen=True)
class Manifest:
    path: str
    dependencies: frozenset[str]
    settings: Mapping[str, object]
    scripts: Mapping[str, str]
    pins_runtime: bool


def table(document: object, key: str) -> dict[str, object]:
    value = document.get(key) if isinstance(document, dict) else None
    return dict[str, object](value) if isinstance(value, dict) else {}


def array(document: object, key: str) -> list[object]:
    value = document.get(key) if isinstance(document, dict) else None
    return list[object](value) if isinstance(value, list) else []


def python_name(name: str) -> str:
    return PYTHON_NAME_SEPARATORS.sub("-", name).lower()


def requirement_names(requirements: Iterable[object]) -> set[str]:
    matches = (REQUIREMENT_NAME.match(req) for req in requirements if isinstance(req, str))
    return {python_name(match[1]) for match in matches if match}


def pyproject_dependencies(document: dict[str, object]) -> frozenset[str]:
    project, tool = table(document, "project"), table(document, "tool")
    poetry = table(tool, "poetry")
    requirement_lists = [
        array(project, "dependencies"),
        array(table(tool, "uv"), "dev-dependencies"),
        *(v for v in table(project, "optional-dependencies").values() if isinstance(v, list)),
        *(v for v in table(document, "dependency-groups").values() if isinstance(v, list)),
    ]
    poetry_tables = [
        table(poetry, "dependencies"),
        table(poetry, "dev-dependencies"),
        *(table(group, "dependencies") for group in table(poetry, "group").values()),
    ]
    names = {name for requirements in requirement_lists for name in requirement_names(requirements)}
    return frozenset(names | {python_name(name) for dependencies in poetry_tables for name in dependencies})


def read_pyproject(path: str, text: str) -> Manifest:
    document = tomllib.loads(text)
    tool = table(document, "tool")
    pins_runtime = "requires-python" in table(document, "project") or "python" in table(
        table(tool, "poetry"), "dependencies"
    )
    return Manifest(path, pyproject_dependencies(document), tool, {}, pins_runtime)


def read_package_json(path: str, text: str) -> Manifest:
    document = json.loads(text)
    if not isinstance(document, dict):
        raise TypeError("the top level is not a JSON object")
    dependencies = frozenset(name for key in PACKAGE_DEPENDENCY_TABLES for name in table(document, key))
    scripts = {name: body for name, body in table(document, "scripts").items() if isinstance(body, str)}
    package_manager = document.get("packageManager")
    pins_runtime = (isinstance(package_manager, str) and package_manager.startswith("bun@")) or not table(
        document, "engines"
    ).keys().isdisjoint(JAVASCRIPT_RUNTIMES)
    return Manifest(path, dependencies, document, scripts, pins_runtime)


MANIFEST_READERS: dict[Ecosystem, tuple[str, Callable[[str, str], Manifest]]] = {
    Ecosystem.PYTHON: ("pyproject.toml", read_pyproject),
    Ecosystem.JAVASCRIPT: ("package.json", read_package_json),
}
