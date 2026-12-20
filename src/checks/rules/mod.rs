use crate::checks::definitions::{FileCheck, PathCheck, ProjectCheck, VisitorFileCheck};

#[derive(Clone, Copy)]
pub(crate) enum RegisteredCheck {
    File(&'static FileCheck),
    Visitor(&'static VisitorFileCheck),
    Path(&'static PathCheck),
    Project(&'static ProjectCheck),
}

impl From<&'static FileCheck> for RegisteredCheck {
    fn from(check: &'static FileCheck) -> Self {
        Self::File(check)
    }
}

impl From<&'static VisitorFileCheck> for RegisteredCheck {
    fn from(check: &'static VisitorFileCheck) -> Self {
        Self::Visitor(check)
    }
}

impl From<&'static PathCheck> for RegisteredCheck {
    fn from(check: &'static PathCheck) -> Self {
        Self::Path(check)
    }
}

impl From<&'static ProjectCheck> for RegisteredCheck {
    fn from(check: &'static ProjectCheck) -> Self {
        Self::Project(check)
    }
}

macro_rules! register_rules {
    ($($module:ident),*) => {
        $(pub(crate) mod $module;)*

        pub(crate) fn discovered_checks() -> Vec<RegisteredCheck> {
            vec![$(RegisteredCheck::from(&$module::CHECK)),*]
        }

        #[cfg(test)]
        pub(crate) fn discovered_rust_coverage() -> Vec<DiscoveredRustCoverage> {
            vec![$(DiscoveredRustCoverage {
                module: stringify!($module),
                check: RegisteredCheck::from(&$module::CHECK),
                case: $module::RUST_COVERAGE,
            }),*]
        }
    };
}

#[cfg(test)]
#[derive(Clone, Copy)]
pub enum RustTarget {
    Production,
    Test,
}

#[cfg(test)]
#[derive(Clone, Copy)]
pub enum RustSource {
    Static(&'static str),
    Generated(fn() -> String),
}

#[cfg(test)]
#[derive(Clone, Copy)]
pub struct RustFileCase {
    pub path: &'static str,
    pub target: RustTarget,
    pub source: RustSource,
}

#[cfg(test)]
#[derive(Clone, Copy)]
pub struct RustPathCase {
    pub expected_path: &'static str,
    pub files: &'static [(&'static str, &'static str)],
    pub manifest: Option<&'static str>,
    pub migration: Option<(&'static str, &'static str)>,
}

#[cfg(test)]
#[derive(Clone, Copy)]
pub enum RustCoverage {
    File(RustFileCase),
    Path(RustPathCase),
}

#[cfg(test)]
impl RustCoverage {
    pub const fn production(path: &'static str, source: &'static str) -> Self {
        Self::File(RustFileCase {
            path,
            target: RustTarget::Production,
            source: RustSource::Static(source),
        })
    }

    pub const fn generated(path: &'static str, build: fn() -> String) -> Self {
        Self::File(RustFileCase {
            path,
            target: RustTarget::Production,
            source: RustSource::Generated(build),
        })
    }

    pub const fn test_file(path: &'static str, source: &'static str) -> Self {
        Self::File(RustFileCase {
            path,
            target: RustTarget::Test,
            source: RustSource::Static(source),
        })
    }

    pub const fn path(expected_path: &'static str, files: &'static [(&'static str, &'static str)]) -> Self {
        Self::Path(RustPathCase {
            expected_path,
            files,
            manifest: None,
            migration: None,
        })
    }

    pub const fn merged_migration(expected_path: &'static str, original: &'static str, edited: &'static str) -> Self {
        Self::Path(RustPathCase {
            expected_path,
            files: &[],
            manifest: None,
            migration: Some((original, edited)),
        })
    }

    pub const fn path_with_manifest(
        expected_path: &'static str,
        manifest: &'static str,
        files: &'static [(&'static str, &'static str)],
    ) -> Self {
        Self::Path(RustPathCase {
            expected_path,
            files,
            manifest: Some(manifest),
            migration: None,
        })
    }
}

#[cfg(test)]
pub(crate) struct DiscoveredRustCoverage {
    pub(crate) module: &'static str,
    pub(crate) check: RegisteredCheck,
    pub(crate) case: Option<RustCoverage>,
}

include!(concat!(env!("OUT_DIR"), "/discovered_rules.rs"));
discovered_rules!();
