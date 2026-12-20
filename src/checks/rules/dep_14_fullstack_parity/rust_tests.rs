use super::fetch::fetch_mismatches;
use super::mounts::Modules;
use super::run_at;
use crate::checks::composition::architecture_b::rust_backend::analyze_rust;
use crate::checks::composition::architecture_b::tests::support::{TempRepo, assert_locations, fixtures, repo};
use crate::reports::findings::Severity;

pub(super) fn run(repo: &TempRepo) -> Vec<crate::reports::findings::Finding> {
    let paths = repo.code_paths();
    run_at(&paths, &paths, &repo.current)
}

fn fetch_lines(backend: &str, client: &str) -> Vec<usize> {
    let paths: Modules = analyze_rust("src/main.rs", backend)
        .into_iter()
        .flat_map(|facts| facts.routes)
        .map(|route| route.path)
        .collect();
    fetch_mismatches("web/client.ts", client, &paths, false)
        .into_iter()
        .map(|finding| finding.line)
        .collect()
}

#[test]
fn axum_nested_params_match_concat_and_report_mismatches() {
    let backend = concat!(
        "use axum::{Router, routing::get};\n",
        "fn app() -> Router { Router::new().nest(\"/api\", Router::new().route(\"/users/:id\", get(show))) }\n"
    );
    let client = concat!(
        "const ok = (id: string) => fetch(\"/api/users/\" + id);\n",
        "const bad = () => fetch(\"/api/orders\");\n"
    );
    assert_eq!(fetch_lines(backend, client), [2]);
}

#[test]
fn actix_attributes_and_resources_match_templates() {
    let backend = concat!(
        "use actix_web::{get, web};\n",
        "#[get(\"/api/users/{id}\")]\nasync fn show() {}\n",
        "fn health() -> web::Resource { web::resource(\"/api/health\") }\n"
    );
    let client = concat!(
        "const ok = (id: string) => fetch(`/api/users/${id}`);\n",
        "const health = () => fetch(\"/api/health\");\n",
        "const bad = () => fetch(\"/api/missing\");\n"
    );
    assert_eq!(fetch_lines(backend, client), [3]);
}

#[test]
fn rocket_params_env_keys_and_test_scopes() {
    let source = concat!(
        "#[get(\"/api/users/<id>\")]\nfn show() {}\n",
        "fn config() { let _ = std::env::var(\"DATABASE_URL\"); }\n",
        "#[cfg(test)]\nmod tests { fn hidden() { let _ = env::var(\"TEST_KEY\"); } }\n",
        "mod tests { fn hidden_too() { let _ = env::var(\"OTHER_TEST_KEY\"); } }\n",
        "#[test]\nfn hidden_test() { let _ = env::var(\"ATTRIBUTE_TEST_KEY\"); }\n",
        "#[cfg(test)]\n#[get(\"/api/hidden\")]\nfn hidden_route() {}\n"
    );
    let facts = analyze_rust("src/main.rs", source).expect("Rust facts");
    assert_eq!(facts.routes.len(), 1);
    assert_eq!(facts.routes[0].path, "/api/users/{}");
    assert!(facts.env_keys.contains_key("DATABASE_URL"));
    assert!(!facts.env_keys.contains_key("TEST_KEY"));
    assert!(!facts.env_keys.contains_key("OTHER_TEST_KEY"));
    assert!(!facts.env_keys.contains_key("ATTRIBUTE_TEST_KEY"));
    assert!(analyze_rust("src/tests_support.rs", source).is_none());
    assert!(analyze_rust("src/main.rs", "fn main() {}").is_none());
}

#[test]
fn detects_axum_same_chain_duplicates() {
    let same_chain = repo(
        "dep14-rust-axum-chain",
        fixtures![
            "Cargo.toml" => "[package]\nname = \"api\"\nversion = \"0.1.0\"\n",
            "src/main.rs" => concat!(
                "use axum::{Router, routing::{get, post}};\n",
                "fn app() -> Router {\n",
                "    Router::new()\n",
                "        .route(\"/api/users/:id\", get(a).post(b))\n",
                "        .nest(\"/api\", Router::new().route(\"/users/{user_id}\", get(c)))\n",
                "}\n",
            ),
        ],
    );
    assert_locations(
        &run(&same_chain),
        &[("src/main.rs", 4, Severity::Error), ("src/main.rs", 5, Severity::Error)],
    );
}

#[test]
fn detects_axum_same_var_duplicates() {
    let same_var = repo(
        "dep14-rust-axum-var",
        fixtures![
            "Cargo.toml" => "[package]\nname = \"api\"\nversion = \"0.1.0\"\n",
            "src/main.rs" => concat!(
                "use axum::{Router, routing::get};\n",
                "fn app() -> Router {\n",
                "    let mut router = Router::new().route(\"/api/items\", get(a));\n",
                "    router = router.route(\"/api/items\", get(b));\n",
                "    router\n",
                "}\n",
            ),
        ],
    );
    assert_locations(
        &run(&same_var),
        &[("src/main.rs", 3, Severity::Error), ("src/main.rs", 4, Severity::Error)],
    );
}

#[test]
fn ignores_axum_distinct_routers_and_exclusive_branches() {
    let safe = repo(
        "dep14-rust-axum-safe",
        fixtures![
            "Cargo.toml" => "[package]\nname = \"api\"\nversion = \"0.1.0\"\n",
            "src/main.rs" => concat!(
                "use axum::{Router, routing::{get, post}};\n",
                "fn v1() -> Router { Router::new().route(\"/items\", get(a)).route(\"/items\", post(b)) }\n",
                "fn v2() -> Router { Router::new().route(\"/items\", get(c)) }\n",
                "fn conditional(flag: bool) -> Router {\n",
                "    let mut r = Router::new();\n",
                "    if flag { r = r.route(\"/health\", get(a)); } else { r = r.route(\"/health\", get(b)); }\n",
                "    r\n",
                "}\n",
            ),
        ],
    );
    assert!(run(&safe).is_empty());
}
