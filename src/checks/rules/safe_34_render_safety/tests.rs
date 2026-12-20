use super::check_render_safety;
use crate::checks::boundaries::frontend_a::common::test_cases;
use crate::checks::boundaries::frontend_a::common::tests::{E, W, lines, parse};
use crate::reports::findings::Finding;
use crate::syntax::Language;

const REF_ACCESS_SOURCE: &str = concat!(
    "import React, { useEffect, useRef } from 'react';\nexport function Counter({ other }: { other: { current: number } }) {\n  const countRef = useRef(0);\n  const lazyRef = React.useRef<number | null>(null);\n  if (lazyRef.current === null) { lazyRef.cu",
    "rrent = 1; }\n  if (!lazyRef.current) { lazyRef.current = 2; }\n  countRef.current = countRef.current + 1;\n  const snap = countRef.current;\n  useEffect(() => { countRef.current += 1; }, []);\n  return <button onClick={() => { countRef.current = 0; ",
    "}}>{snap + other.current}</button>;\n}\nexport function useRenderCount() {\n  const r = useRef(0);\n  r.current++;\n  return r.current;\n}\n",
);

fn run(source: &str, path: &str, language: Language) -> Vec<Finding> {
    check_render_safety(&parse(path, language, source))
}

fn tsx(source: &str) -> Vec<Finding> {
    run(source, "src/App.tsx", Language::Tsx)
}

#[test]
fn safe34_flags_inline_unstable_context_provider_values() {
    let source = concat!(
        "import { createContext } from 'react';\nconst ThemeCtx = createContext(null);\nexport function App() {\n  return (\n    <ThemeCtx.Provider value={{ a: 1 }}>\n      <ThemeCtx.Provider value={[1, 2]}>\n        <ThemeCtx.Provider value={() => {}}>\n    ",
        "      <ThemeCtx.Provider value={function () {}}>\n            <ThemeCtx.Provider value={new Map()} />\n          </ThemeCtx.Provider>\n        </ThemeCtx.Provider>\n      </ThemeCtx.Provider>\n    </ThemeCtx.Provider>\n  );\n}\n",
    );
    let findings = tsx(source);
    assert!(findings.iter().all(|finding| finding.check_id == "SAFE-34"));
    assert_eq!(lines(&findings), (5..=9).map(|line| (line, E)).collect::<Vec<_>>());
}

test_cases! {
source, findings;
    safe34_flags_unmemoized_locals_and_allows_stable_context_values => (tsx, concat!(
        "import React, { createContext, useMemo, useState } from 'react';\nconst ThemeCtx = createContext(null);\nconst AuthCtx = React.createContext(null);\nconst STATIC_VAL = { ok: true };\nexport function App() {\n  const localObj = { dark: true };\n  func",
        "tion localFn() { return 1; }\n  const memoVal = useMemo(() => ({ ok: true }), []);\n  const [state] = useState({ ok: true });\n  return (\n    <ThemeCtx value={localObj}>\n      <AuthCtx value={localFn}>\n        <ThemeCtx.Provider value={memoVal}>\n ",
        "         <ThemeCtx value={state}><AuthCtx value={STATIC_VAL} /></ThemeCtx>\n        </ThemeCtx.Provider>\n      </AuthCtx>\n    </ThemeCtx>\n  );\n}\n",
        ), [(11, E), (12, E)]),
    safe34_flags_render_allocations_and_exempts_lazy_and_memo => (tsx, concat!(
        "import React, { useMemo, useState } from 'react';\nconst topQc = new QueryClient();\nfunction makeSchema() { return z.object({ a: z.string() }); }\nexport function Dashboard() {\n  const [qc] = useState(new QueryClient());\n  const [lazyQc] = useStat",
        "e(() => new QueryClient());\n  const fmt = useMemo(() => new Intl.NumberFormat('en'), []);\n  const badFmt = new Intl.DateTimeFormat('en');\n  const schema = z.object({ id: z.string() });\n  const router = createBrowserRouter([]);\n  const ctx = Reac",
        "t.createContext(null);\n  const api = axios.create({ baseURL: '/api' });\n  const onClick = () => { new WebSocket('wss://example.com'); };\n  return <button onClick={onClick}>{String(Boolean(qc && lazyQc && fmt && badFmt && schema && router && ctx &&",
        " api && topQc && makeSchema))}</button>;\n}\n",
        ), (5..=12)
        .filter(|line| *line != 6 && *line != 7)
        .map(|line| (line, E))
        .collect::<Vec<_>>()),
    safe34_flags_hook_allocations => (|source: &str| run(source, "src/useRealtime.ts", Language::TypeScript), concat!(
        "export function useRealtime() {\n  const ws = new WebSocket('wss://example.com');\n  const es = new EventSource('/events');\n  const worker = new Worker('/w.js');\n  const bc = new BroadcastChannel('sync');\n  const u = z.discriminatedUnion('kind', [",
        "]);\n  return { ws, es, worker, bc, u };\n}\n",
        ), (2..=6).map(|line| (line, E)).collect::<Vec<_>>()),
    safe34_flags_render_side_effects_and_exempts_callbacks => (tsx, concat!(
        "export function Profile({ id, mutation }: { id: string; mutation: any }) {\n  fetch('/api/me');\n  mutation.mutate(id);\n  mutation.mutateAsync(id);\n  localStorage.setItem('id', id);\n  sessionStorage.clear();\n  setTimeout(() => {}, 100);\n  queueM",
        "icrotask(() => {});\n  window.scrollTo(0, 0);\n  document.title = id;\n  const onClick = () => { fetch('/api/click'); document.title = 'ok'; };\n  return <button onClick={onClick}>{id}</button>;\n}\n",
        ), (2..=10).map(|line| (line, E)).collect::<Vec<_>>()),
    safe34_flags_unconditional_setters_insertion_effects_and_exemptions => (tsx, concat!(
        "import React, { useInsertionEffect, useState } from 'react';\nexport function Counter() {\n  const [count, setCount] = useState(0);\n  setCount(1);\n  if (count === 0) { setCount(2); }\n  useInsertionEffect(() => {}, []);\n  return <button onClick={(",
        ") => setCount(3)}>{count}</button>;\n}\nexport function useStyleTag() {\n  React.useInsertionEffect(() => {}, []);\n}\n",
        ), [(6, E), (4, E), (10, E)], {
        assert!(run(source, "src/Counter.test.tsx", Language::Tsx).is_empty());
        assert!(run(source, "src/Counter.d.ts", Language::TypeScript).is_empty());
    }),
    safe34_flags_ref_access_and_exempts_callbacks_effects_and_lazy_init => (tsx, REF_ACCESS_SOURCE, [(7, E), (8, E), (14, E), (15, E)], {
        assert!(findings[0].message.contains("writes 'countRef.current'"));
        assert!(findings[1].message.contains("reads 'countRef.current'"));
        assert!(
                findings
                    .iter()
                    .all(|finding| finding.message.contains("never useEffect"))
            );
    }),
}

#[test]
fn safe34_exempts_plain_utils_and_module_jsx_and_handles_default_hoc() {
    let utils = "export function CreateClient() { return new QueryClient(); }\nexport function FormatCurrency(n: number) { return new Intl.NumberFormat('en').format(n); }\nexport function FetchUser(id: string) { return fetch(`/api/${id}`); }\n";
    assert!(run(utils, "src/utils.ts", Language::TypeScript).is_empty());
    let source = concat!(
        "import { createContext, memo, useState } from 'react';\nconst Ctx = createContext(null);\nconst MODULE_EL = <Ctx.Provider value={{ a: 1 }} />;\nexport default memo(() => {\n  const [, setValue] = useState(0);\n  setValue(1);\n  return <div data-x={St",
        "ring(Boolean(MODULE_EL))} />;\n});\n",
    );
    assert_eq!(lines(&tsx(source)), [(6, E)]);
}

#[test]
fn safe34_allows_async_server_fetch_and_flags_jsx_length_leak() {
    let server = "export default async function LoginPage() {\n  const res = await fetch(\"https://example.com/session\");\n  if (!res.ok) return <div>error</div>;\n  return <div>{await res.text()}</div>;\n}\n";
    assert!(tsx(server).is_empty());
    let length = "export function Panel({ items }: { items: string[] }) {\n  return <div>{items.length && <ul>{items.map((x) => <li>{x}</li>)}</ul>}</div>;\n}\n";
    let findings = tsx(length);
    assert_eq!(lines(&findings), [(2, W)]);
    assert_eq!(
        findings[0].message,
        "JSX 'items.length && ...' renders literal '0' when empty; write 'items.length > 0 && ...' or use a ternary"
    );
}

#[test]
fn safe34_flags_multiline_zod_schema_allocation() {
    let source = "import React from 'react';\nexport function Form() {\n  const schema = z\n    .object({ a: z.string() });\n  return <div>{String(Boolean(schema))}</div>;\n}\n";
    let findings = tsx(source);
    assert_eq!(lines(&findings), vec![(3, E)]);
}
