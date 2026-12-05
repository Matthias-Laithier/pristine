from collections.abc import Callable, Mapping
from dataclasses import dataclass, field
from enum import StrEnum

type ArgumentsTest = Callable[[list[str]], bool]


class Ecosystem(StrEnum):
    PYTHON = "Python"
    JAVASCRIPT = "JavaScript/TypeScript"


class Role(StrEnum):
    FORMATTER = "formatter"
    LINTER = "linter"
    TYPE_CHECKER = "type checker"
    ARCHITECTURE = "architecture contract checker"


@dataclass(frozen=True)
class Tool:
    name: str
    ecosystem: Ecosystem
    checks: Mapping[Role, ArgumentsTest]
    config_files: tuple[str, ...] = ()
    packages: frozenset[str] = field(default_factory=frozenset)
    settings_keys: frozenset[str] = field(default_factory=frozenset)


def any_arguments(_: list[str]) -> bool:
    return True


def subcommand(*names: str) -> ArgumentsTest:
    allowed = frozenset(names)
    return lambda args: next((arg for arg in args if not arg.startswith("-")), None) in allowed


def option(*names: str) -> ArgumentsTest:
    allowed = frozenset(names)
    return lambda args: not allowed.isdisjoint(args)


def without(*names: str) -> ArgumentsTest:
    has = option(*names)
    return lambda args: not has(args)


def all_of(*tests: ArgumentsTest) -> ArgumentsTest:
    return lambda args: all(test(args) for test in tests)


def any_of(*tests: ArgumentsTest) -> ArgumentsTest:
    return lambda args: any(test(args) for test in tests)


def _py(name: str, checks: Mapping[Role, ArgumentsTest], *cfg: str, pkg: str = "", key: str = "") -> Tool:
    return Tool(name, Ecosystem.PYTHON, checks, cfg, frozenset({pkg or name}), frozenset({key or name}))


def _js(name: str, checks: Mapping[Role, ArgumentsTest], *cfg: str, pkg: str = "", key: str = "") -> Tool:
    return Tool(
        name, Ecosystem.JAVASCRIPT, checks, cfg, frozenset({pkg or name}), frozenset({key}) if key else frozenset()
    )


TOOLS = (
    _py(
        "ruff",
        {Role.FORMATTER: all_of(subcommand("format"), option("--check")), Role.LINTER: subcommand("check")},
        "ruff.toml",
        ".ruff.toml",
    ),
    _py("black", {Role.FORMATTER: option("--check")}),
    _py("flake8", {Role.LINTER: any_arguments}, ".flake8"),
    _py("pylint", {Role.LINTER: any_arguments}, ".pylintrc", "pylintrc"),
    _py("mypy", {Role.TYPE_CHECKER: any_arguments}, "mypy.ini", ".mypy.ini"),
    _py("pyright", {Role.TYPE_CHECKER: any_arguments}, "pyrightconfig.json"),
    _py("basedpyright", {Role.TYPE_CHECKER: any_arguments}, "pyrightconfig.json"),
    _py("ty", {Role.TYPE_CHECKER: subcommand("check")}, "ty.toml"),
    _py("pyrefly", {Role.TYPE_CHECKER: subcommand("check")}, "pyrefly.toml"),
    _py("lint-imports", {Role.ARCHITECTURE: any_arguments}, ".importlinter", pkg="import-linter", key="importlinter"),
    _py("tach", {Role.ARCHITECTURE: subcommand("check")}, "tach.toml"),
    _js(
        "prettier",
        {Role.FORMATTER: option("--check", "-c", "--list-different", "-l")},
        ".prettierrc*",
        "prettier.config.*",
        key="prettier",
    ),
    _js(
        "biome",
        {
            Role.FORMATTER: any_of(
                subcommand("check", "ci"), all_of(subcommand("format"), without("--write", "--fix"))
            ),
            Role.LINTER: subcommand("lint", "check", "ci"),
        },
        "biome.json",
        "biome.jsonc",
        pkg="@biomejs/biome",
    ),
    _js("dprint", {Role.FORMATTER: subcommand("check")}, "dprint.json*", ".dprint.json*"),
    _js("oxfmt", {Role.FORMATTER: option("--check")}, ".oxfmtrc*", "oxfmt.config.*"),
    _js("eslint", {Role.LINTER: any_arguments}, "eslint.config.*", ".eslintrc*", key="eslintConfig"),
    _js("oxlint", {Role.LINTER: any_arguments}, ".oxlintrc*", "oxlint.config.*"),
    _js("tsc", {Role.TYPE_CHECKER: any_arguments}, pkg="typescript"),
    _js("vue-tsc", {Role.TYPE_CHECKER: any_arguments}),
    _js("depcruise", {Role.ARCHITECTURE: any_arguments}, ".dependency-cruiser.*", pkg="dependency-cruiser"),
    _js("tsgo", {Role.TYPE_CHECKER: any_arguments}, pkg="@typescript/native-preview"),
)
TOOLS_BY_NAME = {tool.name: tool for tool in TOOLS}
