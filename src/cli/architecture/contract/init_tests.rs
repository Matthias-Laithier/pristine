use std::fs;

use super::init::CONTRACT_FILENAME;
use super::*;
use crate::cli::architecture::test_support::{FakeBackend, TestDir, contract_backend, strings};
use crate::cli::architecture::types::{EXIT_CLEAN, EXIT_USAGE};
use crate::contract::load_contract;

#[test]
fn init_previews_and_writes_parseable_contracts() {
    let temp = TestDir::new();
    let backend = contract_backend(&temp);
    let path = temp.path().to_path_buf();
    let options = InitOptions {
        path,
        ..Default::default()
    };
    let preview = run_init(&options, &backend);
    assert_eq!(preview.exit_code, EXIT_CLEAN);
    let expected = "exclude = [\"generated/**\"]\nlayers = [\"api\", \"domain\"]\nisolated = [\"src/features/*\"]\n";
    assert_eq!(preview.stdout, expected);
    assert!(!temp.path().join(CONTRACT_FILENAME).exists());
    let output = run_init(&InitOptions { write: true, ..options }, &backend);
    assert_eq!(output.exit_code, EXIT_CLEAN, "{}", output.stderr);
    let written = temp.path().join(CONTRACT_FILENAME);
    assert_eq!(output.stdout, format!("wrote {}\n", written.to_string_lossy()));
    let contract = load_contract(Some(temp.path())).expect("written contract");
    assert_eq!(contract.layers, strings(&["api", "domain"]));
    assert_eq!(contract.exclude, strings(&["generated/**"]));
}

#[test]
fn init_overwrites_only_with_force() {
    let temp = TestDir::new();
    let backend = contract_backend(&temp);
    temp.write(CONTRACT_FILENAME, "layers = [\"custom\"]\n");
    let path = temp.path().to_path_buf();
    let write = InitOptions {
        path,
        write: true,
        ..Default::default()
    };
    let output = run_init(&write, &backend);
    assert_eq!(output.exit_code, EXIT_USAGE);
    assert!(output.stderr.contains("already exists; pass --force to overwrite"));
    let preserved = load_contract(Some(temp.path())).expect("preserved contract");
    assert_eq!(preserved.layers, strings(&["custom"]));
    let output = run_init(&InitOptions { force: true, ..write }, &backend);
    assert_eq!(output.exit_code, EXIT_CLEAN, "{}", output.stderr);
    let replacement = load_contract(Some(temp.path())).expect("replacement contract");
    assert_eq!(replacement.layers, strings(&["api", "domain"]));
}

#[cfg(unix)]
#[test]
fn init_refuses_to_overwrite_symlinks() {
    use std::os::unix::fs::symlink;

    let temp = TestDir::new();
    temp.write("app.py", "VALUE = 1\n");
    let backend = FakeBackend::new(vec![temp.absolute("app.py")], Vec::new());
    let destination = temp.path().join(CONTRACT_FILENAME);
    symlink(temp.path().join("nonexistent"), &destination).expect("create symlink");
    let path = temp.path().to_path_buf();
    let options = InitOptions {
        path,
        write: true,
        ..Default::default()
    };
    let output = run_init(&options, &backend);
    assert_eq!(output.exit_code, EXIT_USAGE);
    assert!(output.stderr.contains("already exists"));
    let output = run_init(&InitOptions { force: true, ..options }, &backend);
    assert_eq!(output.exit_code, EXIT_USAGE);
    assert!(output.stderr.contains("refusing to overwrite symlink"));
    fs::remove_file(&destination).expect("remove symlink");
}

#[test]
fn init_and_write_contract_reject_invalid_targets() {
    let options = InitOptions {
        path: "not-a-real-pristine-directory".into(),
        ..Default::default()
    };
    let output = run_init(&options, &FakeBackend::new(Vec::new(), Vec::new()));
    assert_eq!(output.exit_code, EXIT_USAGE);
    assert_eq!(
        output.stderr,
        "pristine: not a directory: not-a-real-pristine-directory\n"
    );
    let temp = TestDir::new();
    let destination = temp.path().join(CONTRACT_FILENAME);
    write_contract(&destination, "layers = []\n", false).expect("create contract");
    assert_eq!(
        fs::read_to_string(&destination).expect("read contract"),
        "layers = []\n"
    );
    let error = write_contract(&destination, "layers = [\"api\"]\n", false).expect_err("refuse overwrite");
    assert!(error.contains("already exists"));
    write_contract(&destination, "layers = [\"api\"]\n", true).expect("force overwrite");
    assert_eq!(
        fs::read_to_string(&destination).expect("read contract"),
        "layers = [\"api\"]\n"
    );
}
