use super::rust_tests::run;
use crate::checks::composition::architecture_b::tests::support::{assert_locations, fixtures, repo};
use crate::reports::findings::Severity;

#[test]
fn detects_actix_same_router_duplicates_and_respects_scopes() {
    let actix = repo(
        "dep14-rust-actix",
        fixtures![
            "Cargo.toml" => "[package]\nname = \"api\"\nversion = \"0.1.0\"\n",
            "src/main.rs" => concat!(
                "use actix_web::{App, get, web};\n",
                "#[get(\"/users\")]\nasync fn a() {}\n",
                "#[get(\"/users\")]\nasync fn b() {}\n",
                "fn dup_app() {\n",
                "    let _ = App::new().route(\"/api/items\", web::get().to(a)).route(\"/api/items\", web::get().to(b));\n",
                "}\n",
                "fn dup_services() { let _ = App::new().service(a).service(b); }\n",
                "fn scoped_ok() { let _ = App::new().service(web::scope(\"/v1\").service(a)).service(web::scope(\"/v2\").service(b)); }\n",
            ),
        ],
    );
    assert_locations(
        &run(&actix),
        &[("src/main.rs", 7, Severity::Error), ("src/main.rs", 9, Severity::Error)],
    );
}

#[test]
fn detects_rocket_mounted_duplicates_and_rust_fetch_label() {
    let rocket = repo(
        "dep14-rust-rocket",
        fixtures![
            "Cargo.toml" => "[package]\nname = \"api\"\nversion = \"0.1.0\"\n",
            "src/main.rs" => concat!(
                "#[get(\"/users\")]\nfn a() {}\n",
                "#[get(\"/users\")]\nfn b() {}\n",
                "fn launch() { rocket::build().mount(\"/api\", routes![a, b]); }\n",
            ),
            "web/client.ts" => "export const ok = () => fetch(\"/api/users\");\nexport const bad = () => fetch(\"/api/missing\");\n",
        ],
    );
    let found = run(&rocket);
    assert_locations(
        &found,
        &[
            ("src/main.rs", 1, Severity::Error),
            ("src/main.rs", 3, Severity::Error),
            ("web/client.ts", 2, Severity::Warning),
        ],
    );
    assert!(found[2].message.contains("any backend route") && !found[2].message.contains("FastAPI"));
}

#[test]
fn ignores_unproven_cross_file_attribute_duplicates() {
    let unproven = repo(
        "dep14-rust-unproven",
        fixtures![
            "Cargo.toml" => "[package]\nname = \"api\"\nversion = \"0.1.0\"\n",
            "src/a.rs" => "#[get(\"/api/users\")]\nasync fn a() {}\n",
            "src/b.rs" => "#[get(\"/api/users\")]\nasync fn b() {}\n",
        ],
    );
    assert!(run(&unproven).is_empty());
}

#[test]
fn separates_fresh_same_name_routers_and_exempts_ambiguous_reassign() {
    let fresh = repo(
        "dep14-rust-fresh-shadow",
        fixtures![
            "Cargo.toml" => "[package]\nname = \"api\"\nversion = \"0.1.0\"\n",
            "src/main.rs" => concat!(
                "use axum::{Router, routing::get};\n",
                "fn app(flag: bool) -> Router {\n",
                "    let router = Router::new().route(\"/api/items\", get(a));\n",
                "    let router = Router::new().route(\"/api/items\", get(b));\n",
                "    { let router = Router::new().route(\"/api/items\", get(c)); let _ = router; }\n",
                "    let mut other = Router::new().route(\"/api/other\", get(a));\n",
                "    if flag { other = Router::new(); }\n",
                "    other = other.route(\"/api/other\", get(b));\n",
                "    let _ = other;\n",
                "    router\n",
                "}\n",
            ),
        ],
    );
    assert!(run(&fresh).is_empty());
}

#[test]
fn tracks_shadowing_router_extensions_as_same_router() {
    let extended = repo(
        "dep14-rust-shadow-extend",
        fixtures![
            "Cargo.toml" => "[package]\nname = \"api\"\nversion = \"0.1.0\"\n",
            "src/main.rs" => concat!(
                "use axum::{Router, routing::get};\n",
                "fn app() -> Router {\n",
                "    let router = Router::new().route(\"/api/items\", get(a));\n",
                "    let router = router.route(\"/api/items\", get(b));\n",
                "    router\n",
                "}\n",
            ),
        ],
    );
    assert_locations(
        &run(&extended),
        &[("src/main.rs", 3, Severity::Error), ("src/main.rs", 4, Severity::Error)],
    );
}

#[test]
fn scopes_attribute_handlers_by_inline_module_and_skips_ambiguous_names() {
    let inline_mods = repo(
        "dep14-rust-inline-mods",
        fixtures![
            "Cargo.toml" => "[package]\nname = \"api\"\nversion = \"0.1.0\"\n",
            "src/main.rs" => concat!(
                "use actix_web::{App, get};\n",
                "mod v1 { #[get(\"/users\")] pub async fn list() {} }\n",
                "mod v2 { #[get(\"/users\")] pub async fn list() {} }\n",
                "#[get(\"/users\")] async fn list() {}\n",
                "fn app() { let _ = App::new().service(list); }\n",
            ),
        ],
    );
    assert!(run(&inline_mods).is_empty());
}

#[test]
fn preserves_outer_actix_scope_prefixes_through_nested_services() {
    let nested = repo(
        "dep14-rust-actix-nested-scopes",
        fixtures![
            "Cargo.toml" => "[package]\nname = \"api\"\nversion = \"0.1.0\"\n",
            "src/main.rs" => concat!(
                "use actix_web::{App, get, web};\n",
                "#[get(\"/list\")]\nasync fn show() {}\n",
                "fn app() {\n",
                "    let _ = App::new()\n",
                "        .service(web::scope(\"/v1\").service(web::scope(\"/users\").route(\"/list\", web::get().to(a))))\n",
                "        .service(web::scope(\"/v2\").service(web::scope(\"/users\").route(\"/list\", web::get().to(b))))\n",
                "        .service(web::scope(\"/v3\").service(web::scope(\"/users\").service(show)))\n",
                "        .service(web::scope(\"v4\").service(web::scope(\"users\").service(show)));\n",
                "}\n",
            ),
        ],
    );
    assert!(run(&nested).is_empty());
}

#[test]
fn unrelated_scopes_do_not_disable_fetch_parity() {
    let app = repo(
        "dep14-rust-thread-scope",
        fixtures![
            "src/main.rs" => concat!(
                "use axum::{Router, routing::get};\n",
                "fn app() -> Router { Router::new().route(\"/api/health\", get(health)) }\n",
                "fn work() { std::thread::scope(|scope| { scope.spawn(job); }); }\n",
            ),
            "web/client.ts" => "export const bad = () => fetch(\"/api/missing\");\n",
        ],
    );
    assert_locations(&run(&app), &[("web/client.ts", 1, Severity::Warning)]);
}

#[test]
fn skips_unresolved_axum_and_actix_mounts_for_duplicates_and_fetch_parity() {
    let unresolved = repo(
        "dep14-rust-unresolved-mounts",
        fixtures![
            "Cargo.toml" => "[package]\nname = \"api\"\nversion = \"0.1.0\"\n",
            "src/axum.rs" => concat!(
                "use axum::{Router, routing::get};\n",
                "const V1: &str = \"/api/v1\";\nconst V2: &str = \"/api/v2\";\n",
                "fn app() -> Router {\n",
                "    Router::new().route(\"/api/health\", get(h))\n",
                "        .nest(V1, Router::new().route(\"/users\", get(a)))\n",
                "        .nest(V2, Router::new().route(\"/users\", get(b)))\n",
                "}\n",
            ),
            "src/actix.rs" => concat!(
                "use actix_web::{App, get, web};\n",
                "const V1: &str = \"/api/v1\";\nconst V2: &str = \"/api/v2\";\n",
                "#[get(\"/list\")]\nasync fn show() {}\n",
                "fn app() { let _ = App::new().service(web::scope(V1).service(show)).service(web::scope(V2).service(show)); }\n",
            ),
            "web/client.ts" => "export const u = () => fetch(\"/api/v1/users\");\nexport const s = () => fetch(\"/api/v1/list\");\n",
        ],
    );
    assert!(run(&unresolved).is_empty());
}
