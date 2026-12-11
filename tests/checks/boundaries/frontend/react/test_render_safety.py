from pristine.checks.boundaries.frontend.react.render_safety import CHECK, CHECK_ID
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file


def _run(code: str, path: str = "src/App.tsx", language: str = "tsx") -> list[Finding]:
    return CHECK.run(parse_file(path, code, language))


def _lines(findings: list[Finding]) -> list[tuple[int, Severity]]:
    return [(f.line, f.severity) for f in findings]


def test_flags_inline_unstable_context_provider_values() -> None:
    source = (
        "import { createContext } from 'react';\n"
        "const ThemeCtx = createContext(null);\n"
        "export function App() {\n"
        "  return (\n"
        "    <ThemeCtx.Provider value={{ a: 1 }}>\n"
        "      <ThemeCtx.Provider value={[1, 2]}>\n"
        "        <ThemeCtx.Provider value={() => {}}>\n"
        "          <ThemeCtx.Provider value={function () {}}>\n"
        "            <ThemeCtx.Provider value={new Map()} />\n"
        "          </ThemeCtx.Provider>\n"
        "        </ThemeCtx.Provider>\n"
        "      </ThemeCtx.Provider>\n"
        "    </ThemeCtx.Provider>\n"
        "  );\n"
        "}\n"
    )
    findings = _run(source)
    assert all(f.check_id == CHECK_ID for f in findings)
    assert _lines(findings) == [
        (5, Severity.ERROR),
        (6, Severity.ERROR),
        (7, Severity.ERROR),
        (8, Severity.ERROR),
        (9, Severity.ERROR),
    ]


def test_flags_unmemoized_local_context_values_and_allows_stable_ones() -> None:
    source = (
        "import React, { createContext, useMemo, useState } from 'react';\n"
        "const ThemeCtx = createContext(null);\n"
        "const AuthCtx = React.createContext(null);\n"
        "const STATIC_VAL = { ok: true };\n"
        "export function App() {\n"
        "  const localObj = { dark: true };\n"
        "  function localFn() { return 1; }\n"
        "  const memoVal = useMemo(() => ({ ok: true }), []);\n"
        "  const [state] = useState({ ok: true });\n"
        "  return (\n"
        "    <ThemeCtx value={localObj}>\n"
        "      <AuthCtx value={localFn}>\n"
        "        <ThemeCtx.Provider value={memoVal}>\n"
        "          <ThemeCtx value={state}><AuthCtx value={STATIC_VAL} /></ThemeCtx>\n"
        "        </ThemeCtx.Provider>\n"
        "      </AuthCtx>\n"
        "    </ThemeCtx>\n"
        "  );\n"
        "}\n"
    )
    assert _lines(_run(source)) == [(11, Severity.ERROR), (12, Severity.ERROR)]


def test_flags_component_render_allocations_and_exempts_lazy_and_memo() -> None:
    source = (
        "import React, { useMemo, useState } from 'react';\n"
        "const topQc = new QueryClient();\n"
        "function makeSchema() { return z.object({ a: z.string() }); }\n"
        "export function Dashboard() {\n"
        "  const [qc] = useState(new QueryClient());\n"
        "  const [lazyQc] = useState(() => new QueryClient());\n"
        "  const fmt = useMemo(() => new Intl.NumberFormat('en'), []);\n"
        "  const badFmt = new Intl.DateTimeFormat('en');\n"
        "  const schema = z.object({ id: z.string() });\n"
        "  const router = createBrowserRouter([]);\n"
        "  const ctx = React.createContext(null);\n"
        "  const api = axios.create({ baseURL: '/api' });\n"
        "  const onClick = () => { new WebSocket('wss://example.com'); };\n"
        "  return <button onClick={onClick}>{String(Boolean(qc && lazyQc && fmt && badFmt && schema && router && ctx && api && topQc && makeSchema))}</button>;\n"
        "}\n"
    )
    assert _lines(_run(source)) == [
        (5, Severity.ERROR),
        (8, Severity.ERROR),
        (9, Severity.ERROR),
        (10, Severity.ERROR),
        (11, Severity.ERROR),
        (12, Severity.ERROR),
    ]


def test_flags_hook_allocations() -> None:
    source = (
        "export function useRealtime() {\n"
        "  const ws = new WebSocket('wss://example.com');\n"
        "  const es = new EventSource('/events');\n"
        "  const worker = new Worker('/w.js');\n"
        "  const bc = new BroadcastChannel('sync');\n"
        "  const u = z.discriminatedUnion('kind', []);\n"
        "  return { ws, es, worker, bc, u };\n"
        "}\n"
    )
    assert _lines(_run(source, path="src/useRealtime.ts", language="typescript")) == [
        (2, Severity.ERROR),
        (3, Severity.ERROR),
        (4, Severity.ERROR),
        (5, Severity.ERROR),
        (6, Severity.ERROR),
    ]


def test_flags_render_side_effects_and_exempts_callbacks() -> None:
    source = (
        "export function Profile({ id, mutation }: { id: string; mutation: any }) {\n"
        "  fetch('/api/me');\n"
        "  mutation.mutate(id);\n"
        "  mutation.mutateAsync(id);\n"
        "  localStorage.setItem('id', id);\n"
        "  sessionStorage.clear();\n"
        "  setTimeout(() => {}, 100);\n"
        "  queueMicrotask(() => {});\n"
        "  window.scrollTo(0, 0);\n"
        "  document.title = id;\n"
        "  const onClick = () => { fetch('/api/click'); document.title = 'ok'; };\n"
        "  return <button onClick={onClick}>{id}</button>;\n"
        "}\n"
    )
    assert _lines(_run(source)) == [(line, Severity.ERROR) for line in range(2, 11)]


def test_flags_unconditional_state_setter_and_insertion_effect_and_exemptions() -> None:
    source = (
        "import React, { useInsertionEffect, useState } from 'react';\n"
        "export function Counter() {\n"
        "  const [count, setCount] = useState(0);\n"
        "  setCount(1);\n"
        "  if (count === 0) { setCount(2); }\n"
        "  useInsertionEffect(() => {}, []);\n"
        "  return <button onClick={() => setCount(3)}>{count}</button>;\n"
        "}\n"
        "export function useStyleTag() {\n"
        "  React.useInsertionEffect(() => {}, []);\n"
        "}\n"
    )
    assert _lines(_run(source)) == [(6, Severity.ERROR), (4, Severity.ERROR), (10, Severity.ERROR)]
    assert _run(source, path="src/Counter.test.tsx") == []
    assert _run(source, path="src/Counter.d.ts", language="typescript") == []


def test_exempts_plain_pascal_utils_and_module_jsx_and_catches_omitted_slot_and_default_hoc() -> None:
    util_ts = (
        "export function CreateClient() { return new QueryClient(); }\n"
        "export function FormatCurrency(n: number) { return new Intl.NumberFormat('en').format(n); }\n"
        "export function FetchUser(id: string) { return fetch(`/api/${id}`); }\n"
    )
    assert _run(util_ts, path="src/utils.ts", language="typescript") == []

    tsx = (
        "import { createContext, memo, useState } from 'react';\n"
        "const Ctx = createContext(null);\n"
        "const MODULE_EL = <Ctx.Provider value={{ a: 1 }} />;\n"
        "export default memo(() => {\n"
        "  const [, setValue] = useState(0);\n"
        "  setValue(1);\n"
        "  return <div data-x={String(Boolean(MODULE_EL))} />;\n"
        "});\n"
    )
    assert _lines(_run(tsx)) == [(6, Severity.ERROR)]


def test_flags_ref_current_render_access_and_exempts_callbacks_effects_and_lazy_init() -> None:
    source = (
        "import React, { useEffect, useRef } from 'react';\n"
        "export function Counter({ other }: { other: { current: number } }) {\n"
        "  const countRef = useRef(0);\n"
        "  const lazyRef = React.useRef<number | null>(null);\n"
        "  if (lazyRef.current === null) { lazyRef.current = 1; }\n"
        "  if (!lazyRef.current) { lazyRef.current = 2; }\n"
        "  countRef.current = countRef.current + 1;\n"
        "  const snap = countRef.current;\n"
        "  useEffect(() => { countRef.current += 1; }, []);\n"
        "  return <button onClick={() => { countRef.current = 0; }}>{snap + other.current}</button>;\n"
        "}\n"
        "export function useRenderCount() {\n"
        "  const r = useRef(0);\n"
        "  r.current++;\n"
        "  return r.current;\n"
        "}\n"
    )
    findings = _run(source)
    assert _lines(findings) == [(7, Severity.ERROR), (8, Severity.ERROR), (14, Severity.ERROR), (15, Severity.ERROR)]
    assert "writes 'countRef.current'" in findings[0].message
    assert "reads 'countRef.current'" in findings[1].message
