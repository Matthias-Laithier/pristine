use super::ownership_calls::script_calls;
use super::ownership_imports::python_calls;
use super::shared::{CHECK_ID, module_matches};
use crate::checks::composition::architecture_a::test_support::{
    check_contract_tree, expect_errors, fixtures, message_contains,
};
use crate::reports::findings::Severity;
const OWNERSHIP_TREE: &[(&str, &str)] = fixtures![
    "pristine.toml" => "[[ownership]]\nonly_in = [\"src/db/**\"]\nimports = [\"sqlite3\"]\ncalls = [\"sqlite3.connect\", \"create_engine\"]\nreason = \"database access belongs in src/db\"\n\n[[ownership]]\nonly_in = [\"src/http/**\"]\ncalls = [\"fetch\"]\n",
    "src/db/repo.py" => "import sqlite3\nCONN = sqlite3.connect(':memory:')\n",
    "src/app.py" => "import sqlite3 as sq\nCONN = sq.connect(':memory:')\n",
    "src/http/client.ts" => "export const run = () => fetch('/api');\n",
    "src/ui/page.ts" => "function fetch(url: string) { return url; }\nexport const load = () => fetch('/api');\n",
];
const COMMENT_TREE: &[(&str, &str)] = fixtures![
    "pristine.toml" => "[[ownership]]\nonly_in = [\"src/http/**\"]\ncalls = [\"fetch\"]\n",
    "src/ui/page.ts" => "// import { fetch as f } from './http';\n/* import { fetch as g } from './http'; */\nconst f = (x: string) => x;\nconst g = (x: string) => x;\nexport const out = f('a') + g('b');\n",
];
const PYPROJECT_TREE: &[(&str, &str)] = fixtures![
    "pyproject.toml" => "[tool.pristine]\n[[tool.pristine.boundaries]]\nfrom = \"src/domain/**\"\nforbid = [\"src/web/**\"]\nreason = \"keep domain pure\"\n",
    "src/web/view.ts" => "export const view = 1;\n",
    "src/domain/model.ts" => "import { view } from '../web/view';\nexport const model = view;\n",
];
#[test]
fn module_matches_exact_roots_and_descendants() {
    assert!(module_matches("requests", "requests"));
    assert!(module_matches("requests.adapters", "requests"));
    assert!(module_matches("requests/adapters", "requests"));
    assert!(!module_matches("requests_extra", "requests"));
}
#[test]
fn python_calls_resolve_import_aliases() {
    let calls =
        python_calls("import sqlite3 as sq\nfrom pkg import connect as c\nCONN = sq.connect('x')\nOTHER = c()\n");
    assert!(calls.iter().any(|(raw, resolved, bound, line)| {
        raw == "sq.connect" && resolved == "sqlite3.connect" && *bound && *line == 3
    }));
    assert!(
        calls
            .iter()
            .any(|(raw, resolved, bound, line)| { raw == "c" && resolved == "pkg.connect" && *bound && *line == 4 })
    );
}
#[test]
fn script_calls_ignore_noise_and_follow_named_import_aliases() {
    let calls = script_calls(
        "// fetch('commented')\nconst s = \"fetch('string')\";\nfunction local(url: string) { return url; }\nlocal('a');\n",
    );
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "local");
    assert_eq!(calls[0].3, 4);
    let calls = script_calls("import { fetchData as load } from './api';\nload('/a');\n");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "load");
    assert_eq!(calls[0].1, "fetchData");
    assert!(calls[0].2);
}
#[test]
fn enforces_ownership_imports_and_calls_in_python_and_typescript() {
    let findings = check_contract_tree(
        "dep7-ownership",
        OWNERSHIP_TREE,
        &["src/db/repo.py", "src/app.py", "src/http/client.ts", "src/ui/page.ts"],
    );
    expect_errors(
        &findings,
        CHECK_ID,
        &[("src/app.py", 1), ("src/app.py", 2), ("src/ui/page.ts", 2)],
    );
    assert!(message_contains(&findings, 0, "ownership violation: import 'sqlite3'"));
    assert!(message_contains(
        &findings,
        1,
        "ownership violation: call 'sqlite3.connect'"
    ));
}
#[test]
fn handles_comments_invalid_contracts_and_pyproject_boundaries() {
    let findings = check_contract_tree("dep7-comments", COMMENT_TREE, &["src/ui/page.ts"]);
    expect_errors(&findings, CHECK_ID, &[]);
    let findings = check_contract_tree(
        "dep7-invalid",
        fixtures![
            "pristine.toml" => "unknown_option = [\"oops\"]\n",
            "app.py" => "value = 1\n",
        ],
        &["app.py"],
    );
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].line, 1);
    assert_eq!(findings[0].severity, Severity::Error);
    assert_eq!(findings[0].kind, crate::reports::findings::FindingKind::Verification);
    assert!(message_contains(&findings, 0, "unknown key in pristine contract"));
    let findings = check_contract_tree("dep7-pyproject", PYPROJECT_TREE, &["src/domain/model.ts"]);
    expect_errors(&findings, CHECK_ID, &[("src/domain/model.ts", 1)]);
    assert!(message_contains(&findings, 0, "keep domain pure"));
}
