use super::parsing::{expect_model as check, parsed};
use crate::checks::core::values::model_settings_literals;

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
fn model_settings_reporting_matrix() {
    let cases: &[(&str, &str, &[usize])] = &[
        (
            "literal models and sampling",
            HARDCODED_SETTINGS,
            &[8, 10, 11, 16, 20, 24],
        ),
        ("configured neutral values", CONFIGURED_SETTINGS, &[]),
        ("SDK clients", SDK_CLIENT_CALLS, &[10, 14, 19]),
    ];
    for &(name, source, expected) in cases {
        check("support.py", source, expected, name);
    }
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
fn model_settings_skips_tests_and_shebang_scripts() {
    let script = format!("#!/usr/bin/env python3\n{LITERAL_MODEL_CALL}");
    for (name, path, source) in [
        ("test module", "tests/test_support.py", LITERAL_MODEL_CALL),
        ("shebang script", "backfill_summaries.py", script.as_str()),
    ] {
        check(path, source, &[], name);
    }
}

#[test]
fn model_settings_reports_literal_models_whatever_the_folder() {
    for path in [
        "support.py",
        "evals/support_quality.py",
        "examples/support.py",
        "scripts/backfill.py",
    ] {
        check(path, LITERAL_MODEL_CALL, &[2], path);
    }
}
