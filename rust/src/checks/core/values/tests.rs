use std::path::Path;

use crate::checks::core::values::{global_mutation, model_settings_literals, naive_datetimes, type_escapes};
use crate::files::path_roles::is_test_path;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

fn parsed(path: &str, text: &str) -> ParsedFile {
    let language = Language::from_path(Path::new(path)).expect("known source language");
    ParsedFile::parse(
        path.to_string(),
        language,
        text.to_string(),
        is_test_path(Path::new(path)),
    )
    .expect("source parses")
}

fn lines(check: fn(&ParsedFile) -> Vec<Finding>, path: &str, text: &str) -> Vec<(usize, Severity)> {
    check(&parsed(path, text))
        .into_iter()
        .map(|finding| (finding.line, finding.severity))
        .collect()
}

fn sorted_lines(check: fn(&ParsedFile) -> Vec<Finding>, path: &str, text: &str) -> Vec<(usize, Severity)> {
    let mut found = lines(check, path, text);
    found.sort();
    found
}

const PYTHON_WRITES: &str = "from collections import defaultdict
PENDING = []
COUNTS = defaultdict(int)
STATUSES = ('paid',)
def queue(invoice):
    PENDING.append(invoice)
    COUNTS[invoice] += 1
    del COUNTS['old']
    STATUSES.count('paid')
def bump():
    global TOTAL
def shadow(PENDING):
    PENDING.append(1)
def rebuild():
    COUNTS = {}
    COUNTS['a'] = 1
";

const PYTHON_OWNED: &str = "import pytest
HANDLERS = {}
HOOKS = []
ROWS = []
RATES = {}
def handles(event_type):
    def register(handler):
        HOOKS.append(handler)
        HANDLERS[event_type] = handler
        return handler
    return register
def rate_for(currency):
    if currency not in RATES:
        RATES[currency] = fetch_rate(currency)
    return RATES[currency]
def load_rates():
    if not RATES:
        RATES.update(fetch_all_rates())
def reset_rates():
    RATES.clear()
@pytest.fixture
def rows():
    ROWS.clear()
ROWS.append(0)
";

const PYTHON_NAMED_LIKE_OWNED: &str = "from metrics import Counter
_PENDING = []
_invoice_cache = {}
SENT = Counter(name='sent')
def register_invoice(invoice):
    _PENDING.append(invoice)
    _invoice_cache[invoice.id] = invoice
    SENT.add(1)
";

const JS_WRITES: &str = "let count = 0;
export const pending: string[] = [];
const index = new Map();
const state = { open: false };
const LIMIT = 3;
export function bump(invoice) {
  count += 1;
  pending.push(invoice);
  index.set(invoice, 1);
  state.open = true;
  pending.map((each) => each);
}
const local = (count) => { count = 2; const pending = []; pending.push(1); };
count = LIMIT;
";

const JS_OWNED: &str = "const formats = new Map();
const listeners = new Set();
let english;
let seen = [];
export function formatFor(locale) {
  const known = formats.get(locale);
  formats.set(locale, known ?? locale);
  english ??= locale;
}
export const subscribe = (listener) => {
  listeners.add(listener);
  return () => listeners.delete(listener);
};
beforeEach(() => { seen = []; });
let highlighter;
export function loadHighlighter() {
  if (highlighter === undefined) { highlighter = createHighlighter(); }
  return highlighter;
}
";

const JS_FLAGS: &str = "let reconnecting = false;
let context = null;
export function reconnect() {
  if (reconnecting) { return; }
  reconnecting = true;
  retry();
  reconnecting = false;
}
export function finishReconnect() {
  reconnecting = false;
}
export function canvasContext() {
  if (context) return context;
  context = createContext();
  return context;
}
";

#[test]
fn global_mutation_reports_python_module_writes() {
    assert_eq!(
        lines(global_mutation::check_global_mutation, "invoices.py", PYTHON_WRITES),
        vec![
            (6, Severity::Error),
            (7, Severity::Error),
            (8, Severity::Error),
            (11, Severity::Error)
        ]
    );
}

#[test]
fn global_mutation_allows_memos_fixtures_and_reports_registrations() {
    let findings = global_mutation::check_global_mutation(&parsed("handlers.py", PYTHON_OWNED));
    assert_eq!(
        findings.iter().map(|finding| finding.line).collect::<Vec<_>>(),
        vec![8, 9]
    );
    assert!(findings.iter().all(|finding| {
        finding
            .message
            .contains("write the registry as a dict literal in its owning module")
    }));
}

#[test]
fn global_mutation_private_names_do_not_exempt() {
    assert_eq!(
        lines(
            global_mutation::check_global_mutation,
            "invoices.py",
            PYTHON_NAMED_LIKE_OWNED
        ),
        vec![(6, Severity::Error), (7, Severity::Error)]
    );
}

#[test]
fn global_mutation_reports_script_module_writes() {
    assert_eq!(
        lines(global_mutation::check_global_mutation, "invoices.ts", JS_WRITES),
        vec![
            (7, Severity::Error),
            (8, Severity::Error),
            (9, Severity::Error),
            (10, Severity::Error)
        ]
    );
}

#[test]
fn global_mutation_allows_script_lazy_initialization_and_reports_resets() {
    assert_eq!(
        lines(global_mutation::check_global_mutation, "connection.js", JS_FLAGS),
        vec![(7, Severity::Error), (10, Severity::Error)]
    );
}

#[test]
fn global_mutation_allows_script_memos_listeners_and_test_hooks() {
    assert_eq!(
        lines(global_mutation::check_global_mutation, "formats.js", JS_OWNED),
        Vec::new()
    );
}

const HARDCODED_SETTINGS: &str = "from mistralai import Mistral

SUMMARY_MODEL = \"mistral-small-latest\"


def summarize_ticket(client, ticket):
    return client.chat.complete(
        model=\"mistral-large-latest\",
        messages=[{\"role\": \"user\", \"content\": ticket.body}],
        temperature=0.2,
        top_p=0.9,
    )


def summarize_invoice(client, invoice):
    return client.chat.complete(model=SUMMARY_MODEL, messages=[{\"role\": \"user\", \"content\": invoice.text}])


def draft_reply(client, ticket):
    return client.responses.create(model=\"openai/gpt-4o\", input=ticket.body)


def reasoning_client():
    return ChatOpenAI(model=\"o3-mini\")
";

const CONFIGURED_SETTINGS: &str = "from django.db import models

TICKET_MODEL = \"support.Ticket\"


def summarize_ticket(client, settings, ticket):
    return client.chat.complete(
        model=settings.summary_model,
        messages=[{\"role\": \"user\", \"content\": ticket.body}],
        temperature=settings.summary_temperature,
    )


def extract_fields(client, settings, ticket):
    return client.chat.complete(model=settings.extraction_model, messages=ticket.messages, temperature=0, top_p=1)


def create_ticket_link(registry, ticket):
    return registry.create(model=TICKET_MODEL, record=ticket)


def create_order(warehouse, order):
    return warehouse.create(model=order.model, temperature=4)


def summarize_order(client, settings, order):
    return client.chat.complete(model=settings.summary_model, messages=order.messages, temperature=0.3)
";

const SDK_CLIENT_CALLS: &str = "from mistralai import Mistral
from openai import AsyncOpenAI


class TicketSummarizer:
    def __init__(self, api_key):
        self.client = Mistral(api_key=api_key)

    def summarize(self, settings, ticket):
        return self.client.chat.complete(model=settings.summary_model, messages=ticket.messages, temperature=0.3)


def classify_ticket(client: Mistral, ticket):
    return client.classifiers.classify(model=\"ticket-router-v2\", inputs=[ticket.body])


async def draft_reply(api_key, ticket):
    async with AsyncOpenAI(api_key=api_key) as client:
        return await client.responses.create(model=\"support-replies\", input=ticket.body)
";

const LITERAL_MODEL_CALL: &str = "def summarize_ticket(client, ticket):
    return client.chat.complete(model=\"mistral-large-latest\", messages=ticket.messages)
";

#[test]
fn model_settings_reports_literal_models_and_sampling() {
    assert_eq!(
        lines(model_settings_literals::run, "support.py", HARDCODED_SETTINGS),
        vec![
            (8, Severity::Warning),
            (10, Severity::Warning),
            (11, Severity::Warning),
            (16, Severity::Warning),
            (20, Severity::Warning),
            (24, Severity::Warning)
        ]
    );
}

#[test]
fn model_settings_reports_module_constants_as_their_source() {
    let findings = model_settings_literals::run(&parsed("support.py", HARDCODED_SETTINGS));
    let constant = findings
        .iter()
        .find(|finding| finding.line == 16)
        .expect("module constant finding");
    assert!(
        constant
            .message
            .contains("a module constant holding \"mistral-small-latest\",")
    );
}

#[test]
fn model_settings_allows_configured_neutral_values() {
    assert_eq!(
        lines(model_settings_literals::run, "support.py", CONFIGURED_SETTINGS),
        Vec::new()
    );
}

#[test]
fn model_settings_reports_literals_on_sdk_clients() {
    assert_eq!(
        lines(model_settings_literals::run, "support.py", SDK_CLIENT_CALLS),
        vec![
            (10, Severity::Warning),
            (14, Severity::Warning),
            (19, Severity::Warning)
        ]
    );
}

#[test]
fn model_settings_skips_tests_and_shebang_scripts() {
    assert_eq!(
        lines(
            model_settings_literals::run,
            "tests/test_support.py",
            LITERAL_MODEL_CALL
        ),
        Vec::new()
    );
    let script = format!("#!/usr/bin/env python3\n{LITERAL_MODEL_CALL}");
    assert_eq!(
        lines(model_settings_literals::run, "backfill_summaries.py", &script),
        Vec::new()
    );
}

#[test]
fn model_settings_reports_literal_models_whatever_the_folder() {
    for path in [
        "support.py",
        "evals/support_quality.py",
        "examples/support.py",
        "scripts/backfill.py",
    ] {
        assert_eq!(
            lines(model_settings_literals::run, path, LITERAL_MODEL_CALL),
            vec![(2, Severity::Warning)],
            "{path}"
        );
    }
}

const SCRIPT_SETTINGS: &str = r#"import OpenAI from "openai";
const MODEL = "custom-model";
const client = new OpenAI();
async function generate(settings) {
    await client.chat.completions.create({model: MODEL, temperature: 0.2, top_p: 0.8});
    await client.chat.completions.create({model: settings.model, temperature: 0, top_p: 1});
}
"#;

#[test]
fn model_settings_reports_script_settings() {
    for suffix in ["ts", "tsx", "js"] {
        assert_eq!(
            lines(
                model_settings_literals::run,
                &format!("services/model.{suffix}"),
                SCRIPT_SETTINGS
            ),
            vec![(5, Severity::Warning), (5, Severity::Warning), (5, Severity::Warning)],
            "{suffix}"
        );
    }
}

#[test]
fn model_settings_script_unknown_calls_need_model_names() {
    let source = r#"async function generate(settings) {
    await renderer.create({model: "invoice", temperature: 0.2});
    await provider.create({model: "gpt-4o", temperature: 0.2});
    await provider.create({model: settings.model, temperature: settings.temperature});
}
"#;
    assert_eq!(
        lines(model_settings_literals::run, "services/model.ts", source),
        vec![(3, Severity::Warning), (3, Severity::Warning)]
    );
}

#[test]
fn model_settings_script_computed_models_are_exempt() {
    let source = r#"import OpenAI from "openai";
const client = new OpenAI();
async function generate(settings) {
    await client.responses.create({model: `model-${settings.version}`, temperature: settings.temperature});
}
"#;
    assert_eq!(
        lines(model_settings_literals::run, "services/model.ts", source),
        Vec::new()
    );
    let literal = source.replace("`model-${settings.version}`", "\"gpt-4o\"");
    assert_eq!(
        lines(model_settings_literals::run, "tests/model.test.ts", &literal),
        Vec::new()
    );
}

#[test]
fn model_settings_script_shorthand_constants_are_detected() {
    let source = r#"const model = "gpt-4o";
async function generate() {
    await provider.create({model});
}
"#;
    assert_eq!(
        lines(model_settings_literals::run, "services/model.ts", source),
        vec![(3, Severity::Warning)]
    );
}

#[test]
fn model_settings_script_typed_sdk_parameters_are_evidence() {
    let source = r#"import {OpenAI as ModelClient} from "openai";
async function generate(client: ModelClient) {
    await client.responses.create({model: "custom-model"});
}
"#;
    assert_eq!(
        lines(model_settings_literals::run, "services/model.ts", source),
        vec![(3, Severity::Warning)]
    );
}

#[test]
fn model_settings_script_unrelated_names_are_not_evidence() {
    let source = r#"import OpenAI from "openai";
const MODEL = "gpt-4o";
function setup() { const client = new OpenAI(); }
function render(client, MODEL) {
    client.create({model: "invoice", temperature: 0.2});
    renderer.create({model: MODEL});
}
"#;
    assert_eq!(
        lines(model_settings_literals::run, "services/model.ts", source),
        Vec::new()
    );
}

#[test]
fn model_settings_script_type_only_injection_is_evidence() {
    let source = r#"import type OpenAI from "openai";
function generate(client: OpenAI) {
    return client.responses.create({model: "custom-model", temperature: 0.2});
}
"#;
    assert_eq!(
        lines(model_settings_literals::run, "services/model.ts", source),
        vec![(3, Severity::Warning), (3, Severity::Warning)]
    );
}

#[test]
fn model_settings_script_sibling_constants_do_not_replace_module_bindings() {
    let source = r#"const MODEL = "gpt-4o";
function unrelated() { const MODEL = "invoice"; }
function generate() { provider.create({model: MODEL}); }
"#;
    for suffix in ["ts", "js"] {
        assert_eq!(
            lines(
                model_settings_literals::run,
                &format!("services/model.{suffix}"),
                source
            ),
            vec![(3, Severity::Warning)],
            "{suffix}"
        );
    }
}

#[test]
fn model_settings_script_block_constants_resolve_only_inside_their_scope() {
    let source = r#"const MODEL = "gpt-4o";
function generate() {
    { const MODEL = "invoice"; renderer.create({model: MODEL}); }
    provider.create({model: MODEL});
    { const MODEL = "claude-sonnet"; provider.create({model: MODEL}); }
    { let MODEL; renderer.create({model: MODEL}); }
}
"#;
    assert_eq!(
        lines(model_settings_literals::run, "services/model.ts", source),
        vec![(4, Severity::Warning), (5, Severity::Warning)]
    );
}

#[test]
fn model_settings_script_clients_and_constructor_aliases_resolve_in_scope() {
    let source = r#"import {OpenAI as ModelClient} from "openai";
const client = new ModelClient();
function unrelated() { const client = renderer; }
function generate() {
    client.create({model: "custom-model"});
    { const client = renderer; client.create({model: "invoice", temperature: 0.2}); }
    { const ModelClient = Renderer; const other = new ModelClient(); other.create({model: "invoice"}); }
    client.create({model: "custom-model"});
}
function render(client) { client.create({model: "invoice"}); }
"#;
    assert_eq!(
        lines(model_settings_literals::run, "services/model.ts", source),
        vec![(5, Severity::Warning), (8, Severity::Warning)]
    );
}

#[test]
fn model_settings_script_type_only_imports_are_not_runtime_constructors() {
    for import_line in [
        "import type OpenAI from \"openai\";",
        "import {type OpenAI} from \"openai\";",
    ] {
        let source = format!(
            r#"{import_line}
const client = new OpenAI();
client.create({{model: "invoice", temperature: 0.2}});
function generate(injected: OpenAI) {{
    injected.create({{model: "custom-model"}});
    {{ const injected = renderer; injected.create({{model: "invoice"}}); }}
}}
"#
        );
        assert_eq!(
            lines(model_settings_literals::run, "services/model.ts", &source),
            vec![(5, Severity::Warning)],
            "{import_line}"
        );
    }
}

#[test]
fn model_settings_script_parameter_patterns_shadow_constants() {
    for parameter in ["MODEL", "{MODEL}", "[MODEL]", "...MODEL"] {
        let source = format!(
            "const MODEL = \"gpt-4o\";\nfunction render({parameter}) {{ renderer.create({{model: MODEL}}); }}\n"
        );
        for suffix in ["ts", "js"] {
            assert_eq!(
                lines(
                    model_settings_literals::run,
                    &format!("services/model.{suffix}"),
                    &source
                ),
                Vec::new(),
                "{parameter} {suffix}"
            );
        }
    }
}

#[test]
fn model_settings_script_type_names_do_not_leak() {
    let source = r#"import type OpenAI from "openai";
function unrelated(client: OpenAI) { client.create({model: "custom-model"}); }
function render(client) { client.create({model: "invoice"}); }
function generic<OpenAI>(client: OpenAI) { client.create({model: "invoice"}); }
function local() {
    type OpenAI = Renderer;
    const client: OpenAI = renderer;
    client.create({model: "invoice"});
}
"#;
    assert_eq!(
        lines(model_settings_literals::run, "services/model.ts", source),
        vec![(2, Severity::Warning)]
    );
}

#[test]
fn model_settings_script_loop_and_destructured_bindings_are_not_evidence() {
    let source = r#"import OpenAI from "openai";
const MODEL = "gpt-4o";
const client = new OpenAI();
function render() {
    try {} catch (MODEL) { renderer.create({model: MODEL}); }
    for (client of renderers) { client.create({model: "invoice"}); }
    { const {MODEL} = "gpt-4o"; renderer.create({model: MODEL}); }
    { const {client} = new OpenAI(); client.create({model: "invoice"}); }
}
"#;
    for suffix in ["ts", "js"] {
        assert_eq!(
            lines(
                model_settings_literals::run,
                &format!("services/model.{suffix}"),
                source
            ),
            Vec::new(),
            "{suffix}"
        );
    }
}

#[test]
fn model_settings_script_var_loop_bindings_shadow_after_the_loop() {
    let source = r#"import OpenAI from "openai";
const client = new OpenAI();
function render() {
    for (var client of renderers) {}
    client.create({model: "invoice", temperature: 0.2});
}
"#;
    assert_eq!(
        lines(model_settings_literals::run, "services/model.ts", source),
        Vec::new()
    );
}

#[test]
fn model_settings_script_local_classes_shadow_sdk_names() {
    for binding in ["const client = new OpenAI();", "const client: OpenAI = renderer;"] {
        let source = format!(
            r#"import OpenAI from "openai";
function render() {{
    class OpenAI {{}}
    {binding}
    client.create({{model: "invoice", temperature: 0.2}});
}}
"#
        );
        assert_eq!(
            lines(model_settings_literals::run, "services/model.ts", &source),
            Vec::new(),
            "{binding}"
        );
    }
}

#[test]
fn model_settings_script_reassigned_bindings_are_not_evidence() {
    for source in [
        "let MODEL = \"gpt-4o\"; MODEL = settings.model; renderer.create({model: MODEL});",
        "let client = new OpenAI(); client = renderer; client.create({model: \"invoice\", temperature: 0.2});",
    ] {
        let text = format!("import OpenAI from \"openai\";\n{source}");
        assert_eq!(
            lines(model_settings_literals::run, "services/model.ts", &text),
            Vec::new(),
            "{source}"
        );
    }
}

const PYTHON_ESCAPES: &str = "import typing as t
from typing import Any, TypeVar, cast
InvoiceT = TypeVar(\"InvoiceT\")
def total(invoice: Any, *lines: t.Any) -> dict[str, Any]:
    return cast(dict[str, int], invoice)
def first(invoices: list[InvoiceT]) -> InvoiceT:
    return invoices[0]  # type: ignore
import billing_sdk  # type: ignore[import-untyped]
summary = invoice.summary  # pyright: ignore
payload = {\"Any\": \"typing.Any\"}
";

const SCRIPT_ESCAPES: &str = "// @ts-nocheck
export function total(invoice: any, lines: Array<any>): number {
  // @ts-ignore
  const amount = (invoice as any).amount as number;
  // @ts-expect-error legacy field
  return lines.length + amount + invoice.tax!;
}
export function first<InvoiceT>(invoices: InvoiceT[]): unknown {
  return invoices[0];
}
";

#[test]
fn type_escapes_reports_python_any_suppressions_and_cast() {
    assert_eq!(
        sorted_lines(type_escapes::run, "billing.py", PYTHON_ESCAPES),
        vec![
            (4, Severity::Error),
            (4, Severity::Error),
            (4, Severity::Error),
            (5, Severity::Warning),
            (7, Severity::Error),
            (9, Severity::Error)
        ]
    );
}

#[test]
fn type_escapes_reports_script_any_suppressions_and_non_null() {
    assert_eq!(
        sorted_lines(type_escapes::run, "billing.ts", SCRIPT_ESCAPES),
        vec![
            (1, Severity::Error),
            (2, Severity::Error),
            (2, Severity::Error),
            (3, Severity::Error),
            (4, Severity::Error),
            (6, Severity::Warning)
        ]
    );
}

#[test]
fn type_escapes_skips_declaration_files() {
    assert_eq!(lines(type_escapes::run, "billing.d.ts", SCRIPT_ESCAPES), Vec::new());
}

#[test]
fn type_escapes_reports_double_assertions_through_unknown() {
    let source = "const first = invoice as unknown as Record<string, number>;
const second = ((invoice as unknown)) as Invoice;
const third = (invoice as unknown) satisfies unknown;
const fourth = invoice as unknown;
const fifth = invoice as Invoice;
const sixth = invoice as const;
const seventh = invoice as unknown as unknown;
const eighth = payload as {value: unknown};
const ninth: unknown = invoice;
if (typeof ninth === \"number\") { const total = ninth; }
const tenth = invoice as unknown as (unknown);
const eleventh = invoice as unknown as (unknown | Invoice);
const twelfth = invoice as unknown as (unknown & unknown);
";
    for suffix in ["ts", "tsx"] {
        assert_eq!(
            lines(type_escapes::run, &format!("billing.{suffix}"), source),
            vec![(1, Severity::Warning), (2, Severity::Warning)],
            "{suffix}"
        );
    }
}

#[test]
fn type_escapes_reports_angle_bracket_double_assertions() {
    let source = "const first = <Invoice><unknown>invoice;
const second = <Invoice>(invoice as unknown);
const third = (<unknown>invoice) as Invoice;
const fourth = <unknown>invoice;
const fifth = <Invoice>invoice;
";
    assert_eq!(
        lines(type_escapes::run, "billing.ts", source),
        vec![(1, Severity::Warning), (2, Severity::Warning), (3, Severity::Warning)]
    );
}

#[test]
fn type_escapes_handles_deeply_parenthesized_unknown_types() {
    let source = format!(
        "const total = value as unknown as {}unknown{};\n",
        "(\n".repeat(1100),
        "\n)".repeat(1100)
    );
    assert_eq!(lines(type_escapes::run, "billing.ts", &source), Vec::new());
}

const NAIVE_DATETIMES: &str = "import datetime as dt
from datetime import UTC, date, datetime

datetime.utcnow()
datetime.utcfromtimestamp(created_at)
datetime.now()
datetime.now(tz=None)
datetime.fromtimestamp(created_at)
datetime.today()
dt.datetime.now()
datetime.now(UTC)
datetime.now(tz=UTC)
datetime.fromtimestamp(created_at, UTC)
datetime.fromtimestamp(created_at, tz=UTC)
date.today()
dt.date.today()
datetime.now().astimezone()
(datetime.now() - timedelta(days=1)).date()
int(datetime.fromtimestamp(created_at).timestamp())
datetime.now().strftime(\"%Y%m%d\")
datetime.utcnow().astimezone()
datetime.now().isoformat()


def is_halloween():
    now = datetime.now()
    return now.month == 10 and now.day == 31


def record_order(order):
    placed_at = datetime.now()
    order.placed_at = placed_at
    return placed_at.month
";

#[test]
fn naive_datetimes_reports_instants_without_a_timezone() {
    let expected: Vec<(usize, Severity)> = [4usize, 5, 6, 7, 8, 9, 10, 21, 22, 31]
        .into_iter()
        .map(|line| (line, Severity::Error))
        .collect();
    assert_eq!(lines(naive_datetimes::run, "clock.py", NAIVE_DATETIMES), expected);
}

#[test]
fn naive_datetimes_ignores_unimported_names() {
    assert_eq!(
        lines(naive_datetimes::run, "clock.py", "datetime.now()\npendulum.now()\n"),
        Vec::new()
    );
}
