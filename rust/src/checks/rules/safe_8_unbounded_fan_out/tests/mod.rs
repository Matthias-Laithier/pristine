use super::check_unbounded_fan_out;
use crate::checks::boundaries::execution_a::common;
use crate::reports::findings::Finding;
use crate::reports::findings::Severity::Warning;
use crate::syntax::Language;

const FAN_OUT: &str = "import asyncio\n\n\nasync def fetch_invoices(client):\n    invoice_ids = await client.list_invoice_ids()\n    return await asyncio.gather(*(client.fetch_invoice(invoice_id) for invoice_id in invoice_ids))\n";
const BOUNDED: &str = include_str!("fixtures/tests_BOUNDED_FAN_OUTS.txt");
const UNBOUNDED: &str = include_str!("fixtures/tests_UNBOUNDED_FAN_OUTS.txt");
const LIMITED: &str = include_str!("fixtures/tests_LIMITED_FAN_OUTS.txt");
const UNRELATED: &str = include_str!("fixtures/work_that_holds_a_semaphore_or_limiter_is_not_reported_unrelated.txt");
const COMPREHENSIONS: &str = include_str!("fixtures/task_comprehensions_require_a_concurrency_limit_source.txt");
const SHADOWED: &str = include_str!("fixtures/shadowed_promises_and_parameter_collections_are_not_defects_source.txt");

fn python(path: &str, source: &str) -> Vec<Finding> {
    common::run_python(check_unbounded_fan_out, path, source)
}

fn script(stem: &str, extension: &str, source: &str) -> Vec<Finding> {
    common::run_script(check_unbounded_fan_out, stem, extension, source)
}

#[test]
fn python_fan_outs_over_external_loads_are_reported() {
    common::assert_lines(&python("invoices.py", UNBOUNDED), [8, 13, 17, 23, 33, 37], Warning);
    assert!(python("invoices.py", BOUNDED).is_empty());
    let found = python("invoices.py", FAN_OUT);
    common::assert_lines(&found, [6], Warning);
    assert_eq!(
        found[0].message,
        "'asyncio.gather' fans out over 'invoice_ids' with no concurrency bound; run it through an asyncio.Semaphore or a bounded pool, or iterate a collection with a named fixed bound"
    );
}

#[test]
fn python_tests_workflows_and_limited_work_are_exempt() {
    assert!(python("tests/test_invoices.py", FAN_OUT).is_empty());
    assert!(python("invoices.py", &format!("from temporalio import workflow\n{FAN_OUT}")).is_empty());
    assert!(python("invoices.py", LIMITED).is_empty());
    assert_eq!(common::line_numbers(&python("invoices.py", UNRELATED)), [9]);
}

#[test]
fn task_comprehensions_require_a_concurrency_limit() {
    let found = python(
        "summaries.py",
        &COMPREHENSIONS.replace("{coroutine}", "summarizer.summarize"),
    );
    assert_eq!(common::line_numbers(&found), [13]);
    let bounded = COMPREHENSIONS.replace("{coroutine}", "summarize_within_limit");
    assert!(python("summaries.py", &bounded).is_empty());
}

#[test]
fn loaded_script_collections_fan_out_in_every_script_language() {
    let source = "import { loadItems } from './services/items';\nasync function refresh() {\n  const items = await loadItems();\n  return Promise.all(items.map(async item => await save(item)));\n}\n";
    for extension in ["js", "ts", "tsx"] {
        assert_eq!(
            common::lines(&script("application", extension, source)),
            [(4, Warning)],
            "{extension}"
        );
    }
}

#[test]
fn unknown_bounded_and_unawaited_script_loads_are_not_defects() {
    for load in [
        "await localItems()",
        "[1, 2]",
        "await loadItems({ limit: 5 })",
        "await loadItems(5)",
        "await loadItems().then(extract)",
    ] {
        let source = format!(
            "import {{ loadItems }} from './services/items';\nasync function refresh() {{\n  const items = {load};\n  return Promise.all(items.map(async item => await save(item)));\n}}\n"
        );
        assert!(script("application", "ts", &source).is_empty(), "{load}");
    }
    for body in [
        "return Promise.all(items.map(item => save(item)));",
        "return Promise.all(items.map(async item => item.name));",
        "items = [1, 2]; return Promise.all(items.map(async item => await save(item)));",
        "return Promise.all(items.slice(0, 5).map(async item => await save(item)));",
    ] {
        let source = format!(
            "import {{ loadItems }} from './services/items';\nasync function refresh() {{\n  let items = await loadItems();\n  {body}\n}}\n"
        );
        assert!(script("application", "ts", &source).is_empty(), "{body}");
    }
}

#[test]
fn script_limiters_tests_and_workflows_are_exempt() {
    let plain = "import { loadItems } from './services/items';\nasync function refresh() {\n  const items = await loadItems();\n  return Promise.all(items.map(async item => await save(item)));\n}\n";
    assert_eq!(script("application", "ts", plain).len(), 1);
    let workflow = "import { loadItems } from './services/items';\nimport { proxyActivities } from '@temporalio/workflow';\nasync function refresh() {\n  const items = await loadItems();\n  return Promise.all(items.map(async item => await save(item)));\n}\n";
    assert!(script("application", "ts", workflow).is_empty());
    assert!(check_unbounded_fan_out(&common::parse("tests/application.ts", Language::TypeScript, workflow)).is_empty());
    for (work, expected) in [("limit(() => save(item))", 0), ("save(item)", 1)] {
        let source = format!(
            "import {{ loadItems }} from './services/items';\nimport pLimit from 'p-limit';\nconst limit = pLimit(4);\nasync function refresh() {{\n  const items = await loadItems();\n  return Promise.all(items.map(async item => await {work}));\n}}\n"
        );
        assert_eq!(script("application", "ts", &source).len(), expected, "{work}");
    }
    assert!(script("application", "ts", SHADOWED).is_empty());
}
