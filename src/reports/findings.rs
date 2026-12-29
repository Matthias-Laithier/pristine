use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
}

impl Severity {
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FindingKind {
    Code,
    Verification,
}

impl FindingKind {
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            FindingKind::Code => "code",
            FindingKind::Verification => "verification",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Finding {
    pub path: String,
    pub line: usize,
    pub check_id: String,
    pub severity: Severity,
    pub message: String,
    #[serde(default = "default_kind")]
    pub kind: FindingKind,
}

const fn default_kind() -> FindingKind {
    FindingKind::Code
}

impl Finding {
    pub fn code(
        path: impl Into<String>,
        line: usize,
        check_id: impl Into<String>,
        severity: Severity,
        message: impl Into<String>,
    ) -> Self {
        Self {
            path: path.into(),
            line,
            check_id: check_id.into(),
            severity,
            message: message.into(),
            kind: FindingKind::Code,
        }
    }

    pub fn verification(
        path: impl Into<String>,
        line: usize,
        check_id: impl Into<String>,
        severity: Severity,
        message: impl Into<String>,
    ) -> Self {
        Self {
            path: path.into(),
            line,
            check_id: check_id.into(),
            severity,
            message: message.into(),
            kind: FindingKind::Verification,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub target: usize,
    pub hard: usize,
}

impl Limit {
    #[inline]
    pub const fn new(target: usize, hard: usize) -> Self {
        Self { target, hard }
    }

    #[inline]
    pub const fn exceeded(self, measured: usize) -> bool {
        measured > self.target
    }

    pub fn describe(self) -> String {
        format!("target {}, hard limit {}", self.target, self.hard)
    }
}
