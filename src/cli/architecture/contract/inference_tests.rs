use super::*;
use crate::cli::architecture::test_support::{FakeBackend, TestDir, edge, strings};
use crate::cli::architecture::types::ImportEdge;

fn edges_of(pairs: &[(&str, &str)]) -> Vec<ImportEdge> {
    pairs.iter().map(|(source, target)| edge(source, target)).collect()
}

fn write_init_sample(temp: &TestDir) -> (Vec<String>, Vec<ImportEdge>) {
    let files = [
        "src/api/routes.py",
        "src/services/users.py",
        "src/domain/user.py",
        "src/db/repo.py",
        "src/adapters/http.py",
        "src/features/auth/login.py",
        "src/features/billing/invoice.py",
        "generated/schema.py",
        "dist/bundle.js",
    ];
    let pairs = [
        ("src/api/routes.py", "src/services/users.py"),
        ("src/services/users.py", "src/domain/user.py"),
        ("src/domain/user.py", "src/db/repo.py"),
    ];
    for file in files {
        temp.write(file, "VALUE = 1\n");
    }
    let edges = pairs
        .iter()
        .map(|(source, target)| edge(&temp.absolute(source), &temp.absolute(target)))
        .collect();
    (files.iter().map(|file| temp.absolute(file)).collect(), edges)
}

#[test]
fn infers_the_sample_contract() {
    let temp = TestDir::new();
    let (files, edges) = write_init_sample(&temp);
    let backend = FakeBackend::new(files, edges);
    let inferred = infer_contract(temp.path(), &backend);
    assert_eq!(inferred.exclude, strings(&["generated/**", "dist/**"]));
    assert_eq!(inferred.service_dirs, strings(&["adapters", "services"]));
    assert_eq!(inferred.layers, strings(&["api", "services", "domain", "db"]));
    assert_eq!(inferred.isolated, strings(&["src/features/*"]));
    let discoveries = backend.discoveries.lock().expect("discovery log");
    assert_eq!(discoveries[0].1, strings(&["generated/**", "dist/**"]));
}

#[test]
fn service_detection_prunes_vendored_hidden_and_test_directories() {
    let temp = TestDir::new();
    let files = [
        "src/services/app.py",
        "node_modules/clients/index.js",
        "tests/integrations/test_api.py",
        ".hidden/adapters/client.py",
        "src/__pycache__/integrations/cache.py",
    ];
    for path in files {
        temp.write(path, "");
    }
    assert_eq!(detect_service_dirs(temp.path()), strings(&["services"]));
}

#[test]
fn isolated_detection_requires_two_visible_subdirectories() {
    let temp = TestDir::new();
    let files = [
        "features/one/a.py",
        "features/two/b.py",
        "features/tests/c.py",
        "src/modules/only/a.py",
    ];
    for path in files {
        temp.write(path, "");
    }
    assert_eq!(detect_isolated(temp.path()), strings(&["features/*"]));
    assert_eq!(detect_excludes(temp.path()), Vec::<String>::new());
    temp.write("build/output.js", "");
    assert_eq!(detect_excludes(temp.path()), strings(&["build/**"]));
}

#[test]
fn layer_inference_uses_longest_dag_path_and_drops_cycles() {
    let chain = [
        ("src/api/routes.py", "src/services/users.py"),
        ("src/services/users.py", "src/domain/user.py"),
        ("src/domain/user.py", "src/db/repo.py"),
    ];
    assert_eq!(
        infer_layers(&edges_of(&chain)),
        strings(&["api", "services", "domain", "db"])
    );
    let cyclic = [
        ("src/api/routes.py", "src/domain/user.py"),
        ("src/domain/user.py", "src/api/routes.py"),
        ("src/services/users.py", "src/domain/user.py"),
    ];
    assert_eq!(infer_layers(&edges_of(&cyclic)), Vec::<String>::new());
    let same_layer = [edge("src/api/routes.py", "src/api/other.py")];
    assert_eq!(infer_layers(&same_layer), Vec::<String>::new());
}

#[test]
fn renders_nonempty_contracts_verbatim() {
    let inferred = InferredContract {
        exclude: strings(&["generated/**"]),
        service_dirs: strings(&["adapters", "services"]),
        layers: strings(&["api", "domain"]),
        isolated: strings(&["features/*"]),
    };
    let expected = concat!(
        "exclude = [\"generated/**\"]\n",
        "service_dirs = [\"adapters\", \"services\"]\n",
        "layers = [\"api\", \"domain\"]\n",
        "isolated = [\"features/*\"]\n"
    );
    assert_eq!(render_contract_toml(&inferred), expected);
}

#[test]
fn renders_empty_and_unicode_contracts_verbatim() {
    assert_eq!(
        render_contract_toml(&InferredContract::default()),
        "exclude = []\nservice_dirs = []\nlayers = []\nisolated = []\n"
    );
    let unicode = InferredContract {
        layers: strings(&["é", "😀"]),
        ..InferredContract::default()
    };
    assert_eq!(
        render_contract_toml(&unicode),
        "layers = [\"\\u00e9\", \"\\ud83d\\ude00\"]\n"
    );
}
