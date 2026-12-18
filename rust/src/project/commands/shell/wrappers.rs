const NPX_FLAGS: &str = "-c --call -w --workspace --workspaces --include-workspace-root --strict-allow-scripts --dangerously-allow-all-scripts";
const NPX_OPTIONS: &str = "-p --package";
const UV_OPTIONS: &str = concat!(
    "-C --config-setting -P --upgrade-package -i --index-url -p --python -w --with --extra ",
    "--upgrade-group --no-group --only-group --group --no-editable-package --env-file ",
    "--with-editable --with-requirements --package --python-platform --index --default-index ",
    "--extra-index-url -f --find-links --index-strategy --keyring-provider --resolution ",
    "--prerelease --prerelease-package --fork-strategy --exclude-newer --exclude-newer-package ",
    "--no-sources-package --link-mode --config-settings-package --no-build-isolation-package ",
    "--no-build-package --no-binary-package --cache-dir --refresh-package --color ",
    "--allow-insecure-host --directory --project --config-file"
);
const UV_FLAGS: &str = concat!(
    "-m --module -s --script --gui-script -U --upgrade --all-extras --all-groups --all-packages ",
    "--no-default-groups --no-dev --only-dev --no-editable --exact --isolated --active --no-sync ",
    "--locked --frozen --no-project --no-index --no-sources --no-build-isolation --no-build ",
    "--no-binary --compile-bytecode -n --no-cache --refresh --managed-python --no-managed-python ",
    "--no-python-downloads --system-certs --offline --no-progress --no-config -q --quiet -v ",
    "--verbose -h --help"
);
const UVX_EXTRA_OPTIONS: &str = "--from";
const POETRY_OPTIONS: &str = "-P --project -C --directory";
const POETRY_FLAGS: &str = "--no-plugins --no-cache";
const WRAPPERS: &[(&str, Wrapper)] = &[
    ("npx", Wrapper::new(NPX_OPTIONS, "", NPX_FLAGS, false)),
    ("uv", Wrapper::new(UV_OPTIONS, "", UV_FLAGS, true)),
    ("uvx", Wrapper::new(UV_OPTIONS, UVX_EXTRA_OPTIONS, UV_FLAGS, false)),
    ("poetry", Wrapper::new(POETRY_OPTIONS, "", POETRY_FLAGS, true)),
];
struct Wrapper {
    options: &'static str,
    extra_options: &'static str,
    flags: &'static str,
    consumes_run: bool,
}
impl Wrapper {
    const fn new(options: &'static str, extra_options: &'static str, flags: &'static str, consumes_run: bool) -> Self {
        Self {
            options,
            extra_options,
            flags,
            consumes_run,
        }
    }
}
fn has(options: &str, name: &str) -> bool {
    options.split_whitespace().any(|option| option == name)
}
pub fn is_wrapper(wrapper: &str) -> bool {
    specification(wrapper).is_some()
}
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
fn specification(wrapper: &str) -> Option<&'static Wrapper> {
    WRAPPERS
        .iter()
        .find(|(name, _)| *name == wrapper)
        .map(|(_, specification)| specification)
}
fn is_option(specification: &Wrapper, name: &str) -> bool {
    has(specification.options, name) || has(specification.extra_options, name)
}
fn option_step(specification: &Wrapper, argument: &str) -> Option<usize> {
    let (name, separator, _) = split_equals(argument);
    if !separator.is_empty() {
        return is_option(specification, name).then_some(1);
    }
    if has(specification.flags, name) || (name == "run" && specification.consumes_run) {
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
