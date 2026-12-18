pub const GIT_ENTRY: &str = ".git";
pub const GIT_TIMEOUT_SECONDS: u64 = 30;
pub const OCTAL_BASE: u32 = 8;
pub const UNIGNORED_FILES: [&str; 3] = ["--cached", "--others", "--exclude-standard"];
pub const UNCHANGED_LINE_COUNTS: (&str, &str) = ("0", "0");
pub const DEFAULT_BRANCH_HEAD: &str = "refs/remotes/origin/HEAD";
pub const DEFAULT_BRANCH_FALLBACKS: [&str; 2] = ["refs/remotes/origin/main", "refs/remotes/origin/master"];

pub const EDITED_DIFF_OPTIONS: [&str; 7] = [
    "--numstat",
    "-z",
    "--no-renames",
    "--no-textconv",
    "--ignore-all-space",
    "--ignore-blank-lines",
    "--diff-filter=M",
];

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
