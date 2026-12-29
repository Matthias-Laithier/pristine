use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::MutexGuard;

use rustc_hash::FxHashMap;

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::reports::findings::{Finding, FindingKind};

pub const SETTLE_BODY: &str = "    total = 0\n    for line in order.lines:\n        if line.refunded:\n            continue\n        total += line.amount\n    order.total = total\n    return total\n";
pub const SHORT_BODY: &str =
    "    total = sum(line.amount for line in order.lines)\n    order.total = total\n    return total\n";
pub const SETTLE_INVOICE: &str = "    total = 0\n    for line in invoice.lines:\n        if line.refunded:\n            continue\n        total += line.amount\n    invoice.total = total\n    return total\n";
pub const SETTLE_ORDER: &str = "    subtotal = 0\n    for item in order.lines:\n        if item.refunded:\n            continue\n        subtotal += item.amount\n    order.total = subtotal\n    return subtotal\n";
pub const SCRIPT_BODY: &str =
    "const total = order.total; const tax = total * 2; order.total = total; notify(order); save(order); return tax;";
pub const INVOICE_FN: &str = "export function settleInvoice(invoice) {\n  let total = 0;\n  for (const line of invoice.lines) {\n    if (line.refunded) {\n      continue;\n    }\n    total += line.amount;\n  }\n  invoice.total = total;\n  return total;\n}\n";
pub const ORDER_ARROW: &str = "export const settleOrder = (order) => {\n  let subtotal = 0;\n  for (const item of order.lines) {\n    if (item.refunded) {\n      continue;\n    }\n    subtotal += item.amount;\n  }\n  order.total = subtotal;\n  return subtotal;\n};\n";
pub const READ_ONE: &str = concat!(
    "export async function readOne(filePath: string): Promise<string | null> {\n  try {\n",
    "    const trimmed = (await readFile(filePath, \"utf-8\")).trim();\n",
    "    const payload = { trimmed };\n",
    "    return payload.trimmed.length > 0 ? payload.trimmed : null;\n",
    "  } catch (error) {\n    if (isMissing(error)) {\n      return null;\n    }\n",
    "    throw error;\n  }\n}\n",
);
pub const READ_TWO: &str = concat!(
    "export async function readTwo(targetPath: string): Promise<string | null> {\n  try {\n",
    "    const cleaned = (await readFile(targetPath, \"utf-8\")).trim();\n",
    "    const result = { trimmed: cleaned };\n",
    "    return result.trimmed.length > 0 ? result.trimmed : null;\n",
    "  } catch (err) {\n    if (isMissing(err)) {\n      return null;\n    }\n",
    "    throw err;\n  }\n}\n",
);
pub const TS_USER_A: &str = "// interface Fake { a: string; b: string; c: string }\nexport interface User {\n  readonly id: string;\n  email: string;\n  role:\n    | \"admin\"\n    | \"member\"\n  profile?: {\n    avatar: string;\n    bio: string;\n  };\n  format(): string;\n}\n";
pub const TS_USER_B: &str =
    "export type User = {\n  id: string\n  email: string\n  role: string\n  profile?: Record<string, string>\n}\n";
pub const PY_ORDER_A: &str = "from pydantic import BaseModel\nfrom typing import ClassVar\n\nclass OrderSummary(BaseModel):\n    SCHEMA_VERSION: ClassVar[int] = 1\n    _cache: str = \"\"\n    order_id: str\n    customer_id: str\n    total_cents: int\n    currency: str\n";
pub const PY_ORDER_B: &str = "from dataclasses import dataclass\n\n@dataclass\nclass OrderSummary:\n    order_id: str\n    customer_id: str\n    total_cents: int\n    currency: str\n";

static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub struct TempRepo {
    path: PathBuf,
}

impl TempRepo {
    pub fn new(label: &str) -> Self {
        let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("pristine-clones-{label}-{}-{unique}", std::process::id()));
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

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&self, name: &str, content: &str) {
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

pub fn with_cwd<R>(directory: &Path, operation: impl FnOnce() -> R) -> R {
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

pub fn run_check(check: &PathCheck, files: &[&str]) -> Vec<Finding> {
    let owned: Vec<String> = files.iter().map(|path| (*path).to_string()).collect();
    let outcomes = FxHashMap::default();
    (check.run)(&PathCheckContext {
        files: &owned,
        outcomes: &outcomes,
        graph_files: None,
    })
}

pub fn check_files(check: &PathCheck, label: &str, files: &[(&str, &str)]) -> Vec<Finding> {
    let checked: Vec<&str> = files.iter().map(|(path, _)| *path).collect();
    check_in_repo(check, label, files, &checked)
}

pub fn check_in_repo(check: &PathCheck, label: &str, files: &[(&str, &str)], checked: &[&str]) -> Vec<Finding> {
    let repo = TempRepo::new(label);
    for (name, content) in files {
        repo.write(name, content);
    }
    with_cwd(repo.path(), || run_check(check, checked))
}

pub fn checks_in_repo(checks: &[&PathCheck], label: &str, files: &[(&str, &str)]) -> Vec<Finding> {
    let repo = TempRepo::new(label);
    for (name, content) in files {
        repo.write(name, content);
    }
    let checked: Vec<&str> = files.iter().map(|(path, _)| *path).collect();
    with_cwd(repo.path(), || {
        checks.iter().flat_map(|check| run_check(check, &checked)).collect()
    })
}

pub fn code_findings<'a>(findings: &'a [Finding], check_id: &str) -> Vec<&'a Finding> {
    matching(findings, check_id, FindingKind::Code)
}

pub fn verification<'a>(findings: &'a [Finding], check_id: &str) -> Vec<&'a Finding> {
    matching(findings, check_id, FindingKind::Verification)
}

fn matching<'a>(findings: &'a [Finding], check_id: &str, kind: FindingKind) -> Vec<&'a Finding> {
    findings
        .iter()
        .filter(|finding| finding.check_id == check_id && finding.kind == kind)
        .collect()
}

pub fn only<'a>(findings: &'a [Finding], check_id: &str) -> &'a Finding {
    let found = code_findings(findings, check_id);
    assert_eq!(found.len(), 1, "{findings:?}");
    found[0]
}

pub fn module(name: &str, body: &str) -> String {
    format!("def {name}(order):\n    \"\"\"Settle the order.\"\"\"\n{body}")
}

pub fn indented_body(body: &str) -> String {
    body.lines().map(|line| format!("    {line}\n")).collect()
}

pub fn parametric_module(name: &str, parameter: &str, body: &str, header: &str) -> String {
    format!("{header}def {name}({parameter}):\n    \"\"\"Docstring.\"\"\"\n{body}")
}

pub fn method(owner: &str, name: &str, body: &str) -> String {
    let mut wrapped = format!("class {owner}:\n");
    for line in module(name, body).lines() {
        wrapped.push_str(if line.is_empty() { "\n" } else { "    " });
        if !line.is_empty() {
            wrapped.push_str(line);
            wrapped.push('\n');
        }
    }
    wrapped
}
