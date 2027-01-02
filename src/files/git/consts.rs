pub const GIT_ENTRY: &str = ".git";
pub const GIT_TIMEOUT_SECONDS: u64 = 30;
pub const OCTAL_BASE: u32 = 8;
pub const UNIGNORED_FILES: [&str; 3] = ["--cached", "--others", "--exclude-standard"];

pub const CHANGED_DIFF_OPTIONS: [&str; 3] = ["--name-only", "-z", "--diff-filter=ACMR"];

pub const LINE_DIFF_OPTIONS: [&str; 9] = [
    "-c",
    "core.quotePath=false",
    "diff",
    "-U0",
    "--no-color",
    "--no-ext-diff",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--diff-filter=ACMR",
];
