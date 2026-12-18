use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;

use crate::checks::core::readability_basic::greppable_names::rust_inside_test_code;

use super::super::contract::finding;

const RUST_STUB_MACROS: &[&str] = &["todo", "unimplemented"];
const RUST_STUB_MSG: &str = "unimplemented production stub '{}!()'; implement the behavior or remove the placeholder";

pub(super) fn rust_stubs(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["macro_invocation"])
        .into_iter()
        .filter(|node| !rust_inside_test_code(parsed, *node))
        .filter_map(|node| {
            let macro_name = parsed.node_text(node.child_by_field_name("macro")?);
            let name = macro_name.rsplit("::").next().unwrap_or(macro_name);
            RUST_STUB_MACROS.contains(&name).then(|| {
                finding(
                    parsed,
                    node,
                    "STR-24",
                    Severity::Error,
                    RUST_STUB_MSG.replace("{}", name),
                )
            })
        })
        .collect()
}
