from pristine.checks.boundaries.frontend.react.component_complexity import CHECK
from pristine.reports.findings import Finding
from pristine.syntax.parsing import parse_file


def _run(source: str, path: str = "src/Profile.tsx", language: str = "tsx") -> list[Finding]:
    return CHECK.run(parse_file(path, source, language))


def _lines_and_severities(findings: list[Finding]) -> list[tuple[int, str]]:
    return [(finding.line, finding.severity.value) for finding in findings]


def test_flags_component_and_hook_use_state_thresholds() -> None:
    source = (
        "import React, { memo, useState } from 'react';\n"
        "export function SmallComponent() {\n"
        "  const [a] = useState(1); const [b] = useState(2); const [c] = useState(3); const [d] = useState(4);\n"
        "  return <div>{a + b + c + d}</div>;\n"
        "}\n"
        "export const MediumForm = memo(() => {\n"
        "  const [a] = useState<number>(1); const [b] = React.useState(2); const [c] = useState(3);\n"
        "  const [d] = useState(4); const [e] = useState(5);\n"
        "  return <div>{a + b + c + d + e}</div>;\n"
        "});\n"
        "export function useBigWizard() {\n"
        "  const [a] = useState(1); const [b] = useState(2); const [c] = useState(3); const [d] = useState(4);\n"
        "  const [e] = useState(5); const [f] = useState(6); const [g] = React.useState(7);\n"
        "  return [a, b, c, d, e, f, g];\n"
        "}\n"
    )
    findings = _run(source)
    assert _lines_and_severities(findings) == [(6, "warning"), (11, "error")]
    assert all(finding.check_id == "STR-18" for finding in findings)


def test_does_not_count_nested_function_state_or_non_component_helpers() -> None:
    source = (
        "import { useState } from 'react';\n"
        "export function Outer() {\n"
        "  const [a] = useState(1); const [b] = useState(2); const [c] = useState(3);\n"
        "  function Inner() {\n"
        "    const [d] = useState(4); const [e] = useState(5); const [f] = useState(6);\n"
        "    return <div>{d + e + f}</div>;\n"
        "  }\n"
        "  return <Inner />;\n"
        "}\n"
        "function helperFactory() {\n"
        "  const [a] = useState(1); const [b] = useState(2); const [c] = useState(3); const [d] = useState(4);\n"
        "  const [e] = useState(5); const [f] = useState(6); const [g] = useState(7);\n"
        "  return [a, b, c, d, e, f, g];\n"
        "}\n"
    )
    assert _run(source) == []


def test_flags_nested_jsx_ternaries_and_allows_flat_or_non_jsx_ternaries() -> None:
    source = (
        "export function View({ a, b }: { a: boolean; b: boolean }) {\n"
        "  const nested = a ? (b ? <span /> : <div />) : <p />;\n"
        "  const chained = a ? <span /> : b ? <div /> : <p />;\n"
        "  const fragment = a ? (b ? <></> : null) : <p />;\n"
        "  const flat = a ? <span className={b ? 'on' : 'off'} /> : <p />;\n"
        "  const plain = a ? (b ? 'x' : 'y') : 'z';\n"
        "  const callback = a ? <List render={() => (b ? <span /> : <div />)} /> : <p />;\n"
        "  return <div>{nested}{chained}{fragment}{flat}{plain}{callback}</div>;\n"
        "}\n"
    )
    findings = _run(source)
    assert _lines_and_severities(findings) == [(2, "warning"), (3, "warning"), (4, "warning")]


def test_exempts_test_files_and_declaration_files() -> None:
    source = (
        "export function Panel({ a, b }: { a: boolean; b: boolean }) {\n"
        "  return a ? (b ? <span /> : <div />) : <p />;\n"
        "}\n"
    )
    assert _run(source, path="src/Panel.test.tsx") == []
    assert _run(source, path="src/Panel.d.ts", language="typescript") == []


def test_checks_default_hoc_and_ignores_callbacks_in_nested_ternaries() -> None:
    source = (
        "import { memo, useState } from 'react';\n"
        "export default memo(({ a, b }: { a: boolean; b: boolean }) => {\n"
        "  const [s1] = useState(1); const [s2] = useState(2); const [s3] = useState(3);\n"
        "  const [s4] = useState(4); const [s5] = useState(5);\n"
        "  const fn = a ? (b ? () => <span /> : () => <div />) : null;\n"
        "  return <div>{s1 + s2 + s3 + s4 + s5}{fn?.()}</div>;\n"
        "});\n"
        "export const useNested = () => useState(useState(useState(useState(useState(0)))));\n"
    )
    assert _lines_and_severities(_run(source)) == [(2, "warning"), (8, "warning")]


def test_flags_boolean_prop_explosion_on_props_interfaces_and_types() -> None:
    source = (
        "interface SmallProps { a?: boolean; b?: boolean; c?: boolean; req: boolean; label?: string; }\n"
        "interface FeatureFlags { a?: boolean; b?: boolean; c?: boolean; d?: boolean; e?: boolean; f?: boolean; }\n"
        "interface ButtonProps {\n"
        "  primary?: boolean;\n"
        "  secondary?: boolean | undefined;\n"
        "  ghost?: undefined | boolean;\n"
        "  danger?: boolean;\n"
        "  disabled: boolean;\n"
        "}\n"
        "type ModalProps = {\n"
        "  a?: boolean; b?: boolean; c?: boolean; d?: boolean; e?: boolean; f?: boolean | undefined;\n"
        "};\n"
    )
    findings = _run(source)
    assert _lines_and_severities(findings) == [(3, "warning"), (10, "error")]
    assert all("boolean prop explosion" in f.message for f in findings)
