pub const GIT_ENTRY: &str = ".git";
pub const GIT_TIMEOUT_SECONDS: u64 = 30;
pub const DIRECTORY_SEPARATOR: char = '/';
pub const MAX_ENTRY_NAME_BYTES: usize = 255;
pub const PARALLEL_DIRECTORY_THRESHOLD: usize = 2;
pub const OCTAL_BASE: u32 = 8;
pub const UNIGNORED_FILES: [&str; 3] = ["--cached", "--others", "--exclude-standard"];
pub const CACHED_OPTION: &str = "--cached";
pub const OTHERS_OPTION: &str = "--others";
pub const EXCLUDE_STANDARD_OPTION: &str = "--exclude-standard";
pub const UNCHANGED_LINE_COUNTS: (&str, &str) = ("0", "0");
pub const DEFAULT_BRANCH_HEAD: &str = "refs/remotes/origin/HEAD";
pub const DEFAULT_BRANCH_FALLBACKS: [&str; 2] = ["refs/remotes/origin/main", "refs/remotes/origin/master"];
pub const NATIVE_PATHSPEC_MAGIC: [char; 6] = ['*', '?', '[', '\\', ':', '!'];

pub const NATIVE_UNSUPPORTED_VARIABLES: [&str; 12] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_CEILING_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_CONFIG",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_CONFIG_COUNT",
];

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
