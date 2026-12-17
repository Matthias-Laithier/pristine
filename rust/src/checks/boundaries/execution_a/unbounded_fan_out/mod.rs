//! SAFE-8: concurrent fan-out without a concurrency bound.

mod collections;
mod limiters;
mod scripts;

use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::common::{self, Bindings, compact};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::calls_of;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{COMPREHENSION_KINDS, Language, NESTED_SCOPE_KINDS, ParsedFile, line_of, named_children};

use collections::{loop_variables, unbounded_collection};
use limiters::{Limiters, holds_limiter, is_bounded_work, limiters_of};

const CHECK_ID: &str = "SAFE-8";
const PYTHON_REQUIRED_TEXT: &[&str] = &["gather", "TaskGroup", "create_task_group"];
const SCRIPT_REQUIRED_TEXT: &[&str] = &["Promise", "all", "map", "async", "await"];
const TASK_GROUPS: &[&str] = &["asyncio.TaskGroup", "anyio.create_task_group"];
const SPAWN_METHODS: &[&str] = &["create_task", "start_soon"];
const FIX: &str =
    "run it through an asyncio.Semaphore or a bounded pool, or iterate a collection with a named fixed bound";

static DURABLE_WORKFLOW_PACKAGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A(temporalio|mistralai\.workflows)(\.|$)").expect("valid workflow package regex"));

pub(crate) struct PyCtx<'a> {
    pub parsed: &'a ParsedFile,
    pub bindings: Bindings,
    pub imported: FxHashSet<String>,
}

#[inline]
fn is_loop_kind(kind: &str) -> bool {
    kind == "for_statement" || COMPREHENSION_KINDS.contains(&kind)
}

fn is_fan_out(ctx: &PyCtx<'_>, spread: Node<'_>) -> bool {
    if spread.kind() == "call" {
        return compact(ctx.parsed, spread.child_by_field_name("function")) == "map";
    }
    if !COMPREHENSION_KINDS.contains(&spread.kind()) || spread.named_child_count() == 0 {
        return false;
    }
    let Some(element) = named_children(spread).first().copied() else {
        return false;
    };
    if element.kind() != "call" {
        return false;
    }
    let callee = compact(ctx.parsed, element.child_by_field_name("function"));
    let head = callee.split('.').next().unwrap_or("");
    !loop_variables(ctx.parsed, spread).contains(head)
}

fn gathered_loops<'a>(ctx: &PyCtx<'a>) -> Vec<(Node<'a>, Node<'a>)> {
    let mut found = Vec::new();
    for (gather, callee, arguments) in calls_of(ctx.parsed, "call") {
        if common::qualified(&callee, &ctx.bindings).as_deref() != Some("asyncio.gather") {
            continue;
        }
        for argument in arguments {
            if argument.kind() != "list_splat" {
                continue;
            }
            let Some(spread) = named_children(argument).first().copied() else {
                continue;
            };
            if is_fan_out(ctx, spread) {
                found.push((gather, spread));
            }
        }
    }
    found
}

fn task_group_alias(parsed: &ParsedFile, item: Node<'_>, bindings: &Bindings) -> Option<String> {
    let value = item.child_by_field_name("value")?;
    if value.kind() != "as_pattern" {
        return None;
    }
    let callee = compact(
        parsed,
        named_children(value)
            .first()
            .copied()
            .and_then(|node| node.child_by_field_name("function")),
    );
    let is_group =
        common::qualified(&callee, bindings).is_some_and(|qualified| TASK_GROUPS.contains(&qualified.as_str()));
    if !is_group {
        return None;
    }
    let alias = value.child_by_field_name("alias")?;
    Some(parsed.node_text(alias).to_string())
}

fn spawning_loop<'a>(ctx: &PyCtx<'_>, call: Node<'a>, boundary: Node<'a>) -> Option<Node<'a>> {
    for scope in ancestors(call) {
        if scope.id() == boundary.id() || NESTED_SCOPE_KINDS.contains(&scope.kind()) {
            return None;
        }
        if is_loop_kind(scope.kind()) && unbounded_collection(ctx, scope).is_some() {
            return Some(scope);
        }
    }
    None
}

fn spawns_in_task_group<'a>(ctx: &PyCtx<'_>, statement: Node<'a>, alias: &str) -> Vec<(Node<'a>, Node<'a>)> {
    let spawners: FxHashSet<String> = SPAWN_METHODS.iter().map(|method| format!("{alias}.{method}")).collect();
    let mut found = Vec::new();
    for (spawn, callee, _) in crate::syntax::calls::calls_in(&ctx.parsed.text, statement, "call") {
        if spawners.contains(callee.as_ref())
            && let Some(loop_node) = spawning_loop(ctx, spawn, statement)
        {
            found.push((spawn, loop_node));
        }
    }
    found
}

fn task_group_loops<'a>(ctx: &PyCtx<'a>) -> Vec<(Node<'a>, Node<'a>)> {
    let mut found = Vec::new();
    for item in ctx.parsed.nodes_of(&["with_item"]) {
        let Some(alias) = task_group_alias(ctx.parsed, item, &ctx.bindings) else {
            continue;
        };
        let Some(statement) = item.parent().and_then(|parent| parent.parent()) else {
            continue;
        };
        found.extend(spawns_in_task_group(ctx, statement, &alias));
    }
    found
}

fn fanned_element<'a>(call: Node<'a>, loop_node: Node<'a>) -> Option<Node<'a>> {
    if loop_node.kind() == "call" {
        return loop_node
            .child_by_field_name("arguments")
            .and_then(|arguments| named_children(arguments).first().copied());
    }
    if call.id() != loop_node.id() && loop_node.kind() != "for_statement" {
        return named_children(loop_node).first().copied();
    }
    Some(call)
}

fn is_bounded(ctx: &PyCtx<'_>, call: Node<'_>, loop_node: Node<'_>, limiters: &Limiters) -> bool {
    let body = (loop_node.kind() == "for_statement")
        .then(|| loop_node.child_by_field_name("body"))
        .flatten();
    let element = fanned_element(call, loop_node);
    body.is_some_and(|body| holds_limiter(ctx.parsed, body, limiters))
        || element.is_some_and(|element| is_bounded_work(ctx.parsed, element, limiters))
}

fn may_fan_out(parsed: &ParsedFile) -> bool {
    if parsed.is_test {
        return false;
    }
    match parsed.language {
        Language::Python => PYTHON_REQUIRED_TEXT.iter().any(|token| parsed.text.contains(token)),
        language if language.is_script() => SCRIPT_REQUIRED_TEXT.iter().all(|token| parsed.text.contains(token)),
        _ => false,
    }
}

fn python_fan_out(parsed: &ParsedFile) -> Vec<Finding> {
    let bindings = common::python_bindings(parsed);
    if bindings
        .values()
        .any(|module| DURABLE_WORKFLOW_PACKAGE.is_match(module))
    {
        return Vec::new();
    }
    let ctx = PyCtx {
        parsed,
        bindings,
        imported: crate::syntax::python_calls::imported_names(parsed)
            .into_iter()
            .collect(),
    };
    let has_gather = ctx
        .bindings
        .values()
        .any(|target| target == "asyncio" || target == "asyncio.gather");
    let mut candidates = if has_gather { gathered_loops(&ctx) } else { Vec::new() };
    candidates.extend(task_group_loops(&ctx));
    if candidates.is_empty() {
        return Vec::new();
    }
    let mut limiters: Option<Limiters> = None;
    let mut findings: FxHashMap<usize, Finding> = FxHashMap::default();
    for (call, loop_node) in candidates {
        let Some(collection) = unbounded_collection(&ctx, loop_node) else {
            continue;
        };
        let limiters = limiters.get_or_insert_with(|| limiters_of(parsed, &ctx.bindings));
        if is_bounded(&ctx, call, loop_node, limiters) {
            continue;
        }
        let line = line_of(call);
        findings.entry(line).or_insert_with(|| {
            common::finding(
                parsed,
                CHECK_ID,
                line,
                Severity::Warning,
                format!(
                    "'{}' fans out over '{}' with no concurrency bound; {FIX}",
                    compact(parsed, call.child_by_field_name("function")),
                    parsed.node_text(collection)
                ),
            )
        });
    }
    let mut values: Vec<Finding> = findings.into_values().collect();
    values.sort_by_key(|finding| finding.line);
    values
}

pub fn check_unbounded_fan_out(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_fan_out(parsed) {
        return Vec::new();
    }
    if parsed.language.is_script() {
        return scripts::script_fan_out(parsed);
    }
    if parsed.language != Language::Python || parsed.is_test {
        return Vec::new();
    }
    python_fan_out(parsed)
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Unbounded Concurrent Fan-Out",
    summary: "Python asyncio.gather over a spread comprehension or map, and TaskGroup spawns in a loop, that start work per item of an awaited load, where neither the fanned coroutine nor the loop body holds an asyncio or anyio semaphore or limiter with async with. A load is the awaited result of an imported function or of a method on another object than the method's own receiver, or a collection derived from one, and every assignment of the iterated name must be a load. Parameters, functions and methods of the same file, fields and items of a loaded record, slices, literals, loads that pass a size, tests, and durable workflow modules are exempt. JS/TS Promise.all(items.map(async ...)) over a variable assigned only awaited imported loads, with awaited callback work. Parameters, local loads, sized loads, tests and durable workflows are exempt. Callbacks using an imported p-limit factory's limiter are exempt.",
    languages: CheckLanguages::All,
    run: check_unbounded_fan_out,
};

#[cfg(test)]
mod tests {
    use super::*;

    const FAN_OUT: &str = "import asyncio\n\n\nasync def fetch_invoices(client):\n    invoice_ids = await client.list_invoice_ids()\n    return await asyncio.gather(*(client.fetch_invoice(invoice_id) for invoice_id in invoice_ids))\n";

    const BOUNDED_FAN_OUTS: &str = "import asyncio\n\nfrom billing import ReportKind\n\nREGIONS = (\"eu\", \"us\")\nPAGE_SIZE = 50\n\n\nasync def warm_regions(cache):\n    await asyncio.gather(*(cache.warm(region) for region in (\"eu\", \"us\", \"asia\")))\n    await asyncio.gather(*(cache.warm(region) for region in REGIONS))\n    await asyncio.gather(*(cache.render(kind) for kind in ReportKind))\n\n\nasync def drain_workers(queue, worker_count):\n    await asyncio.gather(*(drain(queue) for _ in range(worker_count)))\n\n\nasync def summarize_documents(summarizer, documents):\n    return await asyncio.gather(*(summarizer.summarize(document) for document in documents))\n\n\nasync def export_recent(exporter, store, limit: int):\n    records = await store.list_records(50)\n    await asyncio.gather(*(exporter.export(record) for record in records))\n    paged = await store.list_records(size=PAGE_SIZE)\n    await asyncio.gather(*(exporter.export(record) for record in paged))\n    asked = await store.list_records(limit=min(limit, PAGE_SIZE))\n    await asyncio.gather(*(exporter.export(record) for record in asked))\n\n\nasync def export_first(exporter, store):\n    records = await store.list_records()\n    await asyncio.gather(*(exporter.export(record) for record in records[:10]))\n\n\nasync def export_sample_files(reader, jobs, job_id):\n    job = await jobs.get(job_id)\n    await asyncio.gather(*(reader.read(file) for file in job.files))\n\n\nasync def rerank(rankers, groups):\n    current = groups\n    for ranker in rankers:\n        current = await ranker.rank(current)\n    await asyncio.gather(*(publish(group) for group in current))\n\n\nasync def claim_items(batch_id):\n    return []\n\n\nasync def dispatch_claimed(dispatcher, batch_id):\n    await asyncio.gather(*(dispatcher.dispatch(item) for item in await claim_items(batch_id)))\n\n\nclass BatchConsumer:\n    async def fetch_batch(self, subscription):\n        return await subscription.fetch(batch=10)\n\n    async def run(self, subscription):\n        messages = await self.fetch_batch(subscription)\n        await asyncio.gather(*(self.process(message) for message in messages))\n\n\nasync def gather_all(*awaitables):\n    await asyncio.gather(*(asyncio.ensure_future(awaitable) for awaitable in awaitables))\n";

    const UNBOUNDED_FAN_OUTS: &str = "import asyncio\n\nfrom archive import list_documents\n\n\nasync def summarize_archive(summarizer):\n    documents = await list_documents()\n    return await asyncio.gather(*(summarizer.summarize(document) for document in documents))\n\n\nasync def delete_blobs(storage, prefix):\n    blobs_list = await storage.list_blobs(prefix=prefix)\n    await asyncio.gather(*[storage.delete(blob.name) for blob in blobs_list])\n\n\nasync def fetch_invoices(client):\n    return await asyncio.gather(*map(client.fetch_invoice, await client.list_invoice_ids()))\n\n\nasync def notify_members(notifier, directory):\n    async with asyncio.TaskGroup() as task_group:\n        for member in await directory.list_members():\n            task_group.create_task(notifier.notify(member))\n\n\nclass Exporter:\n    def __init__(self, store):\n        self.store = store\n\n    async def export_stored(self, exporter):\n        stored = await self.store.list_records()\n        kept = [record for record in stored if record.kept]\n        await asyncio.gather(*(exporter.export(record) for record in kept))\n\n    async def export_held(self, exporter):\n        held = {record.key: record for record in await self.store.list_records()}\n        await asyncio.gather(*(exporter.export(record) for record in held.values()))\n";

    const LIMITED_FAN_OUTS: &str = "import asyncio\n\nimport anyio\n\nMAX_CONCURRENT_FETCHES = 8\nFETCH_LIMIT = asyncio.Semaphore(MAX_CONCURRENT_FETCHES)\n\n\nasync def fetch_invoices(client):\n    invoice_ids = await client.list_invoice_ids()\n    limit = asyncio.Semaphore(MAX_CONCURRENT_FETCHES)\n\n    async def fetch(invoice_id):\n        async with limit:\n            return await client.fetch_invoice(invoice_id)\n\n    return await asyncio.gather(*(fetch(invoice_id) for invoice_id in invoice_ids))\n\n\nasync def fetch_within(limiter, client, invoice_id):\n    async with limiter:\n        return await client.fetch_invoice(invoice_id)\n\n\nasync def fetch_passing_the_limit(client):\n    invoice_ids = await client.list_invoice_ids()\n    limiter = anyio.CapacityLimiter(MAX_CONCURRENT_FETCHES)\n    return await asyncio.gather(*(fetch_within(limiter, client, invoice_id) for invoice_id in invoice_ids))\n\n\nasync def fetch_module_limited(client, invoice_id):\n    async with FETCH_LIMIT:\n        return await client.fetch_invoice(invoice_id)\n\n\nasync def fetch_all(client):\n    invoice_ids = await client.list_invoice_ids()\n    return await asyncio.gather(*(fetch_module_limited(client, invoice_id) for invoice_id in invoice_ids))\n\n\nclass InvoiceFetcher:\n    def __init__(self, client):\n        self.client = client\n        self.slots = asyncio.Semaphore(MAX_CONCURRENT_FETCHES)\n\n    async def fetch(self, invoice_id):\n        async with self.slots:\n            return await self.client.fetch_invoice(invoice_id)\n\n    async def fetch_all(self):\n        invoice_ids = await self.client.list_invoice_ids()\n        async with asyncio.TaskGroup() as task_group:\n            for invoice_id in invoice_ids:\n                task_group.create_task(self.fetch(invoice_id))\n";

    fn findings(path: &str, source: &str) -> Vec<Finding> {
        check_unbounded_fan_out(&common::parse(path, Language::Python, source))
    }

    fn script_findings(extension: &str, source: &str) -> Vec<Finding> {
        let language = match extension {
            "js" => Language::JavaScript,
            "tsx" => Language::Tsx,
            _ => Language::TypeScript,
        };
        check_unbounded_fan_out(&common::parse(&format!("application.{extension}"), language, source))
    }

    #[test]
    fn fan_outs_over_external_loads_are_reported() {
        let found = findings("invoices.py", UNBOUNDED_FAN_OUTS);
        let expected: Vec<(usize, Severity)> = [8, 13, 17, 23, 33, 37]
            .into_iter()
            .map(|line| (line, Severity::Warning))
            .collect();
        assert_eq!(
            found
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn collections_that_are_not_external_loads_are_not_reported() {
        assert!(findings("invoices.py", BOUNDED_FAN_OUTS).is_empty());
    }

    #[test]
    fn a_single_application_fan_out_is_reported() {
        let found = findings("invoices.py", FAN_OUT);
        assert_eq!(
            found
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            [(6, Severity::Warning)]
        );
        assert_eq!(
            found[0].message,
            "'asyncio.gather' fans out over 'invoice_ids' with no concurrency bound; run it through an asyncio.Semaphore or a bounded pool, or iterate a collection with a named fixed bound"
        );
    }

    #[test]
    fn tests_and_durable_workflows_are_exempt() {
        assert!(findings("tests/test_invoices.py", FAN_OUT).is_empty());
        assert!(findings("invoices.py", &format!("from temporalio import workflow\n{FAN_OUT}")).is_empty());
    }

    #[test]
    fn work_that_holds_a_semaphore_or_limiter_is_not_reported() {
        assert!(findings("invoices.py", LIMITED_FAN_OUTS).is_empty());
        let unrelated = "import asyncio\n\n# Each batch is limited, chunked, and paged upstream.\nCHUNK_LIMIT = asyncio.Semaphore(4)\n\n\nasync def fetch_invoice_batch_page(client):\n    invoice_ids = await client.list_invoice_ids()\n    return await asyncio.gather(*(client.fetch_invoice(invoice_id) for invoice_id in invoice_ids))\n";
        assert_eq!(
            findings("invoices.py", unrelated)
                .iter()
                .map(|finding| finding.line)
                .collect::<Vec<_>>(),
            [9]
        );
    }

    #[test]
    fn task_comprehensions_require_a_concurrency_limit() {
        let source = "import asyncio\n\n\nasync def summarize_batch(document_store, summarizer):\n    documents = await document_store.list_documents(timeout=3)\n    concurrency_limit = asyncio.Semaphore(8)\n\n    async def summarize_within_limit(document):\n        async with concurrency_limit:\n            return await summarizer.summarize(document)\n\n    async with asyncio.TaskGroup() as task_group:\n        tasks = [task_group.create_task({coroutine}(document)) for document in documents]\n    return [task.result() for task in tasks]\n";
        assert_eq!(
            findings("summaries.py", &source.replace("{coroutine}", "summarizer.summarize"))
                .iter()
                .map(|finding| finding.line)
                .collect::<Vec<_>>(),
            [13]
        );
        assert!(findings("summaries.py", &source.replace("{coroutine}", "summarize_within_limit")).is_empty());
    }

    #[test]
    fn loaded_script_collections_fan_out() {
        let source = "import { loadItems } from './services/items';\nasync function refresh() {\n  const items = await loadItems();\n  return Promise.all(items.map(async item => await save(item)));\n}\n";
        for extension in ["js", "ts", "tsx"] {
            assert_eq!(
                script_findings(extension, source)
                    .iter()
                    .map(|finding| (finding.line, finding.severity))
                    .collect::<Vec<_>>(),
                [(4, Severity::Warning)],
                "{extension}"
            );
        }
    }

    #[test]
    fn unknown_and_bounded_script_loads_are_not_defects() {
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
            assert!(script_findings("ts", &source).is_empty(), "{load}");
        }
    }

    #[test]
    fn fan_out_needs_loaded_collection_and_awaited_callback() {
        for body in [
            "return Promise.all(items.map(item => save(item)));",
            "return Promise.all(items.map(async item => item.name));",
            "items = [1, 2]; return Promise.all(items.map(async item => await save(item)));",
            "return Promise.all(items.slice(0, 5).map(async item => await save(item)));",
        ] {
            let source = format!(
                "import {{ loadItems }} from './services/items';\nasync function refresh() {{\n  let items = await loadItems();\n  {body}\n}}\n"
            );
            assert!(script_findings("ts", &source).is_empty(), "{body}");
        }
    }

    #[test]
    fn script_limiter_tests_and_workflows_are_exempt() {
        let source = "import { loadItems } from './services/items';\nimport { proxyActivities } from '@temporalio/workflow';\nasync function refresh() {\n  const items = await loadItems();\n  return Promise.all(items.map(async item => await save(item)));\n}\n";
        assert!(script_findings("ts", "import { loadItems } from './services/items';\nasync function refresh() {\n  const items = await loadItems();\n  return Promise.all(items.map(async item => await save(item)));\n}\n").len() == 1);
        assert!(script_findings("ts", source).is_empty());
        assert!(
            check_unbounded_fan_out(&common::parse("tests/application.ts", Language::TypeScript, source)).is_empty()
        );
    }

    #[test]
    fn limiter_import_alone_does_not_bound_fan_out() {
        for (work, expected) in [("limit(() => save(item))", 0), ("save(item)", 1)] {
            let source = format!(
                "import {{ loadItems }} from './services/items';\nimport pLimit from 'p-limit';\nconst limit = pLimit(4);\nasync function refresh() {{\n  const items = await loadItems();\n  return Promise.all(items.map(async item => await {work}));\n}}\n"
            );
            let found = script_findings("ts", &source);
            assert_eq!(found.len(), expected, "{work}");
        }
    }

    #[test]
    fn shadowed_promises_and_parameter_collections_are_not_defects() {
        let source = "import { loadItems } from './services/items';\nasync function refresh(Promise) {\n  const items = await loadItems();\n  return Promise.all(items.map(async item => await save(item)));\n}\nasync function refreshGiven(items) {\n  return Promise.all(items.map(async item => await save(item)));\n}\n";
        assert!(script_findings("ts", source).is_empty());
    }
}
