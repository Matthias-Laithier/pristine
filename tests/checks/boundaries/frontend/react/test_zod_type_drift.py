from pristine.checks.boundaries.frontend.react.zod_type_drift import CHECK
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file


def _run(path: str, source: str, language: str = "typescript") -> list[Finding]:
    return CHECK.run(parse_file(path, source, language))


def test_flags_stem_matched_interface_and_object_type_alias() -> None:
    source = (
        "import { z } from 'zod';\n"
        "export const UserSchema = z.object({ id: z.string(), email: z.string(), name: z.string() });\n"
        "export interface User { id: string; email: string; role?: string; }\n"
        "const orderSchema = z.object({ total: z.number(), currency: z.string() }).strict();\n"
        "export type Order = { total: number; currency: string };\n"
    )
    findings = _run("src/models.ts", source)
    assert [(f.line, f.check_id, f.severity, f.message) for f in findings] == [
        (
            3,
            "STR-16",
            Severity.ERROR,
            "duplicates Zod schema 'UserSchema'; derive the type with 'type User = z.infer<typeof UserSchema>'",
        ),
        (
            5,
            "STR-16",
            Severity.ERROR,
            "duplicates Zod schema 'orderSchema'; derive the type with 'type Order = z.infer<typeof orderSchema>'",
        ),
    ]


def test_flags_exact_three_key_match_with_different_name() -> None:
    source = (
        "import { z } from 'zod';\n"
        "const PayloadSchema = z.object({ id: z.string(), email: z.string(), role: z.string() });\n"
        "export interface AccountRecord { id: string; email: string; role: string; }\n"
        "export interface SmallRecord { id: string; email: string; }\n"
    )
    findings = _run("src/account.ts", source)
    assert [(f.line, f.check_id, f.severity) for f in findings] == [(3, "STR-16", Severity.ERROR)]
    assert "PayloadSchema" in findings[0].message


def test_exempts_coupled_schemas_derived_types_and_props() -> None:
    source = (
        "import { z } from 'zod';\n"
        "export interface Coupled { a: string; b: number; c: boolean; }\n"
        "export const CoupledSchema: z.ZodType<Coupled> = z.object({ a: z.string(), b: z.number(), c: z.boolean() });\n"
        "export interface Sat { x: string; y: number; z: boolean; }\n"
        "export const SatSchema = z.object({ x: z.string(), y: z.number(), z: z.boolean() }) satisfies z.ZodType<Sat>;\n"
        "export const ItemSchema = z.object({ id: z.string(), title: z.string(), price: z.number() });\n"
        "export type Item = z.infer<typeof ItemSchema>;\n"
        "export type ItemIn = z.input<typeof ItemSchema>;\n"
        "export type ItemOut = z.output<typeof ItemSchema>;\n"
        "export interface ItemProps { id: string; title: string; price: number; }\n"
    )
    assert _run("src/items.ts", source) == []


def test_checks_tsx_and_exempts_tests_declarations_and_js() -> None:
    source = (
        "import { z } from 'zod';\n"
        "const FormSchema = z.object({ email: z.string(), password: z.string() });\n"
        "interface Form { email: string; password: string; }\n"
    )
    tsx_findings = _run("src/Form.tsx", source, "tsx")
    assert [(f.line, f.check_id, f.severity) for f in tsx_findings] == [(3, "STR-16", Severity.ERROR)]
    assert _run("src/Form.test.ts", source, "typescript") == []
    assert _run("src/Form.d.ts", source, "typescript") == []
    assert _run("src/form.js", "const FormSchema = z.object({ a: 1, b: 2 });", "javascript") == []


def test_handles_multiline_zod_and_exempts_zod_schema_extends_and_methods() -> None:
    source = (
        "import { z, ZodSchema } from 'zod';\n"
        "export const MultiSchema = z\n"
        "  .object({ id: z.string(), email: z.string() });\n"
        "export interface Multi { id: string; email: string; }\n"
        "export interface Coupled { id: string; email: string; role: string; }\n"
        "export const CoupledSchema: ZodSchema<Coupled> = z.object({ id: z.string(), email: z.string(), role: z.string() });\n"
        "export interface SubMulti extends Coupled { id: string; email: string; }\n"
        "export interface MultiService { id: string; email: string; save(): void; }\n"
        "export type MultiIndex = { id: string; email: string; [key: string]: string };\n"
    )
    findings = _run("src/multi.ts", source)
    assert [(f.line, f.check_id, f.severity) for f in findings] == [(4, "STR-16", Severity.ERROR)]
