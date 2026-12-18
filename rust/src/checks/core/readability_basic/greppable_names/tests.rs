use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

use super::run::check_greppable_names;

fn parse(path: &str, source: &str) -> ParsedFile {
    let is_test = crate::files::path_roles::is_test_path(std::path::Path::new(path));
    ParsedFile::parse(path.to_string(), Language::Rust, source.to_string(), is_test).expect("parse rust fixture")
}

fn lines(findings: &[Finding]) -> Vec<usize> {
    findings.iter().map(|finding| finding.line).collect()
}

#[test]
fn flags_rust_wildcard_imports() {
    let parsed = parse("src/store.rs", "use billing::handlers::*;\nuse super::*;\n");
    assert_eq!(lines(&check_greppable_names(&parsed)), vec![1, 2]);
    assert!(
        check_greppable_names(&parsed)
            .iter()
            .all(|finding| finding.severity == Severity::Error)
    );

    let nested = parse("src/store.rs", "use billing::{handlers::*, Invoice};\n");
    assert_eq!(lines(&check_greppable_names(&nested)), vec![1]);
}

#[test]
fn exempts_rust_preludes_and_test_scopes() {
    for source in [
        "use std::prelude::*;\n",
        "use core::prelude::*;\n",
        "use rayon::prelude::*;\n",
        "use ::prelude::*;\n",
        "use std::{io::Read, prelude::*};\n",
        "#[cfg(test)]\nmod tests {\n    use super::*;\n}\n",
        "#[cfg(test)]\nuse super::*;\n",
    ] {
        assert!(
            check_greppable_names(&parse("src/store.rs", source)).is_empty(),
            "{source}"
        );
    }
    assert!(check_greppable_names(&parse("src/tests.rs", "use super::*;\n")).is_empty());
    let production = "#[cfg(not(test))]\nmod production {\n    use super::*;\n}\n";
    assert_eq!(
        lines(&check_greppable_names(&parse("src/store.rs", production))),
        vec![3]
    );
}

#[test]
fn rust_test_scopes_do_not_hide_python_or_script_behavior() {
    let python = ParsedFile::parse(
        "data.py".to_string(),
        Language::Python,
        "from billing.handlers import *\n".to_string(),
        false,
    )
    .expect("parse python fixture");
    assert_eq!(lines(&check_greppable_names(&python)), vec![1]);

    let script = ParsedFile::parse(
        "web/jobs.ts".to_string(),
        Language::TypeScript,
        "export { loadInvoice } from \"./invoices\";\n".to_string(),
        false,
    )
    .expect("parse script fixture");
    assert_eq!(lines(&check_greppable_names(&script)), vec![1]);
}
