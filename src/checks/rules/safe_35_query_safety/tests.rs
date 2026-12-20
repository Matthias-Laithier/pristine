use super::check_query_safety;
use crate::checks::boundaries::frontend_a::common::tests::{E, W, lines, parse};
use crate::checks::boundaries::frontend_a::common::{test_cases, test_empty_cases};
use crate::reports::findings::Finding;
use crate::syntax::Language;

const MISSING_QUERY_KEY_SOURCE: &str = concat!(
    "import { useQuery, queryOptions } from '@tanstack/react-query';\nconst API_URL = '/api';\nfunction userOpts(userId: string) {\n  return queryOptions({\n    queryKey: ['user'],\n    queryFn: ({ signal }) => fetch(`${API_URL}/${userId}`, { signal }),\n ",
    " });\n}\nexport function UserView({ orgId, filter }: { orgId: string; filter: string }) {\n  const limit = 20;\n  const helper = (x: string) => x;\n  const bad = useQuery({\n    queryKey: ['users', orgId],\n    queryFn({ signal }) {\n      const path",
    " = helper(filter);\n      return fetch(`${API_URL}/${orgId}/${path}?limit=${limit}`, { signal });\n    },\n  });\n  return <div>{String(Boolean(bad && userOpts))}</div>;\n}\n",
);
const DEPRECATED_QUERY_SOURCE: &str = concat!(
    "import { useQuery, queryOptions, useMutation } from '@tanstack/react-query';\nexport const opts = queryOptions({\n  queryKey: ['a'],\n  queryFn: ({ signal }) => fetch('/a', { signal }),\n  onSuccess: () => {},\n  onError: () => {},\n  cacheTime: 5000",
    ",\n});\nexport function View() {\n  const q = useQuery({\n    queryKey: ['b'],\n    queryFn: ({ signal }) => fetch('/b', { signal }),\n    onSettled: () => {},\n  });\n  const m = useMutation({ mutationFn: async () => 1, onSuccess: () => {}, onError:",
    " () => {}, onSettled: () => {} });\n  return <div>{String(Boolean(q && m))}</div>;\n}\n",
);
const VOID_QUERY_SOURCE: &str = concat!(
    "import { useQuery, useInfiniteQuery } from '@tanstack/react-query';\nexport function Feed() {\n  const a = useQuery({\n    queryKey: ['a'],\n    queryFn: async ({ signal }) => {\n      await fetch('/api/a', { signal });\n    },\n  });\n  const b = us",
    "eInfiniteQuery({\n    queryKey: ['b'],\n    queryFn: async ({ signal }) => {\n      const inner = () => 1;\n      await fetch('/api/b', { signal });\n      if (inner()) return;\n    },\n  });\n  const c = useQuery({ queryKey: ['c'], queryFn: ({ signa",
    "l }) => fetch('/api/c', { signal }) });\n  const d = useQuery({ queryKey: ['d'], queryFn: async ({ signal }) => { return fetch('/api/d', { signal }); } });\n  return <div>{String(Boolean(a && b && c && d))}</div>;\n}\n",
);
const UNHANDLED_MUTATE_SOURCE: &str = concat!(
    "export function Editor({ mutation }: { mutation: any }) {\n  async function goodAwaitedHelper() {\n    await mutation.mutateAsync({ a: 1 });\n    const res = await mutation.mutateAsync({ a: 2 });\n    return res;\n  }\n  function badBareStatements() ",
    "{\n    mutation.mutateAsync({ a: 3 });\n    void mutation.mutateAsync({ a: 4 });\n  }\n  async function badVoidAwait() {\n    void (await mutation.mutateAsync({ a: 5 }));\n  }\n  async function goodTry() {\n    try { await mutation.mutateAsync({ a: 6",
    " }); } catch {}\n  }\n  function goodCatch() {\n    mutation.mutateAsync({ a: 7 }).catch(() => {});\n    mutation.mutateAsync({ a: 8 }).then(() => {}, () => {});\n  }\n  const goodReturn = () => mutation.mutateAsync({ a: 9 });\n  async function goodR",
    "eturnStmt() { return await mutation.mutateAsync({ a: 10 }); }\n  return <div>{String(Boolean(goodAwaitedHelper && badBareStatements && badVoidAwait && goodTry && goodCatch && goodReturn && goodReturnStmt))}</div>;\n}\n",
);

fn run(source: &str, path: &str, language: Language) -> Vec<Finding> {
    check_query_safety(&parse(path, language, source))
}

fn tsx(source: &str) -> Vec<Finding> {
    run(source, "src/App.tsx", Language::Tsx)
}

test_cases! {
source, findings;
    safe35_flags_missing_query_key_dependencies => (tsx, MISSING_QUERY_KEY_SOURCE, [(4, E), (12, E)], {
        assert!(findings[0].message.contains("userId"));
        assert!(findings[1].message.contains("filter") && findings[1].message.contains("limit"));
        assert!(
                ["helper", "signal", "path"]
                    .iter()
                    .all(|word| !findings[1].message.contains(word))
            );
    }),
    safe35_flags_only_independent_serial_suspense_queries => (tsx, concat!(
        "import { useSuspenseQuery } from '@tanstack/react-query';\nexport function Dashboard() {\n  const { data: user } = useSuspenseQuery({\n    queryKey: ['user'],\n    queryFn: ({ signal }) => fetch('/api/user', { signal }),\n  });\n  const stats = useSu",
        "spenseQuery({\n    queryKey: ['stats'],\n    queryFn: ({ signal }) => fetch('/api/stats', { signal }),\n  });\n  const teamId = user.teamId;\n  const team = useSuspenseQuery({\n    queryKey: ['team', teamId],\n    queryFn: ({ signal }) => fetch(`/api",
        "/teams/${teamId}`, { signal }),\n  });\n  return <div>{String(Boolean(stats && team))}</div>;\n}\n",
        ), [(7, W)], {
        assert!(findings[0].message.contains("useSuspenseQueries"));
    }),
    safe35_flags_global_cache_invalidations => (|source: &str| run(source, "src/cache.ts", Language::TypeScript), concat!(
        "export function resetCaches(queryClient: any, filters: any) {\n  queryClient.invalidateQueries();\n  queryClient.invalidateQueries({});\n  queryClient.invalidateQueries({ refetchType: 'all' });\n  queryClient.invalidateQueries({ queryKey: ['users'] }",
        ");\n  queryClient.invalidateQueries({ predicate: () => true });\n  queryClient.invalidateQueries({ ...filters });\n  queryClient.invalidateQueries(filters);\n}\n",
        ), [(2, E), (3, E), (4, E)]),
    safe35_ignores_method_receivers_but_flags_missing_arguments => (|source: &str| run(source, "src/useCases.ts", Language::TypeScript), concat!(
        "import { useQuery } from '@tanstack/react-query';\nexport function useCases(api: { list: (id: string) => Promise<unknown> }, caseId: string) {\n  const ok = useQuery({ queryKey: ['cases', caseId], queryFn: () => api.list(caseId) });\n  const bad = us",
        "eQuery({ queryKey: ['cases'], queryFn: () => api.list(caseId) });\n  return [ok, bad];\n}\n",
        ), [(4, E)], {
        assert!(findings[0].message.contains("caseId") && !findings[0].message.contains("api"));
    }),
    safe35_flags_uncancelled_fetch_and_exempts_tests_and_declarations => (|source: &str| run(source, "src/hooks/useFeed.ts", Language::TypeScript), concat!(
        "import { queryOptions, useInfiniteQuery } from '@tanstack/react-query';\nexport const postsQuery = queryOptions({\n  queryKey: ['posts'],\n  queryFn: () => fetch('/api/posts'),\n});\nexport function useFeed(init: RequestInit) {\n  return useInfiniteQ",
        "uery({\n    queryKey: ['feed', init],\n    queryFn: async ({ signal }) => {\n      await fetch('/api/a', { method: 'GET' });\n      await fetch('/api/b', { signal });\n      await fetch('/api/c', { ...init });\n      return fetch('/api/d', init);\n  ",
        "  },\n  });\n}\n",
        ), [(4, W), (10, W)], {
        assert!(run(source, "src/hooks/useFeed.test.ts", Language::TypeScript).is_empty());
        assert!(run(source, "src/hooks/useFeed.d.ts", Language::TypeScript).is_empty());
    }),
    safe35_checks_expression_arrows_quoted_keys_and_hoc_suspense => (tsx, concat!(
        "import { memo } from 'react';\nimport { queryOptions, useQuery, useSuspenseQuery } from '@tanstack/react-query';\nexport const useUser = (id: string) =>\n  useQuery({ 'queryKey': ['user'], 'queryFn': ({ signal }) => fetch(`/api/${id}`, { signal }) })",
        ";\nexport const userOpts = (id: string) =>\n  queryOptions({ queryKey: ['u'], queryFn: ({ signal }) => fetch(new Request(`/api/${id}`, { signal })) });\nexport function useCleanParams(err: string, item: string) {\n  return useQuery({\n    queryKey: [",
        "'items'],\n    queryFn: async () => {\n      try { return [1].map((item) => item); } catch (err) { return String(err); }\n    },\n  });\n}\nexport default memo(() => {\n  const a = useSuspenseQuery({ queryKey: ['a'], queryFn: () => fetch('/api/a') })",
        ";\n  const b = useSuspenseQuery({ queryKey: ['b'], queryFn: () => fetch('/api/b') });\n  return <div>{String(Boolean(a && b))}</div>;\n});\n",
        ), [(4, E), (6, E), (17, W)]),
    safe35_checks_broad_invalidations_and_undefined_signals => (tsx, concat!(
        "import { queryOptions } from '@tanstack/react-query';\nexport function cacheAndSignals(qc: any) {\n  qc.invalidateQueries({ queryKey: undefined });\n  qc.invalidateQueries({ queryKey: [] });\n  qc.invalidateQueries({ queryKey: [], exact: true });\n  ",
        "return queryOptions({\n    queryKey: ['sig'],\n    queryFn: () => Promise.all([\n      fetch('/api/x', { signal: undefined }),\n      fetch(new Request('/api/y', { signal: undefined })),\n    ]),\n  });\n}\n",
        ), [(3, E), (4, E), (9, W), (10, W),]),
    safe35_flags_deprecated_v4_callbacks_and_cache_time => (tsx, DEPRECATED_QUERY_SOURCE, [(5, E), (6, E), (7, E), (13, E),], {
        assert!(
                findings
                    .iter()
                    .all(|finding| finding.message.contains("TanStack Query v5"))
            );
    }),
    safe35_flags_void_query_functions_and_allows_returning_functions => (tsx, VOID_QUERY_SOURCE, [(5, E), (11, E)], {
        assert!(
                findings
                    .iter()
                    .all(|finding| finding.message.contains("queryFn must return data"))
            );
    }),
    safe35_flags_unhandled_mutate_async_and_allows_caught_or_returned => (tsx, UNHANDLED_MUTATE_SOURCE, [(8, W), (9, W), (12, W)]),
    safe35_mutate_async_rules_distinguish_dom_handlers => (tsx, concat!(
        "export function Form({ mutation, run }: { mutation: any; run: (fn: () => Promise<void>) => void }) {\n  return (\n    <form onSubmit={(fd) => run(async () => { await mutation.mutateAsync(fd); })}>\n      <button onClick={() => mutation.mutateAsync({ ",
        "a: 1 })} />\n      <button onClick={async () => { await mutation.mutateAsync({ a: 2 }); }} />\n      <button onClick={async () => { const r = await mutation.mutateAsync({ a: 3 }); return r; }} />\n      <button onClick={() => { return mutation.mutate",
        "Async({ a: 4 }); }} />\n      <button onClick={async () => { try { await mutation.mutateAsync({ a: 5 }); } catch {} }} />\n      <button onClick={() => mutation.mutateAsync({ a: 6 }).catch(() => {})} />\n      <Modal onRecordDecision={async () => { a",
        "wait mutation.mutateAsync({ a: 7 }); }} />\n      <Modal onConfirm={() => mutation.mutateAsync({ a: 8 })} />\n      <Modal onConfirm={() => { mutation.mutateAsync({ a: 9 }); }} />\n    </form>\n  );\n}\n",
        ), [(4, W), (5, W), (6, W), (7, W), (12, W),]),
}

test_empty_cases! {
    safe35_allows_complete_and_opaque_query_keys => (tsx, concat!(
        "import { useQuery } from '@tanstack/react-query';\nexport function UserView({ orgId, filter }: { orgId: string; filter: string }) {\n  const limit = 20;\n  const good = useQuery({\n    queryKey: ['users', orgId, filter, limit],\n    queryFn: ({ signa",
        "l }) => fetch(`/api/${orgId}/${filter}/${limit}`, { signal }),\n  });\n  const queryKey = ['users', orgId];\n  const opaque = useQuery({\n    queryKey,\n    queryFn: ({ signal }) => fetch(`/api/${orgId}`, { signal }),\n  });\n  return <div>{String(Bo",
        "olean(good && opaque))}</div>;\n}\n",
        )),
}
