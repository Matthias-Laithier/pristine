from tests.conftest import RunPristine, rule_findings


def test_flags_conditional_loop_and_post_return_react_hooks(run_pristine: RunPristine) -> None:
    source = (
        "import { useMemo, useState } from 'react';\n"
        "export function Widget({ ready }: { ready: boolean }) {\n"
        "  if (ready) {\n"
        "    useState(0);\n"
        "  }\n"
        "  if (!ready) {\n"
        "    return null;\n"
        "  }\n"
        "  const value = useMemo(() => 1, []);\n"
        "  return <div>{value}</div>;\n"
        "}\n"
        "export function Clean({ ready }: { ready: boolean }) {\n"
        "  const [count] = useState(0);\n"
        "  const theme = useTheme() ? 'dark' : 'light';\n"
        "  if (!ready) {\n"
        "    return null;\n"
        "  }\n"
        "  return <div>{count}{theme}</div>;\n"
        "}\n"
    )
    exit_code, report = run_pristine({"Widget.tsx": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-25") == [(4, "error"), (9, "error")]


def test_flags_hooks_in_forward_ref_memo_callbacks_and_nullish_coalescing(run_pristine: RunPristine) -> None:
    source = (
        "import React, { forwardRef, memo, useState } from 'react';\n"
        "export const Card = memo(forwardRef(({ cached }: { cached?: number }, _ref) => {\n"
        "  const val = cached ?? useState(0);\n"
        "  const onClick = () => {\n"
        "    useState(1);\n"
        "  };\n"
        "  if (!val) throw new Error('missing');\n"
        "  const [late] = useState(2);\n"
        "  return <button type='button' onClick={onClick}>{late}</button>;\n"
        "}));\n"
    )
    exit_code, report = run_pristine({"Card.tsx": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-25") == [(3, "error"), (5, "error"), (8, "error")]


def test_handles_hoisted_components_helpers_expr_arrows_default_hoc_and_caught_throws(
    run_pristine: RunPristine,
) -> None:
    source = (
        "import { memo, useState } from 'react';\n"
        "export default memo(({ ok }: { ok: boolean }) => {\n"
        "  try { if (!ok) throw new Error('local'); } catch {}\n"
        "  const [count] = useState(0);\n"
        "  function badHelper() { return useState(1); }\n"
        "  if (!ok) return <div onClick={badHelper}>{count}</div>;\n"
        "  return <HoistedChild />;\n"
        "  function HoistedChild() {\n"
        "    const [inner] = useState(2);\n"
        "    return <span>{inner}</span>;\n"
        "  }\n"
        "});\n"
        "export const useCond = (ok: boolean) => ok && useState(0);\n"
        "export function Rethrow({ ok }: { ok: boolean }) {\n"
        "  try { if (!ok) throw new Error('x'); } catch (e) { throw e; }\n"
        "  const [late] = useState(0);\n"
        "  return <div>{late}</div>;\n"
        "}\n"
    )
    exit_code, report = run_pristine({"Edge.tsx": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-25") == [(5, "error"), (13, "error"), (16, "error")]
