from tests.conftest import RunPristine, rule_findings


def test_bans_use_effect_direct_aliased_and_namespace_calls(run_pristine: RunPristine) -> None:
    source = (
        'import React, { useEffect, useEffect as runEffect } from "react";\n'
        "export function Panel() {\n"
        "  useEffect(() => {}, []);\n"
        "  runEffect(() => {}, []);\n"
        "  React.useEffect(() => {}, []);\n"
        "  return <div />;\n"
        "}\n"
    )
    exit_code, report = run_pristine({"Panel.tsx": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-20") == [(3, "error"), (4, "error"), (5, "error")]


def test_bans_use_effect_and_use_layout_effect_in_typescript(run_pristine: RunPristine) -> None:
    source = (
        'import * as ReactLib from "react";\n'
        'import { useLayoutEffect } from "react";\n'
        "export function useBadSync(fn: () => void): void {\n"
        "  ReactLib.useEffect(fn, [fn]);\n"
        "  useLayoutEffect(fn, [fn]);\n"
        "  ReactLib.useLayoutEffect(fn, [fn]);\n"
        "}\n"
    )
    exit_code, report = run_pristine({"useBadSync.ts": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-20") == [(4, "error"), (5, "error"), (6, "error")]


def test_ignores_shadowed_and_non_react_unqualified_use_effect(run_pristine: RunPristine) -> None:
    plain_ts = (
        "export function run(useEffect: () => void) {\n"
        "  useEffect();\n"
        "}\n"
        "declare function useLayoutEffect(fn: () => void): void;\n"
        "export function plain() { useLayoutEffect(() => {}); }\n"
    )
    shadowed_tsx = (
        'import { useEffect } from "react";\n'
        "export function helper(useEffect: () => void) {\n"
        "  useEffect();\n"
        "}\n"
        "export function Box() {\n"
        "  return <div />;\n"
        "}\n"
    )
    exit_code, report = run_pristine({"plain.ts": plain_ts, "Box.tsx": shadowed_tsx})
    assert exit_code == 0
    assert rule_findings(report, "SAFE-20") == []
