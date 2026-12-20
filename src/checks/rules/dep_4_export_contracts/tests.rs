use super::check_export_contract;
use crate::checks::composition::oop_and_imports::test_support::{lines, parse};
use crate::checks::registry::file_checks;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

const INDEX: &str = "export * from \"./delivery\";\nexport * from \"./types\";\nexport * as rendering from \"./rendering\";\nexport { sendInvoice } from \"./sending\";\nexport * from \"@invoices/core\";\n";

fn export_findings(path: &str, language: Language) -> Vec<Finding> {
    check_export_contract(&parse(path, INDEX, language))
}

fn run_str11(parsed: &ParsedFile) -> Vec<Finding> {
    let check = file_checks()
        .iter()
        .find(|check| check.check_id == "STR-11")
        .expect("STR-11 registered");
    (check.run)(parsed)
}

#[test]
fn reports_only_relative_star_exports_in_index() {
    let found = export_findings("invoices/index.ts", Language::TypeScript);
    assert_eq!(lines(&found), [1, 2]);
    assert_eq!(
        found[0].message,
        "index re-exports every name of \"./delivery\"; export the public names explicitly"
    );
    assert!(export_findings("invoices/billing.js", Language::JavaScript).is_empty());
}

#[test]
fn exempts_tests_and_python() {
    assert!(export_findings("tests/invoices/index.ts", Language::TypeScript).is_empty());
    let parsed = parse(
        "invoices/__init__.py",
        "from .delivery import send_invoice\n",
        Language::Python,
    );
    assert!(check_export_contract(&parsed).is_empty());
}

#[test]
fn rust_dep4_flags_local_pub_wildcards_without_duplicate_str11() {
    let local = concat!(
        "mod delivery;\n",
        "pub use delivery::*;\n",
        "pub use self::types::*;\n",
        "pub use crate::models::*;\n",
        "pub use super::common::*;\n",
        "pub use crate::nested::{a::*, B};\n",
        "#[cfg(not(test))]\n",
        "pub use self::always::*;\n",
        "use crate::private::*;\n",
        "pub(crate) use crate::internal::*;\n",
    );
    let parsed = parse("src/lib.rs", local, Language::Rust);
    assert_eq!(lines(&check_export_contract(&parsed)), [2, 3, 4, 5, 6, 8]);
    assert_eq!(lines(&run_str11(&parsed)), [9, 10]);

    let same_line = parse("src/lib.rs", "pub use crate::a::*; use crate::b::*;\n", Language::Rust);
    assert_eq!(lines(&check_export_contract(&same_line)), [1]);
    assert_eq!(lines(&run_str11(&same_line)), [1]);
}

#[test]
fn rust_dep4_preserves_facades_and_preludes() {
    let facades = concat!(
        "mod serde;\n",
        "pub use ::serde::*;\n",
        "pub use external_crate::*;\n",
        "pub use crate::prelude::*;\n",
        "pub use crate::prelude::{*};\n",
        "use std::prelude::{*};\n",
        "#[cfg(unix)]\n",
        "pub use self::unix::*;\n",
    );
    let parsed = parse("src/lib.rs", facades, Language::Rust);
    assert!(check_export_contract(&parsed).is_empty());
    assert!(run_str11(&parsed).is_empty());

    for path in [
        "src/prelude.rs",
        "src/prelude/mod.rs",
        "tests/lib.rs",
        "src/api_tests.rs",
    ] {
        let parsed = parse(path, "pub use crate::models::*;\n", Language::Rust);
        assert!(check_export_contract(&parsed).is_empty(), "{path}");
        assert!(run_str11(&parsed).is_empty(), "{path}");
    }
}

#[test]
fn rust_dep4_and_str11_honor_shared_test_scope_rules() {
    let inner = concat!(
        "#[cfg(test)]\nmod tests { pub use super::*; }\n",
        "mod inner_test {\n    #![cfg(test)]\n    use super::*;\n    pub use super::*;\n}\n",
    );
    let parsed = parse("src/lib.rs", inner, Language::Rust);
    assert!(check_export_contract(&parsed).is_empty());
    assert!(run_str11(&parsed).is_empty());

    let cfg_any = parse(
        "src/lib.rs",
        "#[cfg(any(test, feature = \"test-helpers\"))]\nuse super::*;\n",
        Language::Rust,
    );
    assert_eq!(lines(&run_str11(&cfg_any)), [2]);
    assert!(check_export_contract(&cfg_any).is_empty());
}
