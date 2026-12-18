use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let sequence = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("pristine-contract-test-{}-{sequence}", std::process::id()));
        if path.exists() {
            fs::remove_dir_all(&path).expect("clear stale test directory");
        }
        fs::create_dir_all(path.join(".git")).expect("create test repository");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write(&self, relative: &str, contents: &str) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().expect("file parent")).expect("create parent");
        fs::write(path, contents).expect("write fixture");
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn loads_parent_contracts_and_resolves_relative_paths() {
    let temp = TestDir::new();
    temp.write("pristine.toml", "layers = [\"api\", \"domain\"]\n");
    temp.write("src/nested/module.py", "VALUE = 1\n");
    let contract = load_contract(Some(&temp.path().join("src/nested/module.py"))).expect("load contract");
    assert_eq!(contract.layers, ["api", "domain"]);
    assert_eq!(
        contract.root_dir.as_deref(),
        Some(path_text(&realpath(temp.path())).as_str())
    );
    assert!(contract.source_path.expect("source").ends_with("pristine.toml"));
    let temp = TestDir::new();
    temp.write("src/app.py", "VALUE = 1\n");
    let file = temp.path().join("src/app.py");
    assert_eq!(
        contract_relative(&path_text(&file), Some(&path_text(&realpath(temp.path())))),
        "src/app.py"
    );
    assert_eq!(contract_relative("src/app.py", None), "src/app.py");
}

#[test]
fn dedicated_contract_precedence_and_cache_invalidation() {
    let temp = TestDir::new();
    temp.write("pristine.toml", "layers = [\"dedicated\"]\n");
    temp.write("pyproject.toml", "[tool.pristine]\nlayers = [\"pyproject\"]\n");
    let contract = load_contract(Some(temp.path())).expect("load contract");
    assert_eq!(contract.layers, ["dedicated"]);
    let temp = TestDir::new();
    temp.write(CONTRACT_FILE, "layers = [\"old\"]\n");
    assert_eq!(
        load_contract(Some(temp.path())).expect("initial contract").layers,
        ["old"]
    );
    temp.write(CONTRACT_FILE, "layers = [\"new\", \"extended\"]\n");
    assert_eq!(
        load_contract(Some(temp.path())).expect("updated contract").layers,
        ["new", "extended"]
    );
}

#[test]
fn loads_and_validates_pyproject_contracts() {
    let temp = TestDir::new();
    temp.write(
        "pyproject.toml",
        "[tool.pristine]\nlayers = [\"api\"]\n[[tool.pristine.boundaries]]\nfrom = \"domain/**\"\nforbid = [\"api/**\"]\n",
    );
    let contract = load_contract(Some(temp.path())).expect("load contract");
    assert_eq!(contract.layers, ["api"]);
    assert_eq!(contract.boundaries.len(), 1);
    assert_eq!(contract.boundaries[0].source, "domain/**");
    let temp = TestDir::new();
    temp.write("pyproject.toml", "[project]\nname = \"demo\"\n");
    let contract = load_contract(Some(temp.path())).expect("load contract");
    assert_eq!(contract, Contract::default());
    let temp = TestDir::new();
    temp.write("pyproject.toml", "[tool]\npristine = 1\n");
    let error = load_contract(Some(temp.path())).expect_err("invalid tool.pristine");
    assert_eq!(error.message, "[tool.pristine] must be a TOML table");
    let temp = TestDir::new();
    temp.write(CONTRACT_FILE, "exclude = 123\n");
    let error = load_contract(Some(temp.path())).expect_err("invalid contract");
    assert_eq!(
        error.message,
        "pristine contract.exclude must be a list of non-empty strings"
    );
}

#[test]
fn reports_invalid_utf8_and_invalid_toml() {
    let temp = TestDir::new();
    fs::write(temp.path().join(CONTRACT_FILE), b"\xff\xfe\x00invalid").expect("write invalid UTF-8");
    let error = load_contract(Some(temp.path())).expect_err("invalid UTF-8");
    assert!(error.message.contains("invalid UTF-8 in"));
    assert!(error.message.contains("0xff in position 0: invalid start byte"));
    temp.write(CONTRACT_FILE, "layers = [\n");
    let error = load_contract(Some(temp.path())).expect_err("invalid TOML");
    assert!(error.message.starts_with("invalid TOML in"));
}

#[test]
fn search_stops_at_git_root() {
    let temp = TestDir::new();
    temp.write(CONTRACT_FILE, "layers = [\"outer\"]\n");
    fs::create_dir_all(temp.path().join("repo/.git")).expect("create git root");
    fs::create_dir_all(temp.path().join("repo/src")).expect("create source directory");
    let contract = load_contract(Some(&temp.path().join("repo/src"))).expect("load contract");
    assert_eq!(contract, Contract::default());
}
