use super::*;
use crate::checks::boundaries::frontend_a::common::{test_cases, test_empty_cases};
test_cases! {
source, findings;
    safe35_flags_missing_query_key_dependencies => (|source: &str| tsx("SAFE-35", source), MISSING_QUERY_KEY_SOURCE, [(4, E), (12, E)], {
        assert!(findings[0].message.contains("userId"));
        assert!(findings[1].message.contains("filter") && findings[1].message.contains("limit"));
        assert!(
                ["helper", "signal", "path"]
                    .iter()
                    .all(|word| !findings[1].message.contains(word))
            );
    }),
    safe35_flags_only_independent_serial_suspense_queries => (|source: &str| tsx("SAFE-35", source), concat!(
        "import { useSuspenseQuery } from '@tanstack/react-query';\nexport function Dashboard() {\n  const { data: user } = useSuspenseQuery({\n    queryKey: ['user'],\n    queryFn: ({ signal }) => fetch('/api/user', { signal }),\n  });\n  const stats = useSu",
        "spenseQuery({\n    queryKey: ['stats'],\n    queryFn: ({ signal }) => fetch('/api/stats', { signal }),\n  });\n  const teamId = user.teamId;\n  const team = useSuspenseQuery({\n    queryKey: ['team', teamId],\n    queryFn: ({ signal }) => fetch(`/api",
        "/teams/${teamId}`, { signal }),\n  });\n  return <div>{String(Boolean(stats && team))}</div>;\n}\n",
        ), [(7, W)], {
        assert!(findings[0].message.contains("useSuspenseQueries"));
    }),
    safe35_flags_global_cache_invalidations => (|source: &str| run("SAFE-35", source, "src/cache.ts", Language::TypeScript), concat!(
        "export function resetCaches(queryClient: any, filters: any) {\n  queryClient.invalidateQueries();\n  queryClient.invalidateQueries({});\n  queryClient.invalidateQueries({ refetchType: 'all' });\n  queryClient.invalidateQueries({ queryKey: ['users'] }",
        ");\n  queryClient.invalidateQueries({ predicate: () => true });\n  queryClient.invalidateQueries({ ...filters });\n  queryClient.invalidateQueries(filters);\n}\n",
        ), [(2, E), (3, E), (4, E)]),
    safe35_ignores_method_receivers_but_flags_missing_arguments => (|source: &str| run("SAFE-35", source, "src/useCases.ts", Language::TypeScript), concat!(
        "import { useQuery } from '@tanstack/react-query';\nexport function useCases(api: { list: (id: string) => Promise<unknown> }, caseId: string) {\n  const ok = useQuery({ queryKey: ['cases', caseId], queryFn: () => api.list(caseId) });\n  const bad = us",
        "eQuery({ queryKey: ['cases'], queryFn: () => api.list(caseId) });\n  return [ok, bad];\n}\n",
        ), [(4, E)], {
        assert!(findings[0].message.contains("caseId") && !findings[0].message.contains("api"));
    }),
    safe35_flags_uncancelled_fetch_and_exempts_tests_and_declarations => (|source: &str| run("SAFE-35", source, "src/hooks/useFeed.ts", Language::TypeScript), concat!(
        "import { queryOptions, useInfiniteQuery } from '@tanstack/react-query';\nexport const postsQuery = queryOptions({\n  queryKey: ['posts'],\n  queryFn: () => fetch('/api/posts'),\n});\nexport function useFeed(init: RequestInit) {\n  return useInfiniteQ",
        "uery({\n    queryKey: ['feed', init],\n    queryFn: async ({ signal }) => {\n      await fetch('/api/a', { method: 'GET' });\n      await fetch('/api/b', { signal });\n      await fetch('/api/c', { ...init });\n      return fetch('/api/d', init);\n  ",
        "  },\n  });\n}\n",
        ), [(4, W), (10, W)], {
        assert!(run("SAFE-35", source, "src/hooks/useFeed.test.ts", Language::TypeScript).is_empty());
        assert!(run("SAFE-35", source, "src/hooks/useFeed.d.ts", Language::TypeScript).is_empty());
    }),
    safe35_checks_expression_arrows_quoted_keys_and_hoc_suspense => (|source: &str| tsx("SAFE-35", source), concat!(
        "import { memo } from 'react';\nimport { queryOptions, useQuery, useSuspenseQuery } from '@tanstack/react-query';\nexport const useUser = (id: string) =>\n  useQuery({ 'queryKey': ['user'], 'queryFn': ({ signal }) => fetch(`/api/${id}`, { signal }) })",
        ";\nexport const userOpts = (id: string) =>\n  queryOptions({ queryKey: ['u'], queryFn: ({ signal }) => fetch(new Request(`/api/${id}`, { signal })) });\nexport function useCleanParams(err: string, item: string) {\n  return useQuery({\n    queryKey: [",
        "'items'],\n    queryFn: async () => {\n      try { return [1].map((item) => item); } catch (err) { return String(err); }\n    },\n  });\n}\nexport default memo(() => {\n  const a = useSuspenseQuery({ queryKey: ['a'], queryFn: () => fetch('/api/a') })",
        ";\n  const b = useSuspenseQuery({ queryKey: ['b'], queryFn: () => fetch('/api/b') });\n  return <div>{String(Boolean(a && b))}</div>;\n});\n",
        ), [(4, E), (6, E), (17, W)]),
    safe35_checks_broad_invalidations_and_undefined_signals => (|source: &str| tsx("SAFE-35", source), concat!(
        "import { queryOptions } from '@tanstack/react-query';\nexport function cacheAndSignals(qc: any) {\n  qc.invalidateQueries({ queryKey: undefined });\n  qc.invalidateQueries({ queryKey: [] });\n  qc.invalidateQueries({ queryKey: [], exact: true });\n  ",
        "return queryOptions({\n    queryKey: ['sig'],\n    queryFn: () => Promise.all([\n      fetch('/api/x', { signal: undefined }),\n      fetch(new Request('/api/y', { signal: undefined })),\n    ]),\n  });\n}\n",
        ), [(3, E), (4, E), (9, W), (10, W),]),
    safe35_flags_deprecated_v4_callbacks_and_cache_time => (|source: &str| tsx("SAFE-35", source), DEPRECATED_QUERY_SOURCE, [(5, E), (6, E), (7, E), (13, E),], {
        assert!(
                findings
                    .iter()
                    .all(|finding| finding.message.contains("TanStack Query v5"))
            );
    }),
    safe35_flags_void_query_functions_and_allows_returning_functions => (|source: &str| tsx("SAFE-35", source), VOID_QUERY_SOURCE, [(5, E), (11, E)], {
        assert!(
                findings
                    .iter()
                    .all(|finding| finding.message.contains("queryFn must return data"))
            );
    }),
    safe35_flags_unhandled_mutate_async_and_allows_caught_or_returned => (|source: &str| tsx("SAFE-35", source), UNHANDLED_MUTATE_SOURCE, [(8, W), (9, W), (12, W)]),
    safe35_mutate_async_rules_distinguish_dom_handlers => (|source: &str| tsx("SAFE-35", source), concat!(
        "export function Form({ mutation, run }: { mutation: any; run: (fn: () => Promise<void>) => void }) {\n  return (\n    <form onSubmit={(fd) => run(async () => { await mutation.mutateAsync(fd); })}>\n      <button onClick={() => mutation.mutateAsync({ ",
        "a: 1 })} />\n      <button onClick={async () => { await mutation.mutateAsync({ a: 2 }); }} />\n      <button onClick={async () => { const r = await mutation.mutateAsync({ a: 3 }); return r; }} />\n      <button onClick={() => { return mutation.mutate",
        "Async({ a: 4 }); }} />\n      <button onClick={async () => { try { await mutation.mutateAsync({ a: 5 }); } catch {} }} />\n      <button onClick={() => mutation.mutateAsync({ a: 6 }).catch(() => {})} />\n      <Modal onRecordDecision={async () => { a",
        "wait mutation.mutateAsync({ a: 7 }); }} />\n      <Modal onConfirm={() => mutation.mutateAsync({ a: 8 })} />\n      <Modal onConfirm={() => { mutation.mutateAsync({ a: 9 }); }} />\n    </form>\n  );\n}\n",
        ), [(4, W), (5, W), (6, W), (7, W), (12, W),]),
}

test_empty_cases! {
    safe35_allows_complete_and_opaque_query_keys => (|source: &str| tsx("SAFE-35", source), concat!(
        "import { useQuery } from '@tanstack/react-query';\nexport function UserView({ orgId, filter }: { orgId: string; filter: string }) {\n  const limit = 20;\n  const good = useQuery({\n    queryKey: ['users', orgId, filter, limit],\n    queryFn: ({ signa",
        "l }) => fetch(`/api/${orgId}/${filter}/${limit}`, { signal }),\n  });\n  const queryKey = ['users', orgId];\n  const opaque = useQuery({\n    queryKey,\n    queryFn: ({ signal }) => fetch(`/api/${orgId}`, { signal }),\n  });\n  return <div>{String(Bo",
        "olean(good && opaque))}</div>;\n}\n",
        )),
}

#[test]
fn safe34_flags_inline_unstable_context_provider_values() {
    let source = concat!(
        "import { createContext } from 'react';\nconst ThemeCtx = createContext(null);\nexport function App() {\n  return (\n    <ThemeCtx.Provider value={{ a: 1 }}>\n      <ThemeCtx.Provider value={[1, 2]}>\n        <ThemeCtx.Provider value={() => {}}>\n    ",
        "      <ThemeCtx.Provider value={function () {}}>\n            <ThemeCtx.Provider value={new Map()} />\n          </ThemeCtx.Provider>\n        </ThemeCtx.Provider>\n      </ThemeCtx.Provider>\n    </ThemeCtx.Provider>\n  );\n}\n",
    );
    let findings = tsx("SAFE-34", source);
    assert!(findings.iter().all(|finding| finding.check_id == "SAFE-34"));
    assert_eq!(lines(&findings), (5..=9).map(|line| (line, E)).collect::<Vec<_>>());
}
test_cases! {
source, findings;
    safe34_flags_unmemoized_locals_and_allows_stable_context_values => (|source: &str| tsx("SAFE-34", source), concat!(
        "import React, { createContext, useMemo, useState } from 'react';\nconst ThemeCtx = createContext(null);\nconst AuthCtx = React.createContext(null);\nconst STATIC_VAL = { ok: true };\nexport function App() {\n  const localObj = { dark: true };\n  func",
        "tion localFn() { return 1; }\n  const memoVal = useMemo(() => ({ ok: true }), []);\n  const [state] = useState({ ok: true });\n  return (\n    <ThemeCtx value={localObj}>\n      <AuthCtx value={localFn}>\n        <ThemeCtx.Provider value={memoVal}>\n ",
        "         <ThemeCtx value={state}><AuthCtx value={STATIC_VAL} /></ThemeCtx>\n        </ThemeCtx.Provider>\n      </AuthCtx>\n    </ThemeCtx>\n  );\n}\n",
        ), [(11, E), (12, E)]),
    safe34_flags_render_allocations_and_exempts_lazy_and_memo => (|source: &str| tsx("SAFE-34", source), concat!(
        "import React, { useMemo, useState } from 'react';\nconst topQc = new QueryClient();\nfunction makeSchema() { return z.object({ a: z.string() }); }\nexport function Dashboard() {\n  const [qc] = useState(new QueryClient());\n  const [lazyQc] = useStat",
        "e(() => new QueryClient());\n  const fmt = useMemo(() => new Intl.NumberFormat('en'), []);\n  const badFmt = new Intl.DateTimeFormat('en');\n  const schema = z.object({ id: z.string() });\n  const router = createBrowserRouter([]);\n  const ctx = Reac",
        "t.createContext(null);\n  const api = axios.create({ baseURL: '/api' });\n  const onClick = () => { new WebSocket('wss://example.com'); };\n  return <button onClick={onClick}>{String(Boolean(qc && lazyQc && fmt && badFmt && schema && router && ctx &&",
        " api && topQc && makeSchema))}</button>;\n}\n",
        ), (5..=12)
        .filter(|line| *line != 6 && *line != 7)
        .map(|line| (line, E))
        .collect::<Vec<_>>()),
    safe34_flags_hook_allocations => (|source: &str| run("SAFE-34", source, "src/useRealtime.ts", Language::TypeScript), concat!(
        "export function useRealtime() {\n  const ws = new WebSocket('wss://example.com');\n  const es = new EventSource('/events');\n  const worker = new Worker('/w.js');\n  const bc = new BroadcastChannel('sync');\n  const u = z.discriminatedUnion('kind', [",
        "]);\n  return { ws, es, worker, bc, u };\n}\n",
        ), (2..=6).map(|line| (line, E)).collect::<Vec<_>>()),
    safe34_flags_render_side_effects_and_exempts_callbacks => (|source: &str| tsx("SAFE-34", source), concat!(
        "export function Profile({ id, mutation }: { id: string; mutation: any }) {\n  fetch('/api/me');\n  mutation.mutate(id);\n  mutation.mutateAsync(id);\n  localStorage.setItem('id', id);\n  sessionStorage.clear();\n  setTimeout(() => {}, 100);\n  queueM",
        "icrotask(() => {});\n  window.scrollTo(0, 0);\n  document.title = id;\n  const onClick = () => { fetch('/api/click'); document.title = 'ok'; };\n  return <button onClick={onClick}>{id}</button>;\n}\n",
        ), (2..=10).map(|line| (line, E)).collect::<Vec<_>>()),
    safe34_flags_unconditional_setters_insertion_effects_and_exemptions => (|source: &str| tsx("SAFE-34", source), concat!(
        "import React, { useInsertionEffect, useState } from 'react';\nexport function Counter() {\n  const [count, setCount] = useState(0);\n  setCount(1);\n  if (count === 0) { setCount(2); }\n  useInsertionEffect(() => {}, []);\n  return <button onClick={(",
        ") => setCount(3)}>{count}</button>;\n}\nexport function useStyleTag() {\n  React.useInsertionEffect(() => {}, []);\n}\n",
        ), [(6, E), (4, E), (10, E)], {
        assert!(run("SAFE-34", source, "src/Counter.test.tsx", Language::Tsx).is_empty());
        assert!(run("SAFE-34", source, "src/Counter.d.ts", Language::TypeScript).is_empty());
    }),
    safe34_flags_ref_access_and_exempts_callbacks_effects_and_lazy_init => (|source: &str| tsx("SAFE-34", source), REF_ACCESS_SOURCE, [(7, E), (8, E), (14, E), (15, E)], {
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
    assert!(run("SAFE-34", utils, "src/utils.ts", Language::TypeScript).is_empty());
    let source = concat!(
        "import { createContext, memo, useState } from 'react';\nconst Ctx = createContext(null);\nconst MODULE_EL = <Ctx.Provider value={{ a: 1 }} />;\nexport default memo(() => {\n  const [, setValue] = useState(0);\n  setValue(1);\n  return <div data-x={St",
        "ring(Boolean(MODULE_EL))} />;\n});\n",
    );
    assert_eq!(lines(&tsx("SAFE-34", source)), [(6, E)]);
}

#[test]
fn safe34_allows_async_server_fetch_and_flags_jsx_length_leak() {
    let server = "export default async function LoginPage() {\n  const res = await fetch(\"https://example.com/session\");\n  if (!res.ok) return <div>error</div>;\n  return <div>{await res.text()}</div>;\n}\n";
    assert!(tsx("SAFE-34", server).is_empty());
    let length = "export function Panel({ items }: { items: string[] }) {\n  return <div>{items.length && <ul>{items.map((x) => <li>{x}</li>)}</ul>}</div>;\n}\n";
    let findings = tsx("SAFE-34", length);
    assert_eq!(lines(&findings), [(2, W)]);
    assert_eq!(
        findings[0].message,
        "JSX 'items.length && ...' renders literal '0' when empty; write 'items.length > 0 && ...' or use a ternary"
    );
}
