import posixpath
from pathlib import PurePath

from pristine.project.repository.loading import Project
from pristine.project.strictness.strictness import UnverifiedConfigError

PYTHON_SUFFIXES = (".py", ".pyi")
UNIVERSAL_PATTERNS = frozenset({"*", "**", "**/*.py", "*.py"})
SOURCE_OVERRIDES = frozenset({"-c", "--command", "-m", "--module", "-p", "--package", "--stdin-filename"})
VALUE_OPTIONS = frozenset(
    {"--select", "--extend-select", "--ignore", "--extend-ignore", "--output-format", "--output-file", "-o"}
    | {"--target-version", "--cache-dir", "--color", "--fixable", "--unfixable", "--extend-fixable"}
    | {"--disable-error-code", "--enable-error-code", "--python-version", "--platform", "--python-executable"}
    | {"--follow-imports", "--junit-xml", "--html-report", "--txt-report", "--linecount-report"}
)
SAFE_FLAGS = frozenset(
    {"--strict", "--isolated", "--no-cache", "-n", "--quiet", "-q", "--verbose", "-v", "--silent", "-s"}
    | {"--preview", "--no-preview", "--no-fix", "--ignore-noqa", "--no-respect-gitignore", "--respect-gitignore"}
    | {"--force-exclude", "--no-force-exclude", "--no-incremental", "--show-error-codes", "--pretty", "--no-pretty"}
    | {"--show-column-numbers", "--show-error-context", "--show-traceback", "--disallow-untyped-defs"}
    | {"--allow-untyped-defs", "--warn-unused-ignores", "--non-interactive"}
)


def option_values(arguments: list[str], name: str) -> list[str]:
    values: list[str] = []
    prefix = f"{name}="
    for index, argument in enumerate(arguments):
        if argument.startswith(prefix):
            values.append(argument.partition("=")[2])
            continue
        if argument != name:
            continue
        following = arguments[index + 1 : index + 2]
        if not following or following[0].startswith("--"):
            raise UnverifiedConfigError("Makefile", f"{name} has no statically readable value")
        values.append(following[0])
    return values


def codes(value: object) -> list[str]:
    if isinstance(value, str):
        return [code.strip() for code in value.split(",")]
    return [code for code in value if isinstance(code, str)] if isinstance(value, list) else []


def has_option(arguments: list[str], names: frozenset[str]) -> bool:
    return any(argument.partition("=")[0] in names for argument in arguments)


def code_overrides(arguments: list[str], names: tuple[str, ...]) -> dict[str, object]:
    return {name: codes(",".join(values)) for name in names if (values := option_values(arguments, f"--{name}"))}


def target_paths(arguments: list[str]) -> list[str]:
    targets: list[str] = []
    skip_value = False
    for argument in arguments:
        if skip_value:
            skip_value = False
            continue
        if not argument.startswith("-"):
            targets.append(argument)
            continue
        option, separator, _ = argument.partition("=")
        if option not in VALUE_OPTIONS and option not in SAFE_FLAGS:
            raise UnverifiedConfigError("Makefile", f"annotation source scope for {option} needs review")
        skip_value = option in VALUE_OPTIONS and not separator
    if skip_value:
        raise UnverifiedConfigError("Makefile", "annotation command ends with an option missing its value")
    return targets


def normalize_target(target: str, absolute_root: str) -> str:
    if target == absolute_root:
        return "."
    prefix = absolute_root + "/"
    return posixpath.normpath(target.removeprefix(prefix) if target.startswith(prefix) else target)


def _expand_gitignore_pattern(pattern: str) -> tuple[str, ...]:
    without_trailing = pattern.rstrip("/")
    cleaned = without_trailing.lstrip("/")
    if not cleaned:
        return ()
    return (cleaned,) if "/" in without_trailing else (cleaned, f"**/{cleaned}")


def excluded_python_sources(sources: list[str], patterns: list[str]) -> bool:
    globs = tuple(
        item for pattern in patterns for base in _expand_gitignore_pattern(pattern) for item in (base, f"{base}/**")
    )
    if not globs:
        return False
    return any(any(PurePath(source).full_match(glob) for glob in globs) for source in sources)


def verify_source_scope(project: Project, arguments: list[str], *, ruff: bool) -> None:
    if "-" in arguments or has_option(arguments, SOURCE_OVERRIDES):
        raise UnverifiedConfigError(
            "Makefile", "annotation command checks stdin, inline code, or a module rather than repository paths"
        )
    sources = [path for path in project.files if path.endswith(PYTHON_SUFFIXES)]
    if not sources:
        return
    targets = target_paths(arguments[1:] if ruff else arguments)
    if ruff and not targets:
        return
    absolute_root = str(project.root)
    normalized = [normalize_target(target, absolute_root) for target in targets]
    if "." in normalized:
        return
    exact, prefixes = frozenset(normalized), tuple(target.rstrip("/") + "/" for target in normalized)
    if missing := [path for path in sources if path not in exact and not path.startswith(prefixes)]:
        raise UnverifiedConfigError(
            "Makefile", "annotation command does not cover discovered Python source: " + ", ".join(missing)
        )
