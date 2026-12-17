//! End-to-end tests for the STR-10, STR-22, and STR-23 path checks.
//!
//! Each test builds a real git repository so repository expansion, manifest
//! roots, and contracts behave exactly like production.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::MutexGuard;

use rustc_hash::FxHashMap;

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::reports::findings::{Finding, FindingKind, Severity};

use super::duplicate_types;
use super::function_clones;
use super::script_clone;
use super::structural_clones;

static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct TempRepo {
    path: PathBuf,
}

impl TempRepo {
    fn new(label: &str) -> Self {
        let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("pristine-clones-check-{label}-{}-{unique}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp repo");
        let status = Command::new("git")
            .arg("-C")
            .arg(&path)
            .args(["init", "--quiet"])
            .status()
            .expect("git init");
        assert!(status.success(), "git init failed");
        Self {
            path: fs::canonicalize(&path).unwrap_or(path),
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn write(&self, name: &str, content: &str) {
        let target = self.path.join(name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("create fixture parent");
        }
        fs::write(target, content).expect("write fixture");
    }
}

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn with_cwd<R>(directory: &Path, operation: impl FnOnce() -> R) -> R {
    struct Restore {
        previous: PathBuf,
        _guard: MutexGuard<'static, ()>,
    }

    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.previous);
        }
    }

    let guard = crate::TEST_CWD_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let previous = std::env::current_dir().expect("read current directory");
    std::env::set_current_dir(directory).expect("change current directory");
    let restore = Restore {
        previous,
        _guard: guard,
    };
    let outcome = operation();
    drop(restore);
    outcome
}

fn run_check(check: &PathCheck, files: &[&str]) -> Vec<Finding> {
    let owned: Vec<String> = files.iter().map(|path| (*path).to_string()).collect();
    let outcomes: FxHashMap<String, crate::reports::outcomes::Outcome> = FxHashMap::default();
    let context = PathCheckContext {
        files: &owned,
        outcomes: &outcomes,
        graph_files: None,
    };
    (check.run)(&context)
}

fn warnings<'a>(findings: &'a [Finding], check_id: &str) -> Vec<&'a Finding> {
    findings
        .iter()
        .filter(|finding| finding.check_id == check_id && finding.kind == FindingKind::Code)
        .collect()
}

fn verification<'a>(findings: &'a [Finding], check_id: &str) -> Vec<&'a Finding> {
    findings
        .iter()
        .filter(|finding| finding.check_id == check_id && finding.kind == FindingKind::Verification)
        .collect()
}

const SETTLE_BODY: &str = "    total = 0\n    for line in order.lines:\n        if line.refunded:\n            continue\n        total += line.amount\n    order.total = total\n    return total\n";
const SHORT_BODY: &str =
    "    total = sum(line.amount for line in order.lines)\n    order.total = total\n    return total\n";

fn module(name: &str, body: &str, header: &str) -> String {
    format!("{header}def {name}(order):\n    \"\"\"Settle the order.\"\"\"\n{body}")
}

fn method(owner: &str, name: &str, body: &str) -> String {
    let inner = module(name, body, "");
    let mut wrapped = format!("class {owner}:\n");
    for line in inner.lines() {
        if line.is_empty() {
            wrapped.push('\n');
        } else {
            wrapped.push_str("    ");
            wrapped.push_str(line);
            wrapped.push('\n');
        }
    }
    wrapped
}

// ---------------------------------------------------------------------------
// STR-10
// ---------------------------------------------------------------------------

#[test]
fn str10_reports_a_clone_group_once_on_its_first_path() {
    let repo = TempRepo::new("str10-group");
    repo.write("billing/invoices.py", &module("settle_invoice", SETTLE_BODY, ""));
    repo.write(
        "billing/orders.py",
        &format!("import json\n\n\n{}", module("settle_order", SETTLE_BODY, "")),
    );
    repo.write("shop/checkout.py", &method("Checkout", "settle", SETTLE_BODY));
    let findings = with_cwd(repo.path(), || {
        run_check(
            &function_clones::CHECK,
            &["billing/invoices.py", "billing/orders.py", "shop/checkout.py"],
        )
    });
    let found = warnings(&findings, "STR-10");
    assert_eq!(found.len(), 1, "{findings:?}");
    assert_eq!(found[0].path, "billing/invoices.py");
    assert_eq!(found[0].line, 1);
    assert_eq!(found[0].severity, Severity::Warning);
    assert_eq!(
        found[0].message,
        format!(
            "function settle_invoice has the same body as settle_order at billing/orders.py:4, settle at shop/checkout.py:2; {}",
            function_clones::EXTRACTION_ADVICE
        )
    );
}

#[test]
fn str10_exempts_short_renamed_and_ignored_locations() {
    let cases: &[(&str, &str, &str, &str)] = &[
        ("short", "invoices.py", SHORT_BODY, "orders.py"),
        ("test-file", "invoices.py", SETTLE_BODY, "tests/test_orders.py"),
        ("migration", "invoices.py", SETTLE_BODY, "migrations/0002.py"),
        ("template", "invoices.py", SETTLE_BODY, "template/orders.py"),
    ];
    for (label, first, body, second) in cases {
        let repo = TempRepo::new(&format!("str10-{label}"));
        repo.write(first, &module("settle_invoice", body, ""));
        repo.write(second, &module("settle_order", body, ""));
        let findings = with_cwd(repo.path(), || run_check(&function_clones::CHECK, &[first, second]));
        assert!(warnings(&findings, "STR-10").is_empty(), "{label}: {findings:?}");
    }

    let renamed = SETTLE_BODY.replace("total", "amount_due");
    let repo = TempRepo::new("str10-renamed");
    repo.write("invoices.py", &module("settle_invoice", SETTLE_BODY, ""));
    repo.write("orders.py", &module("settle_order", &renamed, ""));
    let findings = with_cwd(repo.path(), || {
        run_check(&function_clones::CHECK, &["invoices.py", "orders.py"])
    });
    assert!(warnings(&findings, "STR-10").is_empty());

    let repo = TempRepo::new("str10-generated");
    repo.write("invoices.py", &module("settle_invoice", SETTLE_BODY, ""));
    repo.write(
        "orders.py",
        &module("settle_order", SETTLE_BODY, "# @generated by protoc\n"),
    );
    let findings = with_cwd(repo.path(), || {
        run_check(&function_clones::CHECK, &["invoices.py", "orders.py"])
    });
    assert!(warnings(&findings, "STR-10").is_empty());

    let repo = TempRepo::new("str10-protocol");
    repo.write(
        "invoices.py",
        &format!(
            "class Settler(Protocol):\n{}",
            module("settle", SETTLE_BODY, "")
                .lines()
                .map(|line| format!("    {line}\n"))
                .collect::<String>()
        ),
    );
    repo.write(
        "orders.py",
        &format!(
            "class Ledger(Protocol):\n{}",
            module("settle", SETTLE_BODY, "")
                .lines()
                .map(|line| format!("    {line}\n"))
                .collect::<String>()
        ),
    );
    let findings = with_cwd(repo.path(), || {
        run_check(&function_clones::CHECK, &["invoices.py", "orders.py"])
    });
    assert!(warnings(&findings, "STR-10").is_empty());
}

#[test]
fn str10_counts_nested_statements_from_six() {
    let body = "    if order.open:\n        order.close()\n        order.notify()\n    else:\n        order.audit()\n    log(order)\n";
    for (closing, expected) in [("", 0usize), ("    order.save()\n", 1usize)] {
        let repo = TempRepo::new("str10-threshold");
        let source = format!("{body}{closing}");
        repo.write("invoices.py", &module("close", &source, ""));
        repo.write("orders.py", &module("finish", &source, ""));
        let findings = with_cwd(repo.path(), || {
            run_check(&function_clones::CHECK, &["invoices.py", "orders.py"])
        });
        assert_eq!(warnings(&findings, "STR-10").len(), expected);
    }
}

#[test]
fn str10_checked_file_is_compared_with_the_whole_repository() {
    let repo = TempRepo::new("str10-scope");
    repo.write("app/invoices.py", &module("settle_invoice", SETTLE_BODY, ""));
    repo.write(
        "app/orders.py",
        &module(
            "settle_order",
            &SETTLE_BODY.replace("    total = 0\n", "    total = 0  # start\n"),
            "",
        ),
    );
    let findings = with_cwd(repo.path(), || run_check(&function_clones::CHECK, &["app/orders.py"]));
    let found = warnings(&findings, "STR-10");
    assert_eq!(found.len(), 1, "{findings:?}");
    assert_eq!(found[0].path, "app/orders.py");
    assert!(found[0].message.contains("settle_invoice at app/invoices.py:1"));
}

const SCRIPT_BODY: &str =
    "const total = order.total; const tax = total * 2; order.total = total; notify(order); save(order); return tax;";

#[test]
fn str10_script_functions_and_arrows_clone_across_files() {
    for suffix in ["js", "ts", "tsx", "mjs", "mts"] {
        let repo = TempRepo::new("str10-script");
        let first = format!("invoice.{suffix}");
        let second = format!("orders.{suffix}");
        repo.write(&first, &format!("export function settle(order) {{ {SCRIPT_BODY} }}\n"));
        repo.write(
            &second,
            &format!("export const finish = (order) => {{ {SCRIPT_BODY} }};\n"),
        );
        let findings = with_cwd(repo.path(), || run_check(&function_clones::CHECK, &[&first, &second]));
        let found = warnings(&findings, "STR-10");
        assert_eq!(found.len(), 1, "{suffix}: {findings:?}");
        assert_eq!(found[0].path, first);
        assert!(found[0].message.contains(&format!("finish at {second}:1")));
    }
}

#[test]
fn str10_script_requires_exact_syntax_and_reports_recovery_gaps() {
    let base = format!("export function settle(order) {{ {SCRIPT_BODY} }}\n");
    let variants = [
        format!(
            "export const finish = (order) => {{ {} }};\n",
            SCRIPT_BODY.replace("total", "sum")
        ),
        format!("export const finish = (order) => {{ {SCRIPT_BODY} }};\n"),
    ];
    for (index, variant) in variants.iter().enumerate() {
        let repo = TempRepo::new("str10-script-syntax");
        repo.write("invoice.ts", &base);
        repo.write("orders.ts", variant);
        let findings = with_cwd(repo.path(), || {
            run_check(&function_clones::CHECK, &["invoice.ts", "orders.ts"])
        });
        let expected = usize::from(index == 1);
        assert_eq!(warnings(&findings, "STR-10").len(), expected, "case {index}");
    }

    for path in [
        "tests/orders.ts",
        "orders.test.ts",
        "generated/orders.ts",
        "vendor/orders.ts",
        "templates/orders.ts",
    ] {
        let repo = TempRepo::new("str10-script-exempt");
        repo.write("invoice.ts", &base);
        repo.write(
            path,
            &format!("export const finish = (order) => {{ {SCRIPT_BODY} }};\n"),
        );
        let findings = with_cwd(repo.path(), || {
            run_check(&function_clones::CHECK, &["invoice.ts", path])
        });
        assert!(warnings(&findings, "STR-10").is_empty(), "{path}");
    }

    let repo = TempRepo::new("str10-script-broken");
    repo.write("invoice.ts", &base);
    repo.write("broken.ts", "export function broken( { ;\n");
    let findings = with_cwd(repo.path(), || {
        run_check(&function_clones::CHECK, &["invoice.ts", "broken.ts"])
    });
    let gaps = verification(&findings, "STR-10");
    assert_eq!(gaps.len(), 1, "{findings:?}");
    assert_eq!(gaps[0].path, "broken.ts");
    assert_eq!(gaps[0].message, script_clone::SYNTAX_RECOVERY_REASON);
    assert_eq!(gaps[0].severity, Severity::Error);
}

// ---------------------------------------------------------------------------
// STR-22
// ---------------------------------------------------------------------------

const SETTLE_INVOICE: &str = "    total = 0\n    for line in invoice.lines:\n        if line.refunded:\n            continue\n        total += line.amount\n    invoice.total = total\n    return total\n";
const SETTLE_ORDER: &str = "    subtotal = 0\n    for item in order.lines:\n        if item.refunded:\n            continue\n        subtotal += item.amount\n    order.total = subtotal\n    return subtotal\n";

fn parametric_module(name: &str, parameter: &str, body: &str, header: &str) -> String {
    format!("{header}def {name}({parameter}):\n    \"\"\"Docstring.\"\"\"\n{body}")
}

#[test]
fn str22_reports_renamed_logic_once_and_skips_exact_clones() {
    let repo = TempRepo::new("str22-renamed");
    repo.write(
        "billing/invoices.py",
        &parametric_module("settle_invoice", "invoice", SETTLE_INVOICE, ""),
    );
    repo.write(
        "billing/exact_copy.py",
        &parametric_module("settle_invoice_copy", "invoice", SETTLE_INVOICE, ""),
    );
    repo.write(
        "billing/orders.py",
        &format!(
            "import json\n\n\n{}",
            parametric_module("settle_order", "order", SETTLE_ORDER, "")
        ),
    );
    let files = ["billing/invoices.py", "billing/exact_copy.py", "billing/orders.py"];
    let findings = with_cwd(repo.path(), || run_check(&structural_clones::CHECK, &files));
    let found = warnings(&findings, "STR-22");
    assert_eq!(found.len(), 1, "{findings:?}");
    assert_eq!(found[0].path, "billing/exact_copy.py");
    assert_eq!(found[0].line, 1);
    assert!(
        found[0].message.contains("settle_order at billing/orders.py:4"),
        "{}",
        found[0].message
    );
    assert!(
        found[0]
            .message
            .contains("renamed: total->subtotal, line->item, invoice->order"),
        "{}",
        found[0].message
    );
    assert!(!found[0].message.contains("billing/invoices.py"));
    assert!(found[0].message.ends_with(structural_clones::DEFAULT_ADVICE));
}

#[test]
fn str22_exact_only_clones_are_not_double_reported() {
    let repo = TempRepo::new("str22-exact");
    repo.write("a.py", &parametric_module("settle_a", "invoice", SETTLE_INVOICE, ""));
    repo.write("b.py", &parametric_module("settle_b", "invoice", SETTLE_INVOICE, ""));
    let findings = with_cwd(repo.path(), || run_check(&structural_clones::CHECK, &["a.py", "b.py"]));
    assert!(warnings(&findings, "STR-22").is_empty());
}

#[test]
fn str22_detects_flat_eight_statement_bodies_with_witnesses() {
    let seven = "    a = item.a\n    b = item.b\n    c = item.c\n    d = item.d\n    e = item.e\n    f = item.f\n    return a + b + c + d + e + f\n";
    let eight = seven.replace("    return ", "    g = item.g\n    return ");
    let repo = TempRepo::new("str22-flat");
    repo.write("a.py", &parametric_module("build_a", "item", &eight, ""));
    let second = eight.replace("item", "row").replace("a =", "x =").replace("a +", "x +");
    repo.write("b.py", &parametric_module("build_b", "row", &second, ""));
    let findings = with_cwd(repo.path(), || run_check(&structural_clones::CHECK, &["a.py", "b.py"]));
    let found = warnings(&findings, "STR-22");
    assert_eq!(found.len(), 1, "{findings:?}");
    assert!(
        found[0].message.contains("renamed: a->x, item->row"),
        "{}",
        found[0].message
    );

    let repo = TempRepo::new("str22-flat-seven");
    repo.write("a.py", &parametric_module("build_a", "item", seven, ""));
    let second = seven.replace("item", "row");
    repo.write("b.py", &parametric_module("build_b", "row", &second, ""));
    let findings = with_cwd(repo.path(), || run_check(&structural_clones::CHECK, &["a.py", "b.py"]));
    assert!(warnings(&findings, "STR-22").is_empty());
}

#[test]
fn str22_precision_invariants_prevent_false_positives() {
    let short_branch = "    if item.open:\n        item.close()\n        item.notify()\n    return item.id\n";
    let cases: Vec<(&str, String, String)> = vec![
        (
            "short-branch",
            parametric_module("f", "item", short_branch, ""),
            parametric_module("g", "row", &short_branch.replace("item", "row"), ""),
        ),
        (
            "swapped-params",
            "def sub(a, b):\n    if a < 0:\n        return 0\n    diff = a - b\n    log(diff)\n    save(diff)\n    return diff\n".to_string(),
            "def rsub(a, b):\n    if b < 0:\n        return 0\n    diff = b - a\n    log(diff)\n    save(diff)\n    return diff\n".to_string(),
        ),
        (
            "different-attr",
            parametric_module("f", "invoice", SETTLE_INVOICE, ""),
            parametric_module("g", "order", &SETTLE_ORDER.replace(".lines", ".entries"), ""),
        ),
        (
            "local-import",
            "def f(raw):\n    import json\n    if not raw:\n        return None\n    parsed = json.loads(raw)\n    log(parsed)\n    save(parsed)\n    return parsed\n".to_string(),
            "def g(text):\n    import yaml\n    if not text:\n        return None\n    data = yaml.loads(text)\n    log(data)\n    save(data)\n    return data\n".to_string(),
        ),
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
        (
            "protocol",
            format!(
                "class A(Protocol):\n{}",
                parametric_module("f", "invoice", SETTLE_INVOICE, "")
                    .lines()
                    .map(|line| format!("    {line}\n"))
                    .collect::<String>()
            ),
            format!(
                "class B(Protocol):\n{}",
                parametric_module("g", "order", SETTLE_ORDER, "")
                    .lines()
                    .map(|line| format!("    {line}\n"))
                    .collect::<String>()
            ),
        ),
    ];
    for (label, first, second) in cases {
        let repo = TempRepo::new(&format!("str22-{label}"));
        repo.write("a.py", &first);
        repo.write("b.py", &second);
        let findings = with_cwd(repo.path(), || run_check(&structural_clones::CHECK, &["a.py", "b.py"]));
        assert!(warnings(&findings, "STR-22").is_empty(), "{label}: {findings:?}");
    }

    for path in ["tests/test_orders.py", "migrations/0002.py"] {
        let repo = TempRepo::new("str22-exempt-path");
        repo.write("a.py", &parametric_module("f", "invoice", SETTLE_INVOICE, ""));
        repo.write(path, &parametric_module("g", "order", SETTLE_ORDER, ""));
        let findings = with_cwd(repo.path(), || run_check(&structural_clones::CHECK, &["a.py", path]));
        assert!(warnings(&findings, "STR-22").is_empty(), "{path}");
    }

    let repo = TempRepo::new("str22-generated");
    repo.write("a.py", &parametric_module("f", "invoice", SETTLE_INVOICE, ""));
    repo.write(
        "orders.py",
        &parametric_module("g", "order", SETTLE_ORDER, "# @generated\n"),
    );
    let findings = with_cwd(repo.path(), || {
        run_check(&structural_clones::CHECK, &["a.py", "orders.py"])
    });
    assert!(warnings(&findings, "STR-22").is_empty());
}

#[test]
fn str22_single_file_check_honors_isolated_contract() {
    let repo = TempRepo::new("str22-isolated");
    repo.write("pristine.toml", "isolated = [\"features/*\"]\n");
    repo.write(
        "features/billing/invoices.py",
        &parametric_module("settle_invoice", "invoice", SETTLE_INVOICE, ""),
    );
    repo.write(
        "features/shipping/orders.py",
        &parametric_module("settle_order", "order", SETTLE_ORDER, ""),
    );
    let findings = with_cwd(repo.path(), || {
        run_check(
            &structural_clones::CHECK,
            &[
                "pristine.toml",
                "features/billing/invoices.py",
                "features/shipping/orders.py",
            ],
        )
    });
    let all = warnings(&findings, "STR-22");
    assert_eq!(all.len(), 1, "{findings:?}");
    assert!(all[0].message.ends_with(structural_clones::ISOLATED_ADVICE));

    let findings = with_cwd(repo.path(), || {
        run_check(&structural_clones::CHECK, &["features/shipping/orders.py"])
    });
    let scoped = warnings(&findings, "STR-22");
    assert_eq!(scoped.len(), 1, "{findings:?}");
    assert_eq!(scoped[0].path, "features/shipping/orders.py");
    assert!(
        scoped[0]
            .message
            .contains("settle_invoice at features/billing/invoices.py:1")
    );
    assert!(scoped[0].message.contains("lower shared module"));
}

const INVOICE_FN: &str = "export function settleInvoice(invoice) {\n  let total = 0;\n  for (const line of invoice.lines) {\n    if (line.refunded) {\n      continue;\n    }\n    total += line.amount;\n  }\n  invoice.total = total;\n  return total;\n}\n";
const ORDER_ARROW: &str = "export const settleOrder = (order) => {\n  let subtotal = 0;\n  for (const item of order.lines) {\n    if (item.refunded) {\n      continue;\n    }\n    subtotal += item.amount;\n  }\n  order.total = subtotal;\n  return subtotal;\n};\n";

#[test]
fn str22_script_functions_and_arrows_match_structurally() {
    for suffix in ["js", "ts", "tsx", "mjs", "mts"] {
        let repo = TempRepo::new("str22-script");
        let first = format!("invoice.{suffix}");
        let second = format!("orders.{suffix}");
        repo.write(&first, INVOICE_FN);
        repo.write(&second, ORDER_ARROW);
        let findings = with_cwd(repo.path(), || run_check(&structural_clones::CHECK, &[&first, &second]));
        let found = warnings(&findings, "STR-22");
        assert_eq!(found.len(), 1, "{suffix}: {findings:?}");
        assert_eq!(found[0].path, first);
        assert!(found[0].message.contains(&format!("settleOrder at {second}:1")));
        assert!(
            found[0]
                .message
                .contains("renamed: total->subtotal, line->item, invoice->order")
        );
    }

    let read_one = "export async function readOne(filePath: string): Promise<string | null> {\n  try {\n    const trimmed = (await readFile(filePath, \"utf-8\")).trim();\n    const payload = { trimmed };\n    return payload.trimmed.length > 0 ? payload.trimmed : null;\n  } catch (error) {\n    if (isMissing(error)) {\n      return null;\n    }\n    throw error;\n  }\n}\n";
    let read_two = "export async function readTwo(targetPath: string): Promise<string | null> {\n  try {\n    const cleaned = (await readFile(targetPath, \"utf-8\")).trim();\n    const result = { trimmed: cleaned };\n    return result.trimmed.length > 0 ? result.trimmed : null;\n  } catch (err) {\n    if (isMissing(err)) {\n      return null;\n    }\n    throw err;\n  }\n}\n";
    let repo = TempRepo::new("str22-script-catch");
    repo.write("a.ts", read_one);
    repo.write("b.ts", read_two);
    let findings = with_cwd(repo.path(), || run_check(&structural_clones::CHECK, &["a.ts", "b.ts"]));
    let found = warnings(&findings, "STR-22");
    assert_eq!(found.len(), 1, "{findings:?}");
    assert!(found[0].message.contains("error->err"), "{}", found[0].message);
    assert!(found[0].message.contains("filePath->targetPath"));
}

// ---------------------------------------------------------------------------
// STR-23
// ---------------------------------------------------------------------------

const TS_USER_A: &str = "// interface Fake { a: string; b: string; c: string }\nexport interface User {\n  readonly id: string;\n  email: string;\n  role:\n    | \"admin\"\n    | \"member\"\n  profile?: {\n    avatar: string;\n    bio: string;\n  };\n  format(): string;\n}\n";
const TS_USER_B: &str =
    "export type User = {\n  id: string\n  email: string\n  role: string\n  profile?: Record<string, string>\n}\n";
const PY_ORDER_A: &str = "from pydantic import BaseModel\nfrom typing import ClassVar\n\nclass OrderSummary(BaseModel):\n    SCHEMA_VERSION: ClassVar[int] = 1\n    _cache: str = \"\"\n    order_id: str\n    customer_id: str\n    total_cents: int\n    currency: str\n";
const PY_ORDER_B: &str = "from dataclasses import dataclass\n\n@dataclass\nclass OrderSummary:\n    order_id: str\n    customer_id: str\n    total_cents: int\n    currency: str\n";

fn renamed_five(name: &str) -> String {
    format!(
        "from typing import TypedDict\n\nclass {name}(TypedDict):\n    id: str\n    email: str\n    name: str\n    role: str\n    created_at: str\n"
    )
}

#[test]
fn str23_typescript_interface_and_alias_duplicates() {
    let repo = TempRepo::new("str23-ts");
    repo.write("src/a.ts", TS_USER_A);
    repo.write("src/b.tsx", TS_USER_B);
    let findings = with_cwd(repo.path(), || {
        run_check(&duplicate_types::CHECK, &["src/a.ts", "src/b.tsx"])
    });
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].path, "src/a.ts");
    assert_eq!(findings[0].line, 2);
    assert_eq!(findings[0].severity, Severity::Warning);
    assert!(findings[0].message.contains("type User duplicates User at src/b.tsx:1"));
}

#[test]
fn str23_python_models_duplicate_by_name_and_by_fields() {
    let repo = TempRepo::new("str23-py");
    repo.write("billing/models.py", PY_ORDER_A);
    repo.write("checkout/models.py", PY_ORDER_B);
    repo.write("accounts/record.py", &renamed_five("UserRecord"));
    repo.write("accounts/dto.py", &renamed_five("UserDTO"));
    let files = [
        "billing/models.py",
        "checkout/models.py",
        "accounts/record.py",
        "accounts/dto.py",
    ];
    let findings = with_cwd(repo.path(), || run_check(&duplicate_types::CHECK, &files));
    assert_eq!(findings.len(), 2, "{findings:?}");
    assert_eq!(findings[0].path, "accounts/dto.py");
    assert_eq!(findings[0].line, 3);
    assert!(findings[0].message.contains("UserRecord at accounts/record.py:3"));
    assert_eq!(findings[1].path, "billing/models.py");
    assert_eq!(findings[1].line, 4);
    assert!(findings[1].message.contains("OrderSummary at checkout/models.py:4"));
}

#[test]
fn str23_renamed_four_field_and_low_jaccard_are_exempt() {
    let renamed = "export interface {name} {{\n  id: string;\n  email: string;\n  name: string;\n  role: string;\n}}\n";
    let repo = TempRepo::new("str23-exempt");
    repo.write("src/a.ts", &renamed.replace("{name}", "AlphaModel"));
    repo.write("src/b.ts", &renamed.replace("{name}", "BetaModel"));
    repo.write(
        "src/c.ts",
        "export interface Account { id: string; email: string; plan: string; }\n",
    );
    repo.write(
        "src/d.ts",
        "export interface Account { id: string; balance: number; currency: string; }\n",
    );
    repo.write("src/e.ts", "export interface Tiny { id: string; name: string; }\n");
    repo.write("src/f.ts", "export interface Tiny { id: string; name: string; }\n");
    let files = ["src/a.ts", "src/b.ts", "src/c.ts", "src/d.ts", "src/e.ts", "src/f.ts"];
    let findings = with_cwd(repo.path(), || run_check(&duplicate_types::CHECK, &files));
    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn str23_generic_names_are_exempt() {
    let body = "  id: string;\n  label: string;\n  active: boolean;\n";
    let names = [
        "ButtonProps",
        "AppState",
        "AuthContext",
        "ClientOptions",
        "ServerConfig",
        "Payload",
        "Response",
        "OrderPayload",
    ];
    let mut first = String::new();
    let mut second = String::new();
    for name in names {
        first.push_str(&format!("export interface {name} {{\n{body}}}\n"));
        second.push_str(&format!("export interface {name} {{\n{body}}}\n"));
    }
    let repo = TempRepo::new("str23-generic");
    repo.write("src/a.ts", &first);
    repo.write("src/b.ts", &second);
    let findings = with_cwd(repo.path(), || {
        run_check(&duplicate_types::CHECK, &["src/a.ts", "src/b.ts"])
    });
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(findings[0].message.contains("OrderPayload"));
}

#[test]
fn str23_exempt_paths_declarations_and_generated_headers() {
    let repo = TempRepo::new("str23-paths");
    for path in [
        "src/user.ts",
        "src/user.d.ts",
        "src/user.test.ts",
        "tests/user.ts",
        "migrations/user.ts",
        "generated/user.ts",
        "stories/user.ts",
        "fixtures/user.ts",
        "examples/user.ts",
        "scripts/user.ts",
        "src/plain.js",
    ] {
        repo.write(path, TS_USER_B);
    }
    repo.write("src/auto.ts", &format!("// @generated\n{TS_USER_B}"));
    let files: Vec<&str> = vec![
        "src/user.ts",
        "src/user.d.ts",
        "src/user.test.ts",
        "tests/user.ts",
        "migrations/user.ts",
        "generated/user.ts",
        "stories/user.ts",
        "fixtures/user.ts",
        "examples/user.ts",
        "scripts/user.ts",
        "src/plain.js",
        "src/auto.ts",
    ];
    let findings = with_cwd(repo.path(), || run_check(&duplicate_types::CHECK, &files));
    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn str23_inheritance_manifest_roots_and_isolated_features_are_exempt() {
    let repo = TempRepo::new("str23-boundaries");
    repo.write("pristine.toml", "isolated = [\"features/*\"]\n");
    repo.write("features/alpha/model.ts", TS_USER_B);
    repo.write("features/beta/model.ts", TS_USER_B);
    repo.write(
        "src/ext_a.ts",
        "export interface Invoice extends BaseA {\n  id: string;\n  total: number;\n  paid: boolean;\n}\n",
    );
    repo.write(
        "src/ext_b.ts",
        "export interface Invoice extends BaseB {\n  id: string;\n  total: number;\n  paid: boolean;\n}\n",
    );
    repo.write("svc_a/pyproject.toml", "[project]\nname = 'a'\n");
    repo.write("svc_a/order.py", PY_ORDER_A);
    repo.write("svc_b/pyproject.toml", "[project]\nname = 'b'\n");
    repo.write("svc_b/order.py", PY_ORDER_B);
    let files = [
        "pristine.toml",
        "features/alpha/model.ts",
        "features/beta/model.ts",
        "src/ext_a.ts",
        "src/ext_b.ts",
        "svc_a/pyproject.toml",
        "svc_a/order.py",
        "svc_b/pyproject.toml",
        "svc_b/order.py",
    ];
    let findings = with_cwd(repo.path(), || run_check(&duplicate_types::CHECK, &files));
    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn str23_reports_once_per_group_and_respects_checked_scope() {
    let repo = TempRepo::new("str23-scope");
    repo.write("src/a.ts", TS_USER_B);
    repo.write("src/b.ts", TS_USER_B);
    repo.write("src/c.ts", TS_USER_B);
    repo.write("src/other.ts", "export const VERSION = 1;\n");
    let findings = with_cwd(repo.path(), || {
        run_check(&duplicate_types::CHECK, &["src/c.ts", "src/a.ts", "src/b.ts"])
    });
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].path, "src/a.ts");
    assert!(findings[0].message.contains("User at src/b.ts:1, User at src/c.ts:1"));

    let scoped = with_cwd(repo.path(), || run_check(&duplicate_types::CHECK, &["src/b.ts"]));
    assert_eq!(scoped.len(), 1, "{scoped:?}");
    assert_eq!(scoped[0].path, "src/b.ts");
    assert!(scoped[0].message.contains("User at src/a.ts:1, User at src/c.ts:1"));

    let empty = with_cwd(repo.path(), || run_check(&duplicate_types::CHECK, &["src/other.ts"]));
    assert!(empty.is_empty());
}

// ---------------------------------------------------------------------------
// STR-10 / STR-22 modern JS/TS syntax compatibility
// ---------------------------------------------------------------------------

#[test]
fn str10_and_str22_modern_ts_and_tsx_constructs_produce_no_verification_findings() {
    let repo = TempRepo::new("modern-scripts");
    repo.write(
        "types.ts",
        "export type * from \"./other\";\nexport type * as NS from \"./ns\";\n",
    );
    repo.write(
        "app.test.tsx",
        "import { vi, test, expect } from \"vitest\";\nvi.mock(\"react\", async (importOriginal) => ({ ...(await importOriginal<typeof import(\"react\")>()) }));\ntest(\"renders\", () => { expect(1 + 1).toBe(2); });\n",
    );
    repo.write(
        "nav.tsx",
        "export function Nav() { return <a href=\"/admin?tab=runs&workflow=sync\">Sync</a>; }\n",
    );
    let files = ["types.ts", "app.test.tsx", "nav.tsx"];
    let findings = with_cwd(repo.path(), || {
        let mut findings = run_check(&function_clones::CHECK, &files);
        findings.extend(run_check(&structural_clones::CHECK, &files));
        findings
    });
    assert!(verification(&findings, "STR-10").is_empty(), "{findings:?}");
    assert!(verification(&findings, "STR-22").is_empty(), "{findings:?}");
}
