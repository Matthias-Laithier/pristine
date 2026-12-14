import os
import posixpath
import re
import tomllib
from contextlib import suppress

PYPROJECT, GIT_ENTRY = "pyproject.toml", ".git"
DEV_GROUP_NAMES = frozenset({"dev", "test", "tests", "lint", "docs", "typing", "check", "qa"})
REQ_NAME_RE = re.compile(r"^\s*([A-Za-z0-9][A-Za-z0-9._-]*)")
IMPORT_ALIASES: dict[str, frozenset[str]] = {
    "pil": frozenset({"pillow"}),
    "yaml": frozenset({"pyyaml"}),
    "cv2": frozenset({"opencv_python", "opencv_python_headless", "opencv_contrib_python"}),
    "bs4": frozenset({"beautifulsoup4"}),
    "sklearn": frozenset({"scikit_learn"}),
    "dotenv": frozenset({"python_dotenv"}),
    "jwt": frozenset({"pyjwt"}),
    "jose": frozenset({"python_jose"}),
    "dateutil": frozenset({"python_dateutil"}),
    "crypto": frozenset({"pycryptodome", "pycryptodomex"}),
    "git": frozenset({"gitpython"}),
    "magic": frozenset({"python_magic"}),
    "multipart": frozenset({"python_multipart"}),
    "psycopg2": frozenset({"psycopg2", "psycopg2_binary"}),
    "serial": frozenset({"pyserial"}),
    "attr": frozenset({"attrs"}),
    "openssl": frozenset({"pyopenssl"}),
    "grpc": frozenset({"grpcio"}),
    "pydantic_settings": frozenset({"pydantic_settings"}),
    "tree_sitter": frozenset({"tree_sitter"}),
    "pkg_resources": frozenset({"setuptools"}),
    "skimage": frozenset({"scikit_image"}),
    "fitz": frozenset({"pymupdf"}),
    "docx": frozenset({"python_docx"}),
    "pptx": frozenset({"python_pptx"}),
}
TRANSITIVES: dict[str, frozenset[str]] = {
    "fastapi": frozenset({"starlette", "pydantic", "anyio", "uvicorn"}),
    "pydantic": frozenset({"pydantic_core", "annotated_types"}),
    "httpx": frozenset({"anyio", "httpcore", "h11", "certifi", "idna", "sniffio"}),
    "requests": frozenset({"urllib3", "certifi", "charset_normalizer", "idna"}),
    "boto3": frozenset({"botocore", "s3transfer", "jmespath"}),
    "flask": frozenset({"werkzeug", "jinja2", "markupsafe", "itsdangerous", "click", "blinker"}),
    "typer": frozenset({"click"}),
    "sqlalchemy": frozenset({"greenlet"}),
    "pytest": frozenset({"pluggy", "_pytest", "iniconfig", "packaging"}),
    "langchain": frozenset({"langchain_core"}),
    "aiohttp": frozenset({"multidict", "yarl", "attrs", "frozenlist", "aiosignal"}),
    "mistralai": frozenset({"pydantic", "httpx"}),
    "mistralai_agents": frozenset({"pydantic", "httpx"}),
    "mistralai_workflows": frozenset({"pydantic", "httpx", "temporalio"}),
    "pyjwt": frozenset({"cryptography"}),
}

type PyDeps = tuple[frozenset[str], frozenset[str], frozenset[str]]


def norm_pkg(name: str) -> str:
    return re.sub(r"[-_.]+", "_", name.strip().lower())


def _parse_req_names(items: object) -> set[str]:
    if not isinstance(items, list):
        return set()
    return {norm_pkg(m.group(1)) for raw in items if isinstance(raw, str) and (m := REQ_NAME_RE.match(raw))}


def dir_module_names(base: str) -> set[str]:
    entries: list[str] = []
    with suppress(OSError):
        entries = os.listdir(base)
    names: set[str] = set()
    for entry in entries:
        if entry.startswith("."):
            continue
        if entry.endswith(".py"):
            names.add(norm_pkg(entry[:-3]))
        elif os.path.isdir(posixpath.join(base, entry)):
            names.add(norm_pkg(entry))
    return names


def _local_modules(root: str) -> frozenset[str]:
    return frozenset(dir_module_names(root) | dir_module_names(posixpath.join(root, "src")))


def _add_poetry_deps(data: dict[str, object], runtime: set[str], dev: set[str]) -> None:
    raw_tool = data.get("tool")
    raw_poetry = raw_tool.get("poetry") if isinstance(raw_tool, dict) else None
    if not isinstance(raw_poetry, dict):
        return
    if isinstance(p_deps := raw_poetry.get("dependencies"), dict):
        runtime.update(norm_pkg(k) for k in p_deps if isinstance(k, str) and k.lower() != "python")
    if isinstance(p_dev := raw_poetry.get("dev-dependencies"), dict):
        dev.update(norm_pkg(k) for k in p_dev if isinstance(k, str))


def _load_pyproject_deps(path: str) -> PyDeps | None:
    try:
        with open(path, "rb") as handle:
            data = tomllib.load(handle)
    except (OSError, tomllib.TOMLDecodeError):  # fmt: skip
        return None
    raw_project = data.get("project")
    project = dict[object, object](raw_project) if isinstance(raw_project, dict) else {}
    runtime = _parse_req_names(project.get("dependencies"))
    dev: set[str] = set()
    if isinstance(proj_name := project.get("name"), str) and proj_name:
        runtime.add(norm_pkg(proj_name))
    if isinstance(opt := project.get("optional-dependencies"), dict):
        for group, reqs in opt.items():
            target = dev if isinstance(group, str) and group.lower() in DEV_GROUP_NAMES else runtime
            target.update(_parse_req_names(reqs))
    if isinstance(dep_groups := data.get("dependency-groups"), dict):
        for group, reqs in dep_groups.items():
            target = dev if isinstance(group, str) and group.lower() in DEV_GROUP_NAMES else runtime
            target.update(_parse_req_names(reqs))
    _add_poetry_deps(data, runtime, dev)
    if not runtime and not dev:
        return None
    for dep in list(runtime):
        runtime.update(TRANSITIVES.get(dep, ()))
    return frozenset(runtime), frozenset(dev - runtime), _local_modules(posixpath.dirname(path))


class PyprojectCache:
    def __init__(self) -> None:
        self._by_dir: dict[str, PyDeps | None] = {}
        self._nearby: dict[str, frozenset[str]] = {}

    def nearby_locals(self, abs_dir: str) -> frozenset[str]:
        if (cached := self._nearby.get(abs_dir)) is not None:
            return cached
        parent = posixpath.dirname(abs_dir)
        names = frozenset(dir_module_names(abs_dir) | (dir_module_names(parent) if parent != abs_dir else set[str]()))
        self._nearby[abs_dir] = names
        return names

    def find(self, directory: str) -> PyDeps | None:
        trail, cur = list[str](), directory
        result: PyDeps | None = None
        while cur not in self._by_dir:
            trail.append(cur)
            manifest = posixpath.join(cur, PYPROJECT)
            if os.path.isfile(manifest) and (loaded := _load_pyproject_deps(manifest)) is not None:
                result = loaded
                break
            if (parent := posixpath.dirname(cur)) == cur or os.path.exists(posixpath.join(cur, GIT_ENTRY)):
                break
            cur = parent
        else:
            result = self._by_dir[cur]
        for node in trail:
            self._by_dir[node] = result
        return result


def matches_declared(mod: str, declared: frozenset[str]) -> bool:
    if mod in declared:
        return True
    if (aliases := IMPORT_ALIASES.get(mod)) is not None and not aliases.isdisjoint(declared):
        return True
    return any(d.startswith(f"{mod}_") for d in declared)
