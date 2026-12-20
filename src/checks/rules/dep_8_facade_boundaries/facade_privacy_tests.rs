use super::check_facade_boundaries;
use super::definition::CHECK_ID;
use crate::checks::composition::architecture_a::test_support::{check_tree, expect_scoped, fixtures, message_contains};
use crate::reports::findings::Severity;
const PRIVATE_TREE: &[(&str, &str)] = fixtures![
    "pkg/__init__.py" => "",
    "pkg/billing/__init__.py" => "",
    "pkg/billing/_secret.py" => "A = 1\nB = 2\n",
    "pkg/billing/service.py" => "from pkg.billing._secret import A\nX = A\n",
    "pkg/billing/sub/__init__.py" => "",
    "pkg/billing/sub/worker.py" => "from pkg.billing._secret import B\nY = B\n",
    "pkg/orders/__init__.py" => "",
    "pkg/orders/checkout.py" => "from pkg.billing._secret import A, B\nZ = A + B\n",
];
const INTERNAL_TREE: &[(&str, &str)] = fixtures![
    "src/billing/internal/calc.ts" => "export const calc = 1;\n",
    "src/billing/service.ts" => "import { calc } from './internal/calc';\nexport const run = calc;\n",
    "src/orders/bad.ts" => "import { calc } from '../billing/internal/calc';\nexport const bad = calc;\n",
    "src/internal/root_secret.ts" => "export const secret = 2;\n",
    "src/app_feature/bad_root.ts" => "import { secret } from '../internal/root_secret';\nexport const s = secret;\n",
    "tests/billing.test.ts" => "import { calc } from '../src/billing/internal/calc';\nexport const t = calc;\n",
];
const KEYS_TREE: &[(&str, &str)] = fixtures![
    "pkg/__init__.py" => "",
    "pkg/billing/__init__.py" => "from pkg.billing.service import charge\n__all__ = ['charge']\n",
    "pkg/billing/service.py" => "def charge() -> int:\n    return 1\n",
    "pkg/billing/secret_py.py" => "VAL = 2\n",
    "pkg/billing/index.ts" => "export { pay } from './pay';\n",
    "pkg/billing/pay.ts" => "export const pay = 1;\n",
    "pkg/billing/secret_ts.ts" => "export const s = 2;\n",
    "pkg/orders/bad.py" => "from pkg.billing.secret_py import VAL\nX = VAL\n",
    "pkg/orders/bad.ts" => "import { s } from '../billing/secret_ts';\nexport const y = s;\n",
];
#[test]
fn flags_cross_directory_private_underscore_imports_and_deduplicates() {
    let findings = check_tree("dep8-private", PRIVATE_TREE, check_facade_boundaries);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "pkg/orders/checkout.py");
    assert_eq!(findings[0].line, 1);
    assert!(message_contains(
        &findings,
        0,
        "imports private internal module 'pkg/billing/_secret.py'"
    ));
}
#[test]
fn flags_internal_imports_and_keys_python_and_script_facades_independently() {
    for (label, tree, expected) in [
        (
            "dep8-internal",
            INTERNAL_TREE,
            &[
                ("src/app_feature/bad_root.ts", Severity::Error),
                ("src/orders/bad.ts", Severity::Error),
            ][..],
        ),
        (
            "dep8-keys",
            KEYS_TREE,
            &[
                ("pkg/orders/bad.py", Severity::Error),
                ("pkg/orders/bad.ts", Severity::Error),
            ][..],
        ),
    ] {
        let findings = check_tree(label, tree, check_facade_boundaries);
        expect_scoped(&findings, CHECK_ID, expected);
    }
}
