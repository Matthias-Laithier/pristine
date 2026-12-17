use crate::checks::definitions::CheckLanguages;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

use super::FILE_CHECKS;

struct TestDir(std::path::PathBuf);

impl TestDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("pristine-frontend-b-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create test directory");
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(check_id: &str, source: &str, path: &str, language: Language) -> Vec<Finding> {
    let check = FILE_CHECKS
        .iter()
        .find(|check| check.check_id == check_id)
        .expect("registered check");
    let parsed = ParsedFile::parse(
        path.to_string(),
        language,
        source.to_string(),
        crate::files::is_test_path(path),
    )
    .expect("parse test source");
    (check.run)(&parsed)
}

fn tsx(check_id: &str, source: &str) -> Vec<Finding> {
    run(check_id, source, "src/App.tsx", Language::Tsx)
}

fn lines(findings: &[Finding]) -> Vec<(usize, Severity)> {
    findings
        .iter()
        .map(|finding| (finding.line, finding.severity))
        .collect()
}

#[test]
fn exports_exact_check_metadata() {
    assert_eq!(FILE_CHECKS.len(), 4);
    assert_eq!(
        FILE_CHECKS.iter().map(|check| check.check_id).collect::<Vec<_>>(),
        ["SAFE-34", "SAFE-35", "SAFE-36", "SAFE-41"]
    );
    assert!(
        FILE_CHECKS
            .iter()
            .all(|check| check.languages == CheckLanguages::ScriptOnly)
    );
    assert_eq!(
        FILE_CHECKS[0].title,
        "React Render Purity, Context Stability, and Allocations"
    );
    assert_eq!(
        FILE_CHECKS[1].title,
        "TanStack Query Keys, Cancellation, and Waterfalls"
    );
    assert_eq!(FILE_CHECKS[2].title, "UI Network Isolation and React Router Hygiene");
    assert_eq!(FILE_CHECKS[3].title, "React, Next.js, and Frontend Agent Patterns");
}

#[test]
fn safe34_flags_inline_unstable_context_provider_values() {
    let source = concat!(
        "import { createContext } from 'react';\n",
        "const ThemeCtx = createContext(null);\n",
        "export function App() {\n",
        "  return (\n",
        "    <ThemeCtx.Provider value={{ a: 1 }}>\n",
        "      <ThemeCtx.Provider value={[1, 2]}>\n",
        "        <ThemeCtx.Provider value={() => {}}>\n",
        "          <ThemeCtx.Provider value={function () {}}>\n",
        "            <ThemeCtx.Provider value={new Map()} />\n",
        "          </ThemeCtx.Provider>\n",
        "        </ThemeCtx.Provider>\n",
        "      </ThemeCtx.Provider>\n",
        "    </ThemeCtx.Provider>\n",
        "  );\n",
        "}\n",
    );
    let findings = tsx("SAFE-34", source);
    assert!(findings.iter().all(|finding| finding.check_id == "SAFE-34"));
    assert_eq!(
        lines(&findings),
        (5..=9).map(|line| (line, Severity::Error)).collect::<Vec<_>>()
    );
}

#[test]
fn safe34_flags_unmemoized_locals_and_allows_stable_context_values() {
    let source = concat!(
        "import React, { createContext, useMemo, useState } from 'react';\n",
        "const ThemeCtx = createContext(null);\n",
        "const AuthCtx = React.createContext(null);\n",
        "const STATIC_VAL = { ok: true };\n",
        "export function App() {\n",
        "  const localObj = { dark: true };\n",
        "  function localFn() { return 1; }\n",
        "  const memoVal = useMemo(() => ({ ok: true }), []);\n",
        "  const [state] = useState({ ok: true });\n",
        "  return (\n",
        "    <ThemeCtx value={localObj}>\n",
        "      <AuthCtx value={localFn}>\n",
        "        <ThemeCtx.Provider value={memoVal}>\n",
        "          <ThemeCtx value={state}><AuthCtx value={STATIC_VAL} /></ThemeCtx>\n",
        "        </ThemeCtx.Provider>\n",
        "      </AuthCtx>\n",
        "    </ThemeCtx>\n",
        "  );\n",
        "}\n",
    );
    assert_eq!(
        lines(&tsx("SAFE-34", source)),
        [(11, Severity::Error), (12, Severity::Error)]
    );
}

#[test]
fn safe34_flags_render_allocations_and_exempts_lazy_and_memo() {
    let source = concat!(
        "import React, { useMemo, useState } from 'react';\n",
        "const topQc = new QueryClient();\n",
        "function makeSchema() { return z.object({ a: z.string() }); }\n",
        "export function Dashboard() {\n",
        "  const [qc] = useState(new QueryClient());\n",
        "  const [lazyQc] = useState(() => new QueryClient());\n",
        "  const fmt = useMemo(() => new Intl.NumberFormat('en'), []);\n",
        "  const badFmt = new Intl.DateTimeFormat('en');\n",
        "  const schema = z.object({ id: z.string() });\n",
        "  const router = createBrowserRouter([]);\n",
        "  const ctx = React.createContext(null);\n",
        "  const api = axios.create({ baseURL: '/api' });\n",
        "  const onClick = () => { new WebSocket('wss://example.com'); };\n",
        "  return <button onClick={onClick}>{String(Boolean(qc && lazyQc && fmt && badFmt && schema && router && ctx && api && topQc && makeSchema))}</button>;\n",
        "}\n",
    );
    assert_eq!(
        lines(&tsx("SAFE-34", source)),
        (5..=12)
            .filter(|line| *line != 6 && *line != 7)
            .map(|line| (line, Severity::Error))
            .collect::<Vec<_>>()
    );
}

#[test]
fn safe34_flags_hook_allocations() {
    let source = concat!(
        "export function useRealtime() {\n",
        "  const ws = new WebSocket('wss://example.com');\n",
        "  const es = new EventSource('/events');\n",
        "  const worker = new Worker('/w.js');\n",
        "  const bc = new BroadcastChannel('sync');\n",
        "  const u = z.discriminatedUnion('kind', []);\n",
        "  return { ws, es, worker, bc, u };\n",
        "}\n",
    );
    assert_eq!(
        lines(&run("SAFE-34", source, "src/useRealtime.ts", Language::TypeScript)),
        (2..=6).map(|line| (line, Severity::Error)).collect::<Vec<_>>()
    );
}

#[test]
fn safe34_flags_render_side_effects_and_exempts_callbacks() {
    let source = concat!(
        "export function Profile({ id, mutation }: { id: string; mutation: any }) {\n",
        "  fetch('/api/me');\n",
        "  mutation.mutate(id);\n",
        "  mutation.mutateAsync(id);\n",
        "  localStorage.setItem('id', id);\n",
        "  sessionStorage.clear();\n",
        "  setTimeout(() => {}, 100);\n",
        "  queueMicrotask(() => {});\n",
        "  window.scrollTo(0, 0);\n",
        "  document.title = id;\n",
        "  const onClick = () => { fetch('/api/click'); document.title = 'ok'; };\n",
        "  return <button onClick={onClick}>{id}</button>;\n",
        "}\n",
    );
    assert_eq!(
        lines(&tsx("SAFE-34", source)),
        (2..=10).map(|line| (line, Severity::Error)).collect::<Vec<_>>()
    );
}

#[test]
fn safe34_flags_unconditional_setters_insertion_effects_and_exemptions() {
    let source = concat!(
        "import React, { useInsertionEffect, useState } from 'react';\n",
        "export function Counter() {\n",
        "  const [count, setCount] = useState(0);\n",
        "  setCount(1);\n",
        "  if (count === 0) { setCount(2); }\n",
        "  useInsertionEffect(() => {}, []);\n",
        "  return <button onClick={() => setCount(3)}>{count}</button>;\n",
        "}\n",
        "export function useStyleTag() {\n",
        "  React.useInsertionEffect(() => {}, []);\n",
        "}\n",
    );
    assert_eq!(
        lines(&tsx("SAFE-34", source)),
        [(6, Severity::Error), (4, Severity::Error), (10, Severity::Error)]
    );
    assert!(run("SAFE-34", source, "src/Counter.test.tsx", Language::Tsx).is_empty());
    assert!(run("SAFE-34", source, "src/Counter.d.ts", Language::TypeScript).is_empty());
}

#[test]
fn safe34_exempts_plain_utils_and_module_jsx_and_handles_default_hoc() {
    let utils = concat!(
        "export function CreateClient() { return new QueryClient(); }\n",
        "export function FormatCurrency(n: number) { return new Intl.NumberFormat('en').format(n); }\n",
        "export function FetchUser(id: string) { return fetch(`/api/${id}`); }\n",
    );
    assert!(run("SAFE-34", utils, "src/utils.ts", Language::TypeScript).is_empty());
    let source = concat!(
        "import { createContext, memo, useState } from 'react';\n",
        "const Ctx = createContext(null);\n",
        "const MODULE_EL = <Ctx.Provider value={{ a: 1 }} />;\n",
        "export default memo(() => {\n",
        "  const [, setValue] = useState(0);\n",
        "  setValue(1);\n",
        "  return <div data-x={String(Boolean(MODULE_EL))} />;\n",
        "});\n",
    );
    assert_eq!(lines(&tsx("SAFE-34", source)), [(6, Severity::Error)]);
}

#[test]
fn safe34_flags_ref_access_and_exempts_callbacks_effects_and_lazy_init() {
    let source = concat!(
        "import React, { useEffect, useRef } from 'react';\n",
        "export function Counter({ other }: { other: { current: number } }) {\n",
        "  const countRef = useRef(0);\n",
        "  const lazyRef = React.useRef<number | null>(null);\n",
        "  if (lazyRef.current === null) { lazyRef.current = 1; }\n",
        "  if (!lazyRef.current) { lazyRef.current = 2; }\n",
        "  countRef.current = countRef.current + 1;\n",
        "  const snap = countRef.current;\n",
        "  useEffect(() => { countRef.current += 1; }, []);\n",
        "  return <button onClick={() => { countRef.current = 0; }}>{snap + other.current}</button>;\n",
        "}\n",
        "export function useRenderCount() {\n",
        "  const r = useRef(0);\n",
        "  r.current++;\n",
        "  return r.current;\n",
        "}\n",
    );
    let findings = tsx("SAFE-34", source);
    assert_eq!(
        lines(&findings),
        [
            (7, Severity::Error),
            (8, Severity::Error),
            (14, Severity::Error),
            (15, Severity::Error)
        ]
    );
    assert!(findings[0].message.contains("writes 'countRef.current'"));
    assert!(findings[1].message.contains("reads 'countRef.current'"));
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("never useEffect"))
    );
}

#[test]
fn safe34_allows_async_server_fetch_and_flags_jsx_length_leak() {
    let server = concat!(
        "export default async function LoginPage() {\n",
        "  const res = await fetch(\"https://example.com/session\");\n",
        "  if (!res.ok) return <div>error</div>;\n",
        "  return <div>{await res.text()}</div>;\n",
        "}\n",
    );
    assert!(tsx("SAFE-34", server).is_empty());
    let length = concat!(
        "export function Panel({ items }: { items: string[] }) {\n",
        "  return <div>{items.length && <ul>{items.map((x) => <li>{x}</li>)}</ul>}</div>;\n",
        "}\n",
    );
    let findings = tsx("SAFE-34", length);
    assert_eq!(lines(&findings), [(2, Severity::Warning)]);
    assert_eq!(
        findings[0].message,
        "JSX 'items.length && ...' renders literal '0' when empty; write 'items.length > 0 && ...' or use a ternary"
    );
}

#[test]
fn safe35_flags_missing_query_key_dependencies() {
    let source = concat!(
        "import { useQuery, queryOptions } from '@tanstack/react-query';\n",
        "const API_URL = '/api';\n",
        "function userOpts(userId: string) {\n",
        "  return queryOptions({\n",
        "    queryKey: ['user'],\n",
        "    queryFn: ({ signal }) => fetch(`${API_URL}/${userId}`, { signal }),\n",
        "  });\n",
        "}\n",
        "export function UserView({ orgId, filter }: { orgId: string; filter: string }) {\n",
        "  const limit = 20;\n",
        "  const helper = (x: string) => x;\n",
        "  const bad = useQuery({\n",
        "    queryKey: ['users', orgId],\n",
        "    queryFn({ signal }) {\n",
        "      const path = helper(filter);\n",
        "      return fetch(`${API_URL}/${orgId}/${path}?limit=${limit}`, { signal });\n",
        "    },\n",
        "  });\n",
        "  return <div>{String(Boolean(bad && userOpts))}</div>;\n",
        "}\n",
    );
    let findings = tsx("SAFE-35", source);
    assert_eq!(lines(&findings), [(4, Severity::Error), (12, Severity::Error)]);
    assert!(findings[0].message.contains("userId"));
    assert!(findings[1].message.contains("filter") && findings[1].message.contains("limit"));
    assert!(
        ["helper", "signal", "path"]
            .iter()
            .all(|word| !findings[1].message.contains(word))
    );
}

#[test]
fn safe35_allows_complete_and_opaque_query_keys() {
    let source = concat!(
        "import { useQuery } from '@tanstack/react-query';\n",
        "export function UserView({ orgId, filter }: { orgId: string; filter: string }) {\n",
        "  const limit = 20;\n",
        "  const good = useQuery({\n",
        "    queryKey: ['users', orgId, filter, limit],\n",
        "    queryFn: ({ signal }) => fetch(`/api/${orgId}/${filter}/${limit}`, { signal }),\n",
        "  });\n",
        "  const queryKey = ['users', orgId];\n",
        "  const opaque = useQuery({\n",
        "    queryKey,\n",
        "    queryFn: ({ signal }) => fetch(`/api/${orgId}`, { signal }),\n",
        "  });\n",
        "  return <div>{String(Boolean(good && opaque))}</div>;\n",
        "}\n",
    );
    assert!(tsx("SAFE-35", source).is_empty());
}

#[test]
fn safe35_flags_only_independent_serial_suspense_queries() {
    let source = concat!(
        "import { useSuspenseQuery } from '@tanstack/react-query';\n",
        "export function Dashboard() {\n",
        "  const { data: user } = useSuspenseQuery({\n",
        "    queryKey: ['user'],\n",
        "    queryFn: ({ signal }) => fetch('/api/user', { signal }),\n",
        "  });\n",
        "  const stats = useSuspenseQuery({\n",
        "    queryKey: ['stats'],\n",
        "    queryFn: ({ signal }) => fetch('/api/stats', { signal }),\n",
        "  });\n",
        "  const teamId = user.teamId;\n",
        "  const team = useSuspenseQuery({\n",
        "    queryKey: ['team', teamId],\n",
        "    queryFn: ({ signal }) => fetch(`/api/teams/${teamId}`, { signal }),\n",
        "  });\n",
        "  return <div>{String(Boolean(stats && team))}</div>;\n",
        "}\n",
    );
    let findings = tsx("SAFE-35", source);
    assert_eq!(lines(&findings), [(7, Severity::Warning)]);
    assert!(findings[0].message.contains("useSuspenseQueries"));
}

#[test]
fn safe35_flags_global_cache_invalidations() {
    let source = concat!(
        "export function resetCaches(queryClient: any, filters: any) {\n",
        "  queryClient.invalidateQueries();\n",
        "  queryClient.invalidateQueries({});\n",
        "  queryClient.invalidateQueries({ refetchType: 'all' });\n",
        "  queryClient.invalidateQueries({ queryKey: ['users'] });\n",
        "  queryClient.invalidateQueries({ predicate: () => true });\n",
        "  queryClient.invalidateQueries({ ...filters });\n",
        "  queryClient.invalidateQueries(filters);\n",
        "}\n",
    );
    assert_eq!(
        lines(&run("SAFE-35", source, "src/cache.ts", Language::TypeScript)),
        [(2, Severity::Error), (3, Severity::Error), (4, Severity::Error)]
    );
}

#[test]
fn safe35_ignores_method_receivers_but_flags_missing_arguments() {
    let source = concat!(
        "import { useQuery } from '@tanstack/react-query';\n",
        "export function useCases(api: { list: (id: string) => Promise<unknown> }, caseId: string) {\n",
        "  const ok = useQuery({ queryKey: ['cases', caseId], queryFn: () => api.list(caseId) });\n",
        "  const bad = useQuery({ queryKey: ['cases'], queryFn: () => api.list(caseId) });\n",
        "  return [ok, bad];\n",
        "}\n",
    );
    let findings = run("SAFE-35", source, "src/useCases.ts", Language::TypeScript);
    assert_eq!(lines(&findings), [(4, Severity::Error)]);
    assert!(findings[0].message.contains("caseId") && !findings[0].message.contains("api"));
}

#[test]
fn safe35_flags_uncancelled_fetch_and_exempts_tests_and_declarations() {
    let source = concat!(
        "import { queryOptions, useInfiniteQuery } from '@tanstack/react-query';\n",
        "export const postsQuery = queryOptions({\n",
        "  queryKey: ['posts'],\n",
        "  queryFn: () => fetch('/api/posts'),\n",
        "});\n",
        "export function useFeed(init: RequestInit) {\n",
        "  return useInfiniteQuery({\n",
        "    queryKey: ['feed', init],\n",
        "    queryFn: async ({ signal }) => {\n",
        "      await fetch('/api/a', { method: 'GET' });\n",
        "      await fetch('/api/b', { signal });\n",
        "      await fetch('/api/c', { ...init });\n",
        "      return fetch('/api/d', init);\n",
        "    },\n",
        "  });\n",
        "}\n",
    );
    let findings = run("SAFE-35", source, "src/hooks/useFeed.ts", Language::TypeScript);
    assert_eq!(lines(&findings), [(4, Severity::Warning), (10, Severity::Warning)]);
    assert!(run("SAFE-35", source, "src/hooks/useFeed.test.ts", Language::TypeScript).is_empty());
    assert!(run("SAFE-35", source, "src/hooks/useFeed.d.ts", Language::TypeScript).is_empty());
}

#[test]
fn safe35_checks_expression_arrows_quoted_keys_and_hoc_suspense() {
    let source = concat!(
        "import { memo } from 'react';\n",
        "import { queryOptions, useQuery, useSuspenseQuery } from '@tanstack/react-query';\n",
        "export const useUser = (id: string) =>\n",
        "  useQuery({ 'queryKey': ['user'], 'queryFn': ({ signal }) => fetch(`/api/${id}`, { signal }) });\n",
        "export const userOpts = (id: string) =>\n",
        "  queryOptions({ queryKey: ['u'], queryFn: ({ signal }) => fetch(new Request(`/api/${id}`, { signal })) });\n",
        "export function useCleanParams(err: string, item: string) {\n",
        "  return useQuery({\n",
        "    queryKey: ['items'],\n",
        "    queryFn: async () => {\n",
        "      try { return [1].map((item) => item); } catch (err) { return String(err); }\n",
        "    },\n",
        "  });\n",
        "}\n",
        "export default memo(() => {\n",
        "  const a = useSuspenseQuery({ queryKey: ['a'], queryFn: () => fetch('/api/a') });\n",
        "  const b = useSuspenseQuery({ queryKey: ['b'], queryFn: () => fetch('/api/b') });\n",
        "  return <div>{String(Boolean(a && b))}</div>;\n",
        "});\n",
    );
    assert_eq!(
        lines(&tsx("SAFE-35", source)),
        [(4, Severity::Error), (6, Severity::Error), (17, Severity::Warning)]
    );
}

#[test]
fn safe35_checks_broad_invalidations_and_undefined_signals() {
    let source = concat!(
        "import { queryOptions } from '@tanstack/react-query';\n",
        "export function cacheAndSignals(qc: any) {\n",
        "  qc.invalidateQueries({ queryKey: undefined });\n",
        "  qc.invalidateQueries({ queryKey: [] });\n",
        "  qc.invalidateQueries({ queryKey: [], exact: true });\n",
        "  return queryOptions({\n",
        "    queryKey: ['sig'],\n",
        "    queryFn: () => Promise.all([\n",
        "      fetch('/api/x', { signal: undefined }),\n",
        "      fetch(new Request('/api/y', { signal: undefined })),\n",
        "    ]),\n",
        "  });\n",
        "}\n",
    );
    assert_eq!(
        lines(&tsx("SAFE-35", source)),
        [
            (3, Severity::Error),
            (4, Severity::Error),
            (9, Severity::Warning),
            (10, Severity::Warning),
        ]
    );
}

#[test]
fn safe35_flags_deprecated_v4_callbacks_and_cache_time() {
    let source = concat!(
        "import { useQuery, queryOptions, useMutation } from '@tanstack/react-query';\n",
        "export const opts = queryOptions({\n",
        "  queryKey: ['a'],\n",
        "  queryFn: ({ signal }) => fetch('/a', { signal }),\n",
        "  onSuccess: () => {},\n",
        "  onError: () => {},\n",
        "  cacheTime: 5000,\n",
        "});\n",
        "export function View() {\n",
        "  const q = useQuery({\n",
        "    queryKey: ['b'],\n",
        "    queryFn: ({ signal }) => fetch('/b', { signal }),\n",
        "    onSettled: () => {},\n",
        "  });\n",
        "  const m = useMutation({ mutationFn: async () => 1, onSuccess: () => {}, onError: () => {}, onSettled: () => {} });\n",
        "  return <div>{String(Boolean(q && m))}</div>;\n",
        "}\n",
    );
    let findings = tsx("SAFE-35", source);
    assert_eq!(
        lines(&findings),
        [
            (5, Severity::Error),
            (6, Severity::Error),
            (7, Severity::Error),
            (13, Severity::Error),
        ]
    );
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("TanStack Query v5"))
    );
}

#[test]
fn safe35_flags_void_query_functions_and_allows_returning_functions() {
    let source = concat!(
        "import { useQuery, useInfiniteQuery } from '@tanstack/react-query';\n",
        "export function Feed() {\n",
        "  const a = useQuery({\n",
        "    queryKey: ['a'],\n",
        "    queryFn: async ({ signal }) => {\n",
        "      await fetch('/api/a', { signal });\n",
        "    },\n",
        "  });\n",
        "  const b = useInfiniteQuery({\n",
        "    queryKey: ['b'],\n",
        "    queryFn: async ({ signal }) => {\n",
        "      const inner = () => 1;\n",
        "      await fetch('/api/b', { signal });\n",
        "      if (inner()) return;\n",
        "    },\n",
        "  });\n",
        "  const c = useQuery({ queryKey: ['c'], queryFn: ({ signal }) => fetch('/api/c', { signal }) });\n",
        "  const d = useQuery({ queryKey: ['d'], queryFn: async ({ signal }) => { return fetch('/api/d', { signal }); } });\n",
        "  return <div>{String(Boolean(a && b && c && d))}</div>;\n",
        "}\n",
    );
    let findings = tsx("SAFE-35", source);
    assert_eq!(lines(&findings), [(5, Severity::Error), (11, Severity::Error)]);
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("queryFn must return data"))
    );
}

#[test]
fn safe35_flags_unhandled_mutate_async_and_allows_caught_or_returned() {
    let source = concat!(
        "export function Editor({ mutation }: { mutation: any }) {\n",
        "  async function goodAwaitedHelper() {\n",
        "    await mutation.mutateAsync({ a: 1 });\n",
        "    const res = await mutation.mutateAsync({ a: 2 });\n",
        "    return res;\n",
        "  }\n",
        "  function badBareStatements() {\n",
        "    mutation.mutateAsync({ a: 3 });\n",
        "    void mutation.mutateAsync({ a: 4 });\n",
        "  }\n",
        "  async function badVoidAwait() {\n",
        "    void (await mutation.mutateAsync({ a: 5 }));\n",
        "  }\n",
        "  async function goodTry() {\n",
        "    try { await mutation.mutateAsync({ a: 6 }); } catch {}\n",
        "  }\n",
        "  function goodCatch() {\n",
        "    mutation.mutateAsync({ a: 7 }).catch(() => {});\n",
        "    mutation.mutateAsync({ a: 8 }).then(() => {}, () => {});\n",
        "  }\n",
        "  const goodReturn = () => mutation.mutateAsync({ a: 9 });\n",
        "  async function goodReturnStmt() { return await mutation.mutateAsync({ a: 10 }); }\n",
        "  return <div>{String(Boolean(goodAwaitedHelper && badBareStatements && badVoidAwait && goodTry && goodCatch && goodReturn && goodReturnStmt))}</div>;\n",
        "}\n",
    );
    let findings = tsx("SAFE-35", source);
    assert_eq!(
        lines(&findings),
        [(8, Severity::Warning), (9, Severity::Warning), (12, Severity::Warning)]
    );
}

#[test]
fn safe35_mutate_async_rules_distinguish_dom_handlers() {
    let source = concat!(
        "export function Form({ mutation, run }: { mutation: any; run: (fn: () => Promise<void>) => void }) {\n",
        "  return (\n",
        "    <form onSubmit={(fd) => run(async () => { await mutation.mutateAsync(fd); })}>\n",
        "      <button onClick={() => mutation.mutateAsync({ a: 1 })} />\n",
        "      <button onClick={async () => { await mutation.mutateAsync({ a: 2 }); }} />\n",
        "      <button onClick={async () => { const r = await mutation.mutateAsync({ a: 3 }); return r; }} />\n",
        "      <button onClick={() => { return mutation.mutateAsync({ a: 4 }); }} />\n",
        "      <button onClick={async () => { try { await mutation.mutateAsync({ a: 5 }); } catch {} }} />\n",
        "      <button onClick={() => mutation.mutateAsync({ a: 6 }).catch(() => {})} />\n",
        "      <Modal onRecordDecision={async () => { await mutation.mutateAsync({ a: 7 }); }} />\n",
        "      <Modal onConfirm={() => mutation.mutateAsync({ a: 8 })} />\n",
        "      <Modal onConfirm={() => { mutation.mutateAsync({ a: 9 }); }} />\n",
        "    </form>\n",
        "  );\n",
        "}\n",
    );
    assert_eq!(
        lines(&tsx("SAFE-35", source)),
        [
            (4, Severity::Warning),
            (5, Severity::Warning),
            (6, Severity::Warning),
            (7, Severity::Warning),
            (12, Severity::Warning),
        ]
    );
}

const NETWORK_UI_SOURCE: &str = concat!(
    "export function Feed() {\n",
    "  const load = () => {\n",
    "    fetch('/api/items');\n",
    "    window.fetch('/api/items');\n",
    "    globalThis.fetch('/api/items');\n",
    "    new WebSocket('wss://example.com');\n",
    "    new EventSource('/events');\n",
    "    new XMLHttpRequest();\n",
    "  };\n",
    "  return <button onClick={load}>Load</button>;\n",
    "}\n",
);

#[test]
fn safe36_flags_direct_network_calls_in_jsx_ui_components() {
    let findings = run("SAFE-36", NETWORK_UI_SOURCE, "src/components/Feed.tsx", Language::Tsx);
    assert!(findings.iter().all(|finding| finding.check_id == "SAFE-36"));
    assert_eq!(
        lines(&findings),
        (3..=8).map(|line| (line, Severity::Error)).collect::<Vec<_>>()
    );
    assert!(tsx("SAFE-36", "export function go() { return fetch('/api/x'); }\n").is_empty());
    assert!(
        run(
            "SAFE-36",
            "export function go() { return fetch('/api/x'); }\n",
            "src/http.ts",
            Language::TypeScript,
        )
        .is_empty()
    );
}

#[test]
fn safe36_exempts_service_api_and_contract_service_directories() {
    assert!(run("SAFE-36", NETWORK_UI_SOURCE, "src/services/Feed.tsx", Language::Tsx).is_empty());
    assert!(run("SAFE-36", NETWORK_UI_SOURCE, "src/api/Feed.tsx", Language::Tsx).is_empty());

    let root = TestDir::new();
    let source_path = root.0.join("src/gateways/Feed.tsx");
    std::fs::create_dir_all(source_path.parent().expect("parent")).expect("create test directories");
    std::fs::write(root.0.join("pristine.toml"), "service_dirs = [\"src/gateways\"]\n").expect("contract");
    std::fs::write(&source_path, NETWORK_UI_SOURCE).expect("source");
    assert!(
        run(
            "SAFE-36",
            NETWORK_UI_SOURCE,
            source_path.to_str().expect("UTF-8 path"),
            Language::Tsx,
        )
        .is_empty()
    );
}

#[test]
fn safe36_flags_internal_anchors_only_with_react_router_import() {
    let source = concat!(
        "import { Link } from 'react-router-dom';\n",
        "export function Nav({ url }: { url: string }) {\n",
        "  return (\n",
        "    <nav>\n",
        "      <a href='/about'>About</a>\n",
        "      <a href={'/settings'}>Settings</a>\n",
        "      <a href={`/profile`}>Profile</a>\n",
        "      <a href='//cdn.example.com/x'>CDN</a>\n",
        "      <a href='/api/export'>API</a>\n",
        "      <a href='/docs/manual.pdf?v=1'>PDF</a>\n",
        "      <a href='/report.csv'>CSV</a>\n",
        "      <a href='/download-me' download>Download</a>\n",
        "      <a href='/new-tab' target='_blank'>New tab</a>\n",
        "      <a href='/outside' rel='noopener external'>External</a>\n",
        "      <a href={url}>Dynamic</a>\n",
        "      <Link to='/home'>Home</Link>\n",
        "    </nav>\n",
        "  );\n",
        "}\n",
    );
    assert_eq!(
        lines(&tsx("SAFE-36", source)),
        [(5, Severity::Error), (6, Severity::Error), (7, Severity::Error)]
    );
    let plain = source
        .replace("import { Link } from 'react-router-dom';\n", "")
        .replace("<Link to='/home'>Home</Link>", "");
    assert!(tsx("SAFE-36", &plain).is_empty());
}

#[test]
fn safe36_flags_unsplit_data_routers_and_allows_lazy_routes() {
    let unsplit = concat!(
        "import { createBrowserRouter } from 'react-router';\n",
        "export const router = createBrowserRouter([\n",
        "  { path: '/', children: [\n",
        "    { path: 'a' }, { path: 'b' }, { path: 'c' }, { path: 'd' }, { path: 'e' }\n",
        "  ] },\n",
        "]);\n",
    );
    let split = concat!(
        "import { createHashRouter } from 'react-router-dom';\n",
        "export const router = createHashRouter([\n",
        "  { path: '/1' }, { path: '/2' }, { path: '/3' }, { path: '/4' }, { path: '/5' },\n",
        "  { path: '/6', lazy: () => import('./Six') },\n",
        "]);\n",
    );
    assert_eq!(
        lines(&run("SAFE-36", unsplit, "src/router.ts", Language::TypeScript)),
        [(2, Severity::Warning)]
    );
    assert!(run("SAFE-36", split, "src/router.ts", Language::TypeScript).is_empty());
    assert!(run("SAFE-36", unsplit, "src/router.d.ts", Language::TypeScript).is_empty());
}

#[test]
fn safe36_flags_unsplit_jsx_routes_and_allows_react_lazy_and_tests() {
    let unsplit = concat!(
        "import { Routes, Route } from 'react-router-dom';\n",
        "export function AppRoutes() {\n",
        "  return (\n",
        "    <Routes>\n",
        "      <Route path='/1' /><Route path='/2' /><Route path='/3' />\n",
        "      <Route path='/4' /><Route path='/5' /><Route path='/6' />\n",
        "    </Routes>\n",
        "  );\n",
        "}\n",
    );
    let lazy = concat!(
        "import { lazy } from 'react';\n",
        "import { Routes, Route } from 'react-router-dom';\n",
        "const Six = lazy(() => import('./Six'));\n",
        "export function AppRoutes() {\n",
        "  return (\n",
        "    <Routes>\n",
        "      <Route path='/1' /><Route path='/2' /><Route path='/3' />\n",
        "      <Route path='/4' /><Route path='/5' /><Route path='/6' element={<Six />} />\n",
        "    </Routes>\n",
        "  );\n",
        "}\n",
    );
    assert_eq!(lines(&tsx("SAFE-36", unsplit)), [(4, Severity::Warning)]);
    assert!(tsx("SAFE-36", lazy).is_empty());
    assert!(run("SAFE-36", unsplit, "src/AppRoutes.test.tsx", Language::Tsx).is_empty());
}

#[test]
fn safe36_scopes_network_checks_to_ui_and_hooks_and_checks_javascript() {
    let routes = concat!(
        "export const loader = () => fetch('/api/items');\n",
        "export async function action() { return fetch('/api/save'); }\n",
        "export function useBadFeed() { return fetch('/api/hook'); }\n",
        "export default function Page() {\n",
        "  const onClick = () => fetch('/api/click');\n",
        "  return <button onClick={onClick}>Go</button>;\n",
        "}\n",
    );
    assert_eq!(
        lines(&run("SAFE-36", routes, "src/routes/Page.tsx", Language::Tsx)),
        [(3, Severity::Error), (5, Severity::Error)]
    );
    let javascript =
        "export function Feed() { const go = () => fetch('/api/x'); return <button onClick={go}>Go</button>; }\n";
    assert_eq!(
        lines(&run(
            "SAFE-36",
            javascript,
            "src/components/Feed.js",
            Language::JavaScript
        )),
        [(1, Severity::Error)]
    );
}

#[test]
fn safe41_flags_manual_loading_state_shadowing_use_mutation() {
    let source = concat!(
        "import React, { useState } from 'react';\n",
        "import { useMutation } from '@tanstack/react-query';\n",
        "export function SaveForm() {\n",
        "  const [isSubmitting, setIsSubmitting] = useState(false);\n",
        "  const [pending, setPending] = React.useState<boolean>(false);\n",
        "  const [open, setOpen] = useState(false);\n",
        "  const [isLoading, setIsLoading] = useState(true);\n",
        "  const mutation = useMutation({ mutationFn: async () => 1 });\n",
        "  return <div>{String(Boolean(isSubmitting && setIsSubmitting && pending && setPending && open && setOpen && isLoading && setIsLoading && mutation))}</div>;\n",
        "}\n",
        "export function PlainLoader() {\n",
        "  const [isLoading, setIsLoading] = useState(false);\n",
        "  return <div>{String(Boolean(isLoading && setIsLoading))}</div>;\n",
        "}\n",
    );
    let findings = tsx("SAFE-41", source);
    assert_eq!(lines(&findings), [(4, Severity::Warning), (5, Severity::Warning)]);
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("mutation.isPending"))
    );
}

#[test]
fn safe41_flags_manual_loading_state_shadowing_use_query() {
    let source = concat!(
        "import { useState } from 'react';\n",
        "import { useQuery } from '@tanstack/react-query';\n",
        "export function UsersPanel() {\n",
        "  const [isLoading, setIsLoading] = useState(false);\n",
        "  const [isFetching, setIsFetching] = useState(false);\n",
        "  const [isSubmitting, setIsSubmitting] = useState(false);\n",
        "  const query = useQuery({ queryKey: ['users'], queryFn: async () => [] });\n",
        "  return <div>{String(Boolean(isLoading && setIsLoading && isFetching && setIsFetching && isSubmitting && setIsSubmitting && query))}</div>;\n",
        "}\n",
    );
    let findings = tsx("SAFE-41", source);
    assert_eq!(lines(&findings), [(4, Severity::Warning), (5, Severity::Warning)]);
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("query.isPending"))
    );
}

#[test]
fn safe41_flags_jsx_element_maps_and_allows_hoisted_or_lazy_maps() {
    let source = concat!(
        "const STATIC_MAP = { a: <span />, b: <div /> };\n",
        "export function Tabs({ tab }: { tab: string }) {\n",
        "  const localMap = { a: <span />, b: <div /> };\n",
        "  const lazyMap = { a: () => <span />, b: () => <div /> };\n",
        "  const immediate = ({ x: <p />, y: <section /> })[tab];\n",
        "  const single = { a: <span />, b: 'text' };\n",
        "  return <div>{STATIC_MAP[tab]}{localMap[tab]}{lazyMap[tab]()}{immediate}{single[tab]}</div>;\n",
        "}\n",
    );
    let findings = tsx("SAFE-41", source);
    assert_eq!(lines(&findings), [(3, Severity::Warning), (5, Severity::Warning)]);
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("JSX element map"))
    );
}

#[test]
fn safe41_flags_imperative_dom_manipulation_only_in_components() {
    let source = concat!(
        "import { useEffect } from 'react';\n",
        "const root = document.getElementById('root');\n",
        "function mountUtil() { document.querySelector('#x'); }\n",
        "export function Widget() {\n",
        "  useEffect(() => {\n",
        "    const el = document.getElementById('box');\n",
        "    document.querySelector('.item');\n",
        "    document.querySelectorAll('li');\n",
        "    document.body.appendChild(document.createElement('div'));\n",
        "    if (el) { el.innerHTML = '<b>hi</b>'; }\n",
        "    document.getElementById('main')?.focus();\n",
        "    document.getElementById('main').focus({ preventScroll: true });\n",
        "  }, []);\n",
        "  return <div>{String(Boolean(root && mountUtil))}</div>;\n",
        "}\n",
    );
    let findings = tsx("SAFE-41", source);
    assert_eq!(
        lines(&findings),
        [
            (6, Severity::Warning),
            (7, Severity::Warning),
            (8, Severity::Warning),
            (9, Severity::Error),
            (10, Severity::Error),
        ]
    );
}

#[test]
fn safe41_flags_nextjs_client_routes_and_server_only_imports() {
    let page = concat!(
        "'use client';\n",
        "import type { User } from '@prisma/client';\n",
        "import fs from 'node:fs';\n",
        "import { headers } from 'next/headers';\n",
        "import { db } from 'drizzle-orm/pg-core';\n",
        "import { useState } from 'react';\n",
        "export default function Page() { return <div>{String(Boolean(fs && headers && db && useState))}</div>; }\n",
    );
    let findings = run("SAFE-41", page, "src/app/dashboard/page.tsx", Language::Tsx);
    assert_eq!(
        lines(&findings),
        [
            (1, Severity::Warning),
            (3, Severity::Error),
            (4, Severity::Error),
            (5, Severity::Error),
        ]
    );
    assert_eq!(
        lines(&run("SAFE-41", page, "src/components/Widget.tsx", Language::Tsx)),
        [(3, Severity::Error), (4, Severity::Error), (5, Severity::Error)]
    );
    let spa =
        "import fs from 'node:fs';\nexport default function Page() { return <div>{String(Boolean(fs))}</div>; }\n";
    assert!(run("SAFE-41", spa, "src/app/page.tsx", Language::Tsx).is_empty());
}

#[test]
fn safe41_flags_unvalidated_server_actions_and_allows_parsed_or_paramless() {
    let source = concat!(
        "'use server';\n",
        "import { revalidatePath } from 'next/cache';\n",
        "export async function createUser(formData: FormData) {\n",
        "  await prisma.user.create({ data: formData });\n",
        "}\n",
        "export const deleteUser = async (id: string) => {\n",
        "  await db.delete(users);\n",
        "  revalidatePath('/users');\n",
        "};\n",
        "export async function safeCreate(input: unknown) {\n",
        "  const parsed = schema.safeParse(input);\n",
        "  await prisma.user.create({ data: parsed });\n",
        "}\n",
        "export async function refreshAll() {\n",
        "  revalidatePath('/');\n",
        "}\n",
    );
    let findings = run("SAFE-41", source, "src/app/actions.ts", Language::TypeScript);
    assert_eq!(lines(&findings), [(3, Severity::Warning), (6, Severity::Warning)]);
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("Server Actions are public HTTP endpoints"))
    );
    assert!(run("SAFE-41", source, "src/app/actions.test.ts", Language::TypeScript).is_empty());
    assert!(run("SAFE-41", source, "src/app/actions.d.ts", Language::TypeScript).is_empty());
}

#[test]
fn safe41_flags_inline_server_action_without_validation() {
    let source = concat!(
        "export function Form() {\n",
        "  async function submit(data: FormData) {\n",
        "    'use server';\n",
        "    await fetch('/api/submit', { method: 'POST', body: data });\n",
        "  }\n",
        "  return <form action={submit} />;\n",
        "}\n",
    );
    assert_eq!(
        lines(&run("SAFE-41", source, "src/app/form/page.tsx", Language::Tsx)),
        [(2, Severity::Warning)]
    );
}

#[test]
fn safe41_rejects_json_parse_as_server_action_validation() {
    let source = concat!(
        "\"use server\";\n",
        "export async function updateProfile(raw: string) {\n",
        "  const data = JSON.parse(raw);\n",
        "  await db.update(data);\n",
        "}\n",
    );
    assert_eq!(
        lines(&run("SAFE-41", source, "actions.ts", Language::TypeScript)),
        [(2, Severity::Warning)]
    );
}

#[test]
fn safe41_flags_nextjs_navigation_traps_and_client_secret_exposure() {
    let source = concat!(
        "import { redirect } from 'next/navigation';\n",
        "const secret = process.env.NEXT_PUBLIC_API_SECRET;\n",
        "const safe = process.env.NEXT_PUBLIC_PUBLISHABLE_KEY;\n",
        "export function Panel() {\n",
        "  try { redirect('/login'); } catch (error) { console.error(error); }\n",
        "  return <div>{String(Boolean(secret && safe))}</div>;\n",
        "}\n",
    );
    let findings = tsx("SAFE-41", source);
    assert_eq!(lines(&findings), [(2, Severity::Error), (5, Severity::Error)]);
    assert!(findings[0].message.contains("NEXT_PUBLIC_API_SECRET"));
    assert!(findings[1].message.contains("redirect()"));
    assert!(!findings.iter().any(|finding| finding.message.contains("PUBLISHABLE")));
}
