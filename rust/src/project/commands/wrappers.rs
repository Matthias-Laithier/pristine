//! Program wrappers (`npx`, `uv`, `uvx`, `poetry`) recognised in recipes.

const NPX_FLAGS: &[&str] = &[
    "-c",
    "--call",
    "-w",
    "--workspace",
    "--workspaces",
    "--include-workspace-root",
    "--strict-allow-scripts",
    "--dangerously-allow-all-scripts",
];

const UV_OPTIONS: &[&str] = &[
    "-C",
    "--config-setting",
    "-P",
    "--upgrade-package",
    "-i",
    "--index-url",
    "-p",
    "--python",
    "-w",
    "--with",
    "--extra",
    "--upgrade-group",
    "--no-group",
    "--only-group",
    "--group",
    "--no-editable-package",
    "--env-file",
    "--with-editable",
    "--with-requirements",
    "--package",
    "--python-platform",
    "--index",
    "--default-index",
    "--extra-index-url",
    "-f",
    "--find-links",
    "--index-strategy",
    "--keyring-provider",
    "--resolution",
    "--prerelease",
    "--prerelease-package",
    "--fork-strategy",
    "--exclude-newer",
    "--exclude-newer-package",
    "--no-sources-package",
    "--link-mode",
    "--config-settings-package",
    "--no-build-isolation-package",
    "--no-build-package",
    "--no-binary-package",
    "--cache-dir",
    "--refresh-package",
    "--color",
    "--allow-insecure-host",
    "--directory",
    "--project",
    "--config-file",
];

const UV_FLAGS: &[&str] = &[
    "-m",
    "--module",
    "-s",
    "--script",
    "--gui-script",
    "-U",
    "--upgrade",
    "--all-extras",
    "--all-groups",
    "--all-packages",
    "--no-default-groups",
    "--no-dev",
    "--only-dev",
    "--no-editable",
    "--exact",
    "--isolated",
    "--active",
    "--no-sync",
    "--locked",
    "--frozen",
    "--no-project",
    "--no-index",
    "--no-sources",
    "--no-build-isolation",
    "--no-build",
    "--no-binary",
    "--compile-bytecode",
    "-n",
    "--no-cache",
    "--refresh",
    "--managed-python",
    "--no-managed-python",
    "--no-python-downloads",
    "--system-certs",
    "--offline",
    "--no-progress",
    "--no-config",
    "-q",
    "--quiet",
    "-v",
    "--verbose",
    "-h",
    "--help",
];

struct Wrapper {
    options: &'static [&'static str],
    extra_options: &'static [&'static str],
    flags: &'static [&'static str],
    consumes_run: bool,
}

const WRAPPERS: &[(&str, Wrapper)] = &[
    (
        "npx",
        Wrapper {
            options: &["-p", "--package"],
            extra_options: &[],
            flags: NPX_FLAGS,
            consumes_run: false,
        },
    ),
    (
        "uv",
        Wrapper {
            options: UV_OPTIONS,
            extra_options: &[],
            flags: UV_FLAGS,
            consumes_run: true,
        },
    ),
    (
        "uvx",
        Wrapper {
            options: UV_OPTIONS,
            extra_options: &["--from"],
            flags: UV_FLAGS,
            consumes_run: false,
        },
    ),
    (
        "poetry",
        Wrapper {
            options: &["-P", "--project", "-C", "--directory"],
            extra_options: &[],
            flags: &["--no-plugins", "--no-cache"],
            consumes_run: true,
        },
    ),
];

fn specification(wrapper: &str) -> Option<&'static Wrapper> {
    WRAPPERS
        .iter()
        .find(|(name, _)| *name == wrapper)
        .map(|(_, specification)| specification)
}

/// True when `wrapper` is a known wrapper program.
pub fn is_wrapper(wrapper: &str) -> bool {
    specification(wrapper).is_some()
}

fn is_option(specification: &Wrapper, name: &str) -> bool {
    specification.options.contains(&name) || specification.extra_options.contains(&name)
}

fn option_step(specification: &Wrapper, argument: &str) -> Option<usize> {
    let (name, separator, _) = split_equals(argument);
    if !separator.is_empty() {
        return if is_option(specification, name) { Some(1) } else { None };
    }
    if specification.flags.contains(&name) || (name == "run" && specification.consumes_run) {
        return Some(1);
    }
    if is_option(specification, name) {
        return Some(2);
    }
    if argument.starts_with('-') { None } else { Some(0) }
}

fn split_equals(argument: &str) -> (&str, &str, &str) {
    match argument.split_once('=') {
        Some((name, value)) => (name, "=", value),
        None => (argument, "", ""),
    }
}

/// Child command and arguments invoked through a wrapper.
pub fn wrapper_child(wrapper: &str, arguments: &[String]) -> Option<Vec<String>> {
    let specification = specification(wrapper)?;
    let mut index = 0;
    while index < arguments.len() {
        match option_step(specification, &arguments[index]) {
            Some(0) => return Some(arguments[index..].to_vec()),
            Some(count) if index + count <= arguments.len() => index += count,
            Some(_) => return None,
            None => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn wrappers_skip_flags_and_option_values() {
        assert_eq!(
            wrapper_child("uv", &args(&["run", "--project", "app", "mypy", "."])),
            Some(args(&["mypy", "."]))
        );
        assert_eq!(
            wrapper_child("npx", &args(&["--package", "typescript", "tsc", "--noEmit"])),
            Some(args(&["tsc", "--noEmit"]))
        );
        assert_eq!(
            wrapper_child("uvx", &args(&["--from", "pristine-cli", "pristine", "check", "."])),
            Some(args(&["pristine", "check", "."]))
        );
        assert_eq!(wrapper_child("poetry", &args(&["--version"])), None);
    }
}
