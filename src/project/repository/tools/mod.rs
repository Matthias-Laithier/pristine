mod table;

pub use table::TOOLS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Ecosystem {
    Python,
    JavaScript,
    Rust,
}
impl Ecosystem {
    pub const ALL: [Ecosystem; 3] = [Ecosystem::Python, Ecosystem::JavaScript, Ecosystem::Rust];
    pub const fn as_str(self) -> &'static str {
        match self {
            Ecosystem::Python => "Python",
            Ecosystem::JavaScript => "JavaScript/TypeScript",
            Ecosystem::Rust => "Rust",
        }
    }
    pub const fn manifest_filename(self) -> &'static str {
        match self {
            Ecosystem::Python => "pyproject.toml",
            Ecosystem::JavaScript => "package.json",
            Ecosystem::Rust => "Cargo.toml",
        }
    }
}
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
            ArgsTest::Option(names) => names_match(arguments, names),
            ArgsTest::Without(names) => !names_match(arguments, names),
            ArgsTest::AllOf(tests) => tests.iter().all(|test| test.test(arguments)),
            ArgsTest::AnyOf(tests) => tests.iter().any(|test| test.test(arguments)),
        }
    }
}
pub fn first_positional(arguments: &[String]) -> Option<&str> {
    arguments
        .iter()
        .map(String::as_str)
        .find(|argument| !argument.starts_with('-'))
}
fn names_match(arguments: &[String], names: &[&str]) -> bool {
    arguments.iter().any(|argument| names.contains(&argument.as_str()))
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
pub fn tool(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|tool| tool.name == name)
}
