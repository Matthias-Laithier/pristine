use super::{ArgsTest, Ecosystem, Role, Tool};

const PY: Ecosystem = Ecosystem::Python;
const JS: Ecosystem = Ecosystem::JavaScript;
const RS: Ecosystem = Ecosystem::Rust;
macro_rules! tool {
    ($name:literal, $ecosystem:expr, $checks:ident, $files:expr) => {
        entry($name, $ecosystem, $checks, $files, &[$name], &[$name])
    };
    ($name:literal, $ecosystem:expr, $checks:ident, $files:expr, $packages:expr) => {
        entry($name, $ecosystem, $checks, $files, $packages, &[])
    };
    ($name:literal, $ecosystem:expr, $checks:ident, $files:expr, $packages:expr, $keys:expr) => {
        entry($name, $ecosystem, $checks, $files, $packages, $keys)
    };
}
const RUFF_FORMATTER: ArgsTest = ArgsTest::AllOf(&[ArgsTest::Subcommand(&["format"]), ArgsTest::Option(&["--check"])]);
const BIOME_FORMATTER: ArgsTest = ArgsTest::AnyOf(&[
    ArgsTest::Subcommand(&["check", "ci"]),
    ArgsTest::AllOf(&[
        ArgsTest::Subcommand(&["format"]),
        ArgsTest::Without(&["--write", "--fix"]),
    ]),
]);
const RUFF_CHECKS: &[(Role, ArgsTest)] = &[
    (Role::Formatter, RUFF_FORMATTER),
    (Role::Linter, ArgsTest::Subcommand(&["check"])),
];
const BLACK_CHECKS: &[(Role, ArgsTest)] = &[(Role::Formatter, ArgsTest::Option(&["--check"]))];
const FLAKE8_CHECKS: &[(Role, ArgsTest)] = &[(Role::Linter, ArgsTest::Any)];
const PYLINT_CHECKS: &[(Role, ArgsTest)] = &[(Role::Linter, ArgsTest::Any)];
const MYPY_CHECKS: &[(Role, ArgsTest)] = &[(Role::TypeChecker, ArgsTest::Any)];
const PYRIGHT_CHECKS: &[(Role, ArgsTest)] = &[(Role::TypeChecker, ArgsTest::Any)];
const TY_CHECKS: &[(Role, ArgsTest)] = &[(Role::TypeChecker, ArgsTest::Subcommand(&["check"]))];
const LINT_IMPORTS_CHECKS: &[(Role, ArgsTest)] = &[(Role::Architecture, ArgsTest::Any)];
const TACH_CHECKS: &[(Role, ArgsTest)] = &[(Role::Architecture, ArgsTest::Subcommand(&["check"]))];
const PRETTIER_CHECKS: &[(Role, ArgsTest)] = &[(
    Role::Formatter,
    ArgsTest::Option(&["--check", "-c", "--list-different", "-l"]),
)];
const BIOME_CHECKS: &[(Role, ArgsTest)] = &[
    (Role::Formatter, BIOME_FORMATTER),
    (Role::Linter, ArgsTest::Subcommand(&["lint", "check", "ci"])),
];
const DPRINT_CHECKS: &[(Role, ArgsTest)] = &[(Role::Formatter, ArgsTest::Subcommand(&["check"]))];
const OXFMT_CHECKS: &[(Role, ArgsTest)] = &[(Role::Formatter, ArgsTest::Option(&["--check"]))];
const ESLINT_CHECKS: &[(Role, ArgsTest)] = &[(Role::Linter, ArgsTest::Any)];
const TSC_CHECKS: &[(Role, ArgsTest)] = &[(Role::TypeChecker, ArgsTest::Any)];
const DEPCRUISE_CHECKS: &[(Role, ArgsTest)] = &[(Role::Architecture, ArgsTest::Any)];
const CARGO_CHECKS: &[(Role, ArgsTest)] = &[
    (
        Role::Formatter,
        ArgsTest::AllOf(&[ArgsTest::Subcommand(&["fmt"]), ArgsTest::Option(&["--check"])]),
    ),
    (Role::Linter, ArgsTest::Subcommand(&["clippy"])),
];
pub static TOOLS: &[Tool] = &[
    tool!("ruff", PY, RUFF_CHECKS, &["ruff.toml", ".ruff.toml"]),
    tool!("black", PY, BLACK_CHECKS, &[]),
    tool!("flake8", PY, FLAKE8_CHECKS, &[".flake8"]),
    tool!("pylint", PY, PYLINT_CHECKS, &[".pylintrc", "pylintrc"]),
    tool!("mypy", PY, MYPY_CHECKS, &["mypy.ini", ".mypy.ini"]),
    tool!("pyright", PY, PYRIGHT_CHECKS, &["pyrightconfig.json"]),
    tool!("basedpyright", PY, PYRIGHT_CHECKS, &["pyrightconfig.json"]),
    tool!("ty", PY, TY_CHECKS, &["ty.toml"]),
    tool!("pyrefly", PY, TY_CHECKS, &["pyrefly.toml"]),
    tool!(
        "lint-imports",
        PY,
        LINT_IMPORTS_CHECKS,
        &[".importlinter"],
        &["import-linter"],
        &["importlinter"]
    ),
    tool!("tach", PY, TACH_CHECKS, &["tach.toml"]),
    tool!("prettier", JS, PRETTIER_CHECKS, &[".prettierrc*", "prettier.config.*"]),
    tool!(
        "biome",
        JS,
        BIOME_CHECKS,
        &["biome.json", "biome.jsonc"],
        &["@biomejs/biome"]
    ),
    tool!(
        "dprint",
        JS,
        DPRINT_CHECKS,
        &["dprint.json*", ".dprint.json*"],
        &["dprint"]
    ),
    tool!("oxfmt", JS, OXFMT_CHECKS, &[".oxfmtrc*", "oxfmt.config.*"], &["oxfmt"]),
    tool!(
        "eslint",
        JS,
        ESLINT_CHECKS,
        &["eslint.config.*", ".eslintrc*"],
        &["eslint"],
        &["eslintConfig"]
    ),
    tool!(
        "oxlint",
        JS,
        ESLINT_CHECKS,
        &[".oxlintrc*", "oxlint.config.*"],
        &["oxlint"]
    ),
    tool!("tsc", JS, TSC_CHECKS, &[], &["typescript"]),
    tool!("vue-tsc", JS, TSC_CHECKS, &[], &["vue-tsc"]),
    tool!(
        "depcruise",
        JS,
        DEPCRUISE_CHECKS,
        &[".dependency-cruiser.*"],
        &["dependency-cruiser"]
    ),
    tool!("tsgo", JS, TSC_CHECKS, &[], &["@typescript/native-preview"]),
    tool!(
        "cargo",
        RS,
        CARGO_CHECKS,
        &["rustfmt.toml", ".rustfmt.toml", "clippy.toml", ".clippy.toml"],
        &[],
        &["lints"]
    ),
];
const fn entry(
    name: &'static str,
    ecosystem: Ecosystem,
    checks: &'static [(Role, ArgsTest)],
    files: &'static [&'static str],
    packages: &'static [&'static str],
    keys: &'static [&'static str],
) -> Tool {
    Tool {
        name,
        ecosystem,
        checks,
        config_files: files,
        packages,
        settings_keys: keys,
    }
}
