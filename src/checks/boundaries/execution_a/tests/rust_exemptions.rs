use super::super::common::line_numbers;
use super::rust;

const FS_CALLS: &str = r#"async fn build() {
    std::fs::DirBuilder::new();
    std::fs::OpenOptions::new();
    std::fs::read(path);
    std::fs::File::create(path);
    std::fs::DirBuilder::create(&builder, path);
}
"#;
const SWALLOWED: &str = "fn run() { result.ok(); }\n";
const SPAWN: &str = "fn run() { tokio::spawn(async {}); }\n";
const FAN_OUT: &str = r#"async fn run(items: Vec<Item>) {
    join_all(items.iter().map(|item| work(item))).await;
}
"#;

#[test]
fn fs_builder_constructors_are_not_blocking() {
    assert_eq!(line_numbers(&rust("SAFE-7", "src/fs.rs", FS_CALLS)), [4, 5, 6]);
}

#[test]
fn cargo_support_paths_are_exempt() {
    for path in [
        "benches/work.rs",
        "crates/tokio/benches/work.rs",
        "examples/work.rs",
        "crates/ruff/test_helpers/work.rs",
        "testutil.rs",
        "crates/ruff/src/testutil.rs",
    ] {
        assert!(rust("SAFE-4", path, SWALLOWED).is_empty(), "SAFE-4: {path}");
        assert!(rust("SAFE-5", path, SPAWN).is_empty(), "SAFE-5: {path}");
        assert!(rust("SAFE-8", path, FAN_OUT).is_empty(), "SAFE-8: {path}");
    }
    assert!(rust("SAFE-4", "build.rs", SWALLOWED).is_empty());
}

#[test]
fn production_paths_keep_reporting() {
    assert_eq!(rust("SAFE-4", "src/lib.rs", SWALLOWED).len(), 1);
    assert_eq!(rust("SAFE-5", "src/lib.rs", SPAWN).len(), 1);
    assert_eq!(rust("SAFE-8", "src/lib.rs", FAN_OUT).len(), 1);
}

#[test]
fn inspect_err_before_ok_and_chained_fs_open_are_precise() {
    let logged = "fn run() { work().inspect_err(|e| log(e)).ok(); }\n";
    let chained = "async fn run(p: &str) { let _ = std::fs::File::open(p).with_context(|| \"open\"); }\n";
    assert!(rust("SAFE-4", "src/lib.rs", logged).is_empty());
    assert_eq!(rust("SAFE-7", "src/lib.rs", chained).len(), 1);
}
