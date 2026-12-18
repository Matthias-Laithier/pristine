use crate::checks::core::values::type_escapes;
use crate::reports::findings::Severity::{Error, Warning};

use super::parsing::{expect, expect_sorted_pairs};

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
fn type_escapes_sorted_reporting_matrix() {
    type Expected<'a> = &'a [(usize, crate::reports::findings::Severity)];
    let cases: &[(&str, &str, &str, Expected<'_>)] = &[
        (
            "python Any, suppressions, and cast",
            "billing.py",
            PYTHON_ESCAPES,
            &[(4, Error), (4, Error), (4, Error), (5, Warning), (7, Error), (9, Error)],
        ),
        (
            "script Any, suppressions, and non-null",
            "billing.ts",
            SCRIPT_ESCAPES,
            &[(1, Error), (2, Error), (2, Error), (3, Error), (4, Error), (6, Warning)],
        ),
    ];
    for &(name, path, source, expected) in cases {
        expect_sorted_pairs(type_escapes::run, path, source, expected, name);
    }
}

#[test]
fn type_escapes_reporting_matrix() {
    let angle = "const first = <Invoice><unknown>invoice;
const second = <Invoice>(invoice as unknown);
const third = (<unknown>invoice) as Invoice;
const fourth = <unknown>invoice;
const fifth = <Invoice>invoice;
";
    let deep = format!(
        "const total = value as unknown as {}unknown{};\n",
        "(\n".repeat(1100),
        "\n)".repeat(1100)
    );
    let cases: &[(&str, &str, &str, &[usize])] = &[
        ("declaration files", "billing.d.ts", SCRIPT_ESCAPES, &[]),
        ("angle bracket double assertions", "billing.ts", angle, &[1, 2, 3]),
        ("deeply parenthesized unknown types", "billing.ts", &deep, &[]),
    ];
    for &(name, path, source, expected) in cases {
        expect(type_escapes::run, path, source, expected, Warning, name);
    }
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
        expect(
            type_escapes::run,
            &format!("billing.{suffix}"),
            source,
            &[1, 2],
            Warning,
            suffix,
        );
    }
}
