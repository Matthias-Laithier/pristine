from dataclasses import dataclass

_NPX_FLAGS = {"-c", "--call", "-w", "--workspace", "--workspaces", "--include-workspace-root"} | {
    "--strict-allow-scripts",
    "--dangerously-allow-all-scripts",
}
_UV_OPTIONS = (
    {"-C", "--config-setting", "-P", "--upgrade-package", "-i", "--index-url", "-p", "--python", "-w", "--with"}
    | {"--extra", "--upgrade-group", "--no-group", "--only-group", "--group", "--no-editable-package", "--env-file"}
    | {"--with-editable", "--with-requirements", "--package", "--python-platform", "--index", "--default-index"}
    | {"--extra-index-url", "-f", "--find-links", "--index-strategy", "--keyring-provider", "--resolution"}
    | {"--prerelease", "--prerelease-package", "--fork-strategy", "--exclude-newer", "--exclude-newer-package"}
    | {"--no-sources-package", "--link-mode", "--config-settings-package", "--no-build-isolation-package"}
    | {"--no-build-package", "--no-binary-package", "--cache-dir", "--refresh-package", "--color"}
    | {"--allow-insecure-host", "--directory", "--project", "--config-file"}
)
_UV_FLAGS = (
    {"-m", "--module", "-s", "--script", "--gui-script", "-U", "--upgrade", "--all-extras", "--all-groups"}
    | {"--all-packages", "--no-default-groups", "--no-dev", "--only-dev", "--no-editable", "--exact", "--isolated"}
    | {"--active", "--no-sync", "--locked", "--frozen", "--no-project", "--no-index", "--no-sources"}
    | {"--no-build-isolation", "--no-build", "--no-binary", "--compile-bytecode", "-n", "--no-cache", "--refresh"}
    | {"--managed-python", "--no-managed-python", "--no-python-downloads", "--system-certs", "--offline"}
    | {"--no-progress", "--no-config", "-q", "--quiet", "-v", "--verbose", "-h", "--help"}
)


@dataclass(frozen=True)
class Wrapper:
    options: frozenset[str]
    flags: frozenset[str]
    consumes_run: bool = False


WRAPPERS = {
    "npx": Wrapper(options=frozenset({"-p", "--package"}), flags=frozenset(_NPX_FLAGS)),
    "uv": Wrapper(options=frozenset(_UV_OPTIONS), flags=frozenset(_UV_FLAGS), consumes_run=True),
    "uvx": Wrapper(options=frozenset(_UV_OPTIONS | {"--from"}), flags=frozenset(_UV_FLAGS)),
    "poetry": Wrapper(
        options=frozenset({"-P", "--project", "-C", "--directory"}),
        flags=frozenset({"--no-plugins", "--no-cache"}),
        consumes_run=True,
    ),
}


def _option_step(specification: Wrapper, argument: str) -> int | None:
    name, has_value, _ = argument.partition("=")
    if has_value:
        return 1 if name in specification.options else None
    if name in specification.flags or (name == "run" and specification.consumes_run):
        return 1
    if name in specification.options:
        return 2
    return None if argument.startswith("-") else 0


def wrapper_child(wrapper: str, arguments: tuple[str, ...]) -> tuple[str, ...] | None:
    specification = WRAPPERS[wrapper]
    index = 0
    while index < len(arguments):
        count = _option_step(specification, arguments[index])
        if count == 0:
            return arguments[index:]
        if count is None or index + count > len(arguments):
            return None
        index += count
    return None
