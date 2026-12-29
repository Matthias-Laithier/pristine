use rustc_hash::FxHashMap;

use crate::checks::core::clones_and_types::tests::support::{
    INVOICE_FN, ORDER_ARROW, READ_ONE, READ_TWO, SETTLE_INVOICE, SETTLE_ORDER, check_files, check_in_repo,
    code_findings, only, parametric_module,
};
use crate::checks::core::clones_and_types::{DEFAULT_ADVICE, ISOLATED_ADVICE};
use crate::checks::definitions::PathCheckContext;

use super::{CHECK, run_structural_clones};

fn settle(name: &str, parameter: &str, body: &str) -> String {
    parametric_module(name, parameter, body, "")
}

fn unmatched(pairs: &[(&str, String, String)]) -> Vec<String> {
    pairs
        .iter()
        .filter_map(|(label, first, second)| {
            let findings = check_files(&CHECK, &format!("str22-{label}"), &[("a.py", first), ("b.py", second)]);
            (!code_findings(&findings, "STR-22").is_empty()).then(|| format!("{label}: {findings:?}"))
        })
        .collect()
}

#[test]
fn skips_empty_or_exempt_inputs() {
    let files = vec!["tests/test_billing.py".to_string(), "notes.md".to_string()];
    let outcomes = FxHashMap::default();
    let findings = run_structural_clones(&PathCheckContext {
        files: &files,
        outcomes: &outcomes,
        graph_files: None,
    });
    assert!(findings.is_empty());
}

#[test]
fn reports_renamed_logic_once_and_skips_exact_clones() {
    let invoice = settle("settle_invoice", "invoice", SETTLE_INVOICE);
    let copy = settle("settle_invoice_copy", "invoice", SETTLE_INVOICE);
    let order = settle("settle_order", "order", SETTLE_ORDER);
    let findings = check_files(
        &CHECK,
        "str22-renamed",
        &[
            ("billing/invoices.py", &invoice),
            ("billing/exact_copy.py", &copy),
            ("billing/orders.py", &order),
        ],
    );
    let found = only(&findings, "STR-22");
    assert_eq!(found.path, "billing/exact_copy.py");
    assert_eq!(found.line, 1);
    assert!(found.message.contains("settle_order at billing/orders.py:1"));
    assert!(
        found
            .message
            .contains("renamed: total->subtotal, line->item, invoice->order")
    );
    assert!(!found.message.contains("billing/invoices.py"));
    assert!(found.message.ends_with(DEFAULT_ADVICE));
}

#[test]
fn exact_only_clones_are_not_double_reported() {
    let pairs = [(
        "exact",
        settle("settle_a", "invoice", SETTLE_INVOICE),
        settle("settle_b", "invoice", SETTLE_INVOICE),
    )];
    assert!(unmatched(&pairs).is_empty());
}

#[test]
fn detects_flat_eight_statement_bodies_with_witnesses() {
    let seven = "    a = item.a\n    b = item.b\n    c = item.c\n    d = item.d\n    e = item.e\n    f = item.f\n    return a + b + c + d + e + f\n";
    let eight = seven.replace("    return ", "    g = item.g\n    return ");
    let second = eight.replace("item", "row").replace("a =", "x =").replace("a +", "x +");
    let first = parametric_module("build_a", "item", &eight, "");
    let other = parametric_module("build_b", "row", &second, "");
    let findings = check_files(&CHECK, "str22-flat", &[("a.py", &first), ("b.py", &other)]);
    let found = only(&findings, "STR-22");
    assert!(found.message.contains("renamed: a->x, item->row"));
    let pairs = [(
        "flat-seven",
        parametric_module("build_a", "item", seven, ""),
        parametric_module("build_b", "row", &seven.replace("item", "row"), ""),
    )];
    assert!(unmatched(&pairs).is_empty());
}

#[test]
fn branch_and_attribute_differences_are_not_clones() {
    let short = "    if item.open:\n        item.close()\n        item.notify()\n    return item.id\n";
    let pairs = [
        (
            "short-branch",
            parametric_module("f", "item", short, ""),
            parametric_module("g", "row", &short.replace("item", "row"), ""),
        ),
        (
            "different-attr",
            parametric_module("f", "invoice", SETTLE_INVOICE, ""),
            parametric_module("g", "order", &SETTLE_ORDER.replace(".lines", ".entries"), ""),
        ),
    ];
    assert!(unmatched(&pairs).is_empty());
}

#[test]
fn imports_async_and_overloads_prevent_matches() {
    let read = "def f(raw):\n    import json\n    if not raw:\n        return None\n    parsed = json.loads(raw)\n    log(parsed)\n    save(parsed)\n    return parsed\n";
    let load = "def g(text):\n    import yaml\n    if not text:\n        return None\n    data = yaml.loads(text)\n    log(data)\n    save(data)\n    return data\n";
    let pairs = [
        ("local-import", read.to_string(), load.to_string()),
        (
            "async-vs-sync",
            format!("async {}", parametric_module("f", "invoice", SETTLE_INVOICE, "")),
            parametric_module("g", "order", SETTLE_ORDER, ""),
        ),
        (
            "overload",
            parametric_module("f", "invoice", SETTLE_INVOICE, "@overload\n"),
            parametric_module("g", "order", SETTLE_ORDER, "@typing.overload\n"),
        ),
    ];
    assert!(unmatched(&pairs).is_empty());
}

#[test]
fn exempt_paths_are_never_reported() {
    for path in ["tests/test_orders.py", "migrations/0002.py"] {
        let first = parametric_module("f", "invoice", SETTLE_INVOICE, "");
        let second = parametric_module("g", "order", SETTLE_ORDER, "");
        let findings = check_files(&CHECK, "str22-exempt-path", &[("a.py", &first), (path, &second)]);
        assert!(code_findings(&findings, "STR-22").is_empty(), "{path}");
    }
}

#[test]
fn single_file_check_honors_isolated_contract() {
    let manifest = ("pristine.toml", "isolated = [\"features/*\"]\n".to_string());
    let invoices = (
        "features/billing/invoices.py",
        settle("settle_invoice", "invoice", SETTLE_INVOICE),
    );
    let orders = (
        "features/shipping/orders.py",
        settle("settle_order", "order", SETTLE_ORDER),
    );
    let files = [manifest, invoices, orders];
    let fixtures: Vec<(&str, &str)> = files.iter().map(|(path, text)| (*path, text.as_str())).collect();
    let findings = check_files(&CHECK, "str22-isolated", &fixtures);
    let all = code_findings(&findings, "STR-22");
    assert_eq!(all.len(), 1, "{findings:?}");
    assert!(all[0].message.ends_with(ISOLATED_ADVICE));
    let scoped = check_in_repo(
        &CHECK,
        "str22-isolated-single",
        &fixtures,
        &["features/shipping/orders.py"],
    );
    let found = only(&scoped, "STR-22");
    assert_eq!(found.path, "features/shipping/orders.py");
    assert!(
        found
            .message
            .contains("settle_invoice at features/billing/invoices.py:1")
    );
}

#[test]
fn script_functions_and_arrows_match_structurally() {
    for suffix in ["js", "ts", "tsx", "mjs", "mts"] {
        let first = format!("invoice.{suffix}");
        let second = format!("orders.{suffix}");
        let findings = check_files(&CHECK, "str22-script", &[(&first, INVOICE_FN), (&second, ORDER_ARROW)]);
        let found = only(&findings, "STR-22");
        assert_eq!(found.path, first, "{suffix}");
        assert!(found.message.contains(&format!("settleOrder at {second}:1")));
        assert!(
            found
                .message
                .contains("renamed: total->subtotal, line->item, invoice->order")
        );
    }
    let findings = check_files(&CHECK, "script-catch", &[("a.ts", READ_ONE), ("b.ts", READ_TWO)]);
    let found = only(&findings, "STR-22");
    assert!(found.message.contains("error->err"));
    assert!(found.message.contains("filePath->targetPath"));
}
