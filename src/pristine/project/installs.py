from collections.abc import Callable, Mapping
from dataclasses import dataclass

from pristine.project.commands.shell import positionals, program_calls, with_package_scripts
from pristine.project.repository.loading import Project
from pristine.project.repository.makefile import Makefile
from pristine.project.repository.makefile_syntax import Rule
from pristine.project.repository.tools import Ecosystem
from pristine.reports.findings import Finding, Severity

CHECK_ID = "PROJ-4"
NPM_LOCKFILES = ("package-lock.json", "npm-shrinkwrap.json")
UV_FROZEN_VARIABLES = ("UV_FROZEN", "UV_LOCKED")
GLOBAL_OPTIONS = frozenset({"-g", "--global"})
NPM_LOCK_BYPASS_OPTIONS = GLOBAL_OPTIONS | frozenset({"--no-save", "--no-package-lock"})

type Applies = Callable[[Project, list[str]], bool]


@dataclass(frozen=True)
class Installer:
    program: str
    unfrozen_form: str
    commands: frozenset[str]
    frozen_options: frozenset[str]
    frozen_form: str
    applies: Applies


def uv_applies(project: Project, _: list[str]) -> bool:
    return project.makefile is None or not any(name in project.makefile.variables for name in UV_FROZEN_VARIABLES)


def npm_applies(project: Project, arguments: list[str]) -> bool:
    return (
        bool(project.files_named(NPM_LOCKFILES))
        and len(positionals(arguments)) == 1
        and NPM_LOCK_BYPASS_OPTIONS.isdisjoint(arguments)
    )


def project_install(_: Project, arguments: list[str]) -> bool:
    return len(positionals(arguments)) <= 1 and GLOBAL_OPTIONS.isdisjoint(arguments)


INSTALLERS = {
    installer.program: installer
    for installer in (
        Installer(
            "uv",
            "uv sync",
            frozenset({"sync"}),
            frozenset({"--locked", "--frozen"}),
            "uv sync --locked",
            uv_applies,
        ),
        Installer("npm", "npm install", frozenset({"install", "i"}), frozenset(), "npm ci", npm_applies),
        Installer(
            "pnpm",
            "pnpm install",
            frozenset({"install", "i"}),
            frozenset({"--frozen-lockfile"}),
            "pnpm install --frozen-lockfile",
            project_install,
        ),
        Installer(
            "yarn",
            "yarn install",
            frozenset({"install", ""}),
            frozenset({"--immutable", "--frozen-lockfile"}),
            "yarn install --immutable",
            project_install,
        ),
    )
}
INSTALLER_NAMES = frozenset(INSTALLERS)


def unfrozen_install(project: Project, command: str) -> Installer | None:
    for program, arguments in program_calls(command, INSTALLER_NAMES):
        installer = INSTALLERS[program]
        subcommand = next((arg for arg in arguments if not arg.startswith("-")), None if arguments else "")
        frozen = any(argument.partition("=")[0] in installer.frozen_options for argument in arguments)
        if subcommand in installer.commands and not frozen and installer.applies(project, arguments):
            return installer
    return None


def rule_findings(project: Project, makefile: Makefile, rule: Rule, scripts: Mapping[str, str]) -> list[Finding]:
    commands = with_package_scripts((makefile.expand(line) for line in rule.recipe), scripts)
    installers = dict.fromkeys(found for command in commands if (found := unfrozen_install(project, command)))
    if not installers:
        return []
    path = project.shown(rule.path)
    return [
        Finding(
            path,
            rule.line,
            CHECK_ID,
            Severity.ERROR,
            f"'{inst.unfrozen_form}' can rewrite the lockfile; install in frozen mode with '{inst.frozen_form}'",
        )
        for inst in installers
    ]


def unfrozen_installs(project: Project) -> list[Finding]:
    makefile = project.makefile
    if makefile is None:
        return []
    javascript = project.root_manifest(Ecosystem.JAVASCRIPT)
    scripts = javascript.scripts if javascript else {}
    rules = {id(rule): rule for rule in makefile.rules.values()}.values()
    return [finding for rule in rules for finding in rule_findings(project, makefile, rule, scripts)]


CHECKS = (unfrozen_installs,)
