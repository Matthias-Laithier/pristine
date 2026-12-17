//! Supported tool ecosystems and the declarative tool table.

/// Project ecosystems recognised by the project checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Ecosystem {
    Python,
    JavaScript,
}

impl Ecosystem {
    pub const ALL: [Ecosystem; 2] = [Ecosystem::Python, Ecosystem::JavaScript];

    pub const fn as_str(self) -> &'static str {
        match self {
            Ecosystem::Python => "Python",
            Ecosystem::JavaScript => "JavaScript/TypeScript",
        }
    }

    pub const fn manifest_filename(self) -> &'static str {
        match self {
            Ecosystem::Python => "pyproject.toml",
            Ecosystem::JavaScript => "package.json",
        }
    }
}

/// Quality role a tool can play inside a verification gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    Formatter,
    Linter,
    TypeChecker,
    Architecture,
}

impl Role {
    pub const ALL: [Role; 4] = [Role::Formatter, Role::Linter, Role::TypeChecker, Role::Architecture];

    pub const fn as_str(self) -> &'static str {
        match self {
            Role::Formatter => "formatter",
            Role::Linter => "linter",
            Role::TypeChecker => "type checker",
            Role::Architecture => "architecture contract checker",
        }
    }
}

/// Predicate over command arguments, mirroring the Python argument tests.
#[derive(Debug, Clone, Copy)]
pub enum ArgsTest {
    Any,
    Subcommand(&'static [&'static str]),
    Option(&'static [&'static str]),
    Without(&'static [&'static str]),
    AllOf(&'static [ArgsTest]),
    AnyOf(&'static [ArgsTest]),
}

impl ArgsTest {
    pub fn test(&self, arguments: &[String]) -> bool {
        match self {
            ArgsTest::Any => true,
            ArgsTest::Subcommand(names) => first_positional(arguments).is_some_and(|value| names.contains(&value)),
            ArgsTest::Option(names) => arguments.iter().any(|argument| names.contains(&argument.as_str())),
            ArgsTest::Without(names) => !ArgsTest::Option(names).test(arguments),
            ArgsTest::AllOf(tests) => tests.iter().all(|test| test.test(arguments)),
            ArgsTest::AnyOf(tests) => tests.iter().any(|test| test.test(arguments)),
        }
    }
}

/// First non-option argument, matching the Python `subcommand` helper.
pub fn first_positional(arguments: &[String]) -> Option<&str> {
    arguments
        .iter()
        .map(String::as_str)
        .find(|argument| !argument.starts_with('-'))
}

#[derive(Debug, Clone, Copy)]
pub struct Tool {
    pub name: &'static str,
    pub ecosystem: Ecosystem,
    pub checks: &'static [(Role, ArgsTest)],
    pub config_files: &'static [&'static str],
    pub packages: &'static [&'static str],
    pub settings_keys: &'static [&'static str],
}

impl Tool {
    pub fn test(&self, role: Role, arguments: &[String]) -> bool {
        self.checks
            .iter()
            .any(|(checked, test)| *checked == role && test.test(arguments))
    }

    pub fn has_role(&self, role: Role) -> bool {
        self.checks.iter().any(|(checked, _)| *checked == role)
    }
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

/// Tools in declaration order; the order is part of finding message wording.
pub static TOOLS: &[Tool] = &[
    Tool {
        name: "ruff",
        ecosystem: Ecosystem::Python,
        checks: RUFF_CHECKS,
        config_files: &["ruff.toml", ".ruff.toml"],
        packages: &["ruff"],
        settings_keys: &["ruff"],
    },
    Tool {
        name: "black",
        ecosystem: Ecosystem::Python,
        checks: BLACK_CHECKS,
        config_files: &[],
        packages: &["black"],
        settings_keys: &["black"],
    },
    Tool {
        name: "flake8",
        ecosystem: Ecosystem::Python,
        checks: FLAKE8_CHECKS,
        config_files: &[".flake8"],
        packages: &["flake8"],
        settings_keys: &["flake8"],
    },
    Tool {
        name: "pylint",
        ecosystem: Ecosystem::Python,
        checks: PYLINT_CHECKS,
        config_files: &[".pylintrc", "pylintrc"],
        packages: &["pylint"],
        settings_keys: &["pylint"],
    },
    Tool {
        name: "mypy",
        ecosystem: Ecosystem::Python,
        checks: MYPY_CHECKS,
        config_files: &["mypy.ini", ".mypy.ini"],
        packages: &["mypy"],
        settings_keys: &["mypy"],
    },
    Tool {
        name: "pyright",
        ecosystem: Ecosystem::Python,
        checks: PYRIGHT_CHECKS,
        config_files: &["pyrightconfig.json"],
        packages: &["pyright"],
        settings_keys: &["pyright"],
    },
    Tool {
        name: "basedpyright",
        ecosystem: Ecosystem::Python,
        checks: PYRIGHT_CHECKS,
        config_files: &["pyrightconfig.json"],
        packages: &["basedpyright"],
        settings_keys: &["basedpyright"],
    },
    Tool {
        name: "ty",
        ecosystem: Ecosystem::Python,
        checks: TY_CHECKS,
        config_files: &["ty.toml"],
        packages: &["ty"],
        settings_keys: &["ty"],
    },
    Tool {
        name: "pyrefly",
        ecosystem: Ecosystem::Python,
        checks: TY_CHECKS,
        config_files: &["pyrefly.toml"],
        packages: &["pyrefly"],
        settings_keys: &["pyrefly"],
    },
    Tool {
        name: "lint-imports",
        ecosystem: Ecosystem::Python,
        checks: LINT_IMPORTS_CHECKS,
        config_files: &[".importlinter"],
        packages: &["import-linter"],
        settings_keys: &["importlinter"],
    },
    Tool {
        name: "tach",
        ecosystem: Ecosystem::Python,
        checks: TACH_CHECKS,
        config_files: &["tach.toml"],
        packages: &["tach"],
        settings_keys: &["tach"],
    },
    Tool {
        name: "prettier",
        ecosystem: Ecosystem::JavaScript,
        checks: PRETTIER_CHECKS,
        config_files: &[".prettierrc*", "prettier.config.*"],
        packages: &["prettier"],
        settings_keys: &["prettier"],
    },
    Tool {
        name: "biome",
        ecosystem: Ecosystem::JavaScript,
        checks: BIOME_CHECKS,
        config_files: &["biome.json", "biome.jsonc"],
        packages: &["@biomejs/biome"],
        settings_keys: &[],
    },
    Tool {
        name: "dprint",
        ecosystem: Ecosystem::JavaScript,
        checks: DPRINT_CHECKS,
        config_files: &["dprint.json*", ".dprint.json*"],
        packages: &["dprint"],
        settings_keys: &[],
    },
    Tool {
        name: "oxfmt",
        ecosystem: Ecosystem::JavaScript,
        checks: OXFMT_CHECKS,
        config_files: &[".oxfmtrc*", "oxfmt.config.*"],
        packages: &["oxfmt"],
        settings_keys: &[],
    },
    Tool {
        name: "eslint",
        ecosystem: Ecosystem::JavaScript,
        checks: ESLINT_CHECKS,
        config_files: &["eslint.config.*", ".eslintrc*"],
        packages: &["eslint"],
        settings_keys: &["eslintConfig"],
    },
    Tool {
        name: "oxlint",
        ecosystem: Ecosystem::JavaScript,
        checks: ESLINT_CHECKS,
        config_files: &[".oxlintrc*", "oxlint.config.*"],
        packages: &["oxlint"],
        settings_keys: &[],
    },
    Tool {
        name: "tsc",
        ecosystem: Ecosystem::JavaScript,
        checks: TSC_CHECKS,
        config_files: &[],
        packages: &["typescript"],
        settings_keys: &[],
    },
    Tool {
        name: "vue-tsc",
        ecosystem: Ecosystem::JavaScript,
        checks: TSC_CHECKS,
        config_files: &[],
        packages: &["vue-tsc"],
        settings_keys: &[],
    },
    Tool {
        name: "depcruise",
        ecosystem: Ecosystem::JavaScript,
        checks: DEPCRUISE_CHECKS,
        config_files: &[".dependency-cruiser.*"],
        packages: &["dependency-cruiser"],
        settings_keys: &[],
    },
    Tool {
        name: "tsgo",
        ecosystem: Ecosystem::JavaScript,
        checks: TSC_CHECKS,
        config_files: &[],
        packages: &["@typescript/native-preview"],
        settings_keys: &[],
    },
];

/// Look a tool up by program name.
pub fn tool(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|tool| tool.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn subcommands_skip_options() {
        let test = ArgsTest::Subcommand(&["check"]);
        assert!(test.test(&args(&["check", "."])));
        assert!(test.test(&args(&["--isolated", "check"])));
        assert!(!test.test(&args(&["--strict"])));
        assert!(!test.test(&[]));
    }

    #[test]
    fn composed_tests_match_python_helpers() {
        let biome = tool("biome").expect("biome tool");
        assert!(biome.test(Role::Formatter, &args(&["check", "."])));
        assert!(biome.test(Role::Formatter, &args(&["format", "."])));
        assert!(!biome.test(Role::Formatter, &args(&["format", "--write", "."])));
        let ruff = tool("ruff").expect("ruff tool");
        assert!(ruff.test(Role::Formatter, &args(&["format", "--check", "."])));
        assert!(!ruff.test(Role::Formatter, &args(&["format", "."])));
    }
}
