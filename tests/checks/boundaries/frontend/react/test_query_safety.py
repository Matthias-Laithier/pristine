from pristine.checks.boundaries.frontend.react.query_safety.check import CHECK, CHECK_ID
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file


def _run(code: str, path: str = "src/Users.tsx", language: str = "tsx") -> list[Finding]:
    return CHECK.run(parse_file(path, code, language))


def _lines(findings: list[Finding]) -> list[tuple[int, Severity]]:
    return [(f.line, f.severity) for f in findings]


def test_flags_missing_query_key_dependencies_in_query_options_and_hooks() -> None:
    source = (
        "import { useQuery, queryOptions } from '@tanstack/react-query';\n"
        "const API_URL = '/api';\n"
        "function userOpts(userId: string) {\n"
        "  return queryOptions({\n"
        "    queryKey: ['user'],\n"
        "    queryFn: ({ signal }) => fetch(`${API_URL}/${userId}`, { signal }),\n"
        "  });\n"
        "}\n"
        "export function UserView({ orgId, filter }: { orgId: string; filter: string }) {\n"
        "  const limit = 20;\n"
        "  const helper = (x: string) => x;\n"
        "  const bad = useQuery({\n"
        "    queryKey: ['users', orgId],\n"
        "    queryFn({ signal }) {\n"
        "      const path = helper(filter);\n"
        "      return fetch(`${API_URL}/${orgId}/${path}?limit=${limit}`, { signal });\n"
        "    },\n"
        "  });\n"
        "  return <div>{String(Boolean(bad && userOpts))}</div>;\n"
        "}\n"
    )
    findings = _run(source)
    assert all(f.check_id == CHECK_ID for f in findings)
    assert _lines(findings) == [(4, Severity.ERROR), (12, Severity.ERROR)]
    assert "userId" in findings[0].message
    assert "filter" in findings[1].message and "limit" in findings[1].message
    assert all(word not in findings[1].message for word in ("helper", "signal", "path"))


def test_allows_complete_and_opaque_query_keys() -> None:
    source = (
        "import { useQuery } from '@tanstack/react-query';\n"
        "export function UserView({ orgId, filter }: { orgId: string; filter: string }) {\n"
        "  const limit = 20;\n"
        "  const good = useQuery({\n"
        "    queryKey: ['users', orgId, filter, limit],\n"
        "    queryFn: ({ signal }) => fetch(`/api/${orgId}/${filter}/${limit}`, { signal }),\n"
        "  });\n"
        "  const queryKey = ['users', orgId];\n"
        "  const opaque = useQuery({\n"
        "    queryKey,\n"
        "    queryFn: ({ signal }) => fetch(`/api/${orgId}`, { signal }),\n"
        "  });\n"
        "  return <div>{String(Boolean(good && opaque))}</div>;\n"
        "}\n"
    )
    assert _run(source) == []


def test_flags_serial_suspense_query_waterfalls_and_allows_dependent_queries() -> None:
    source = (
        "import { useSuspenseQuery } from '@tanstack/react-query';\n"
        "export function Dashboard() {\n"
        "  const { data: user } = useSuspenseQuery({\n"
        "    queryKey: ['user'],\n"
        "    queryFn: ({ signal }) => fetch('/api/user', { signal }),\n"
        "  });\n"
        "  const stats = useSuspenseQuery({\n"
        "    queryKey: ['stats'],\n"
        "    queryFn: ({ signal }) => fetch('/api/stats', { signal }),\n"
        "  });\n"
        "  const teamId = user.teamId;\n"
        "  const team = useSuspenseQuery({\n"
        "    queryKey: ['team', teamId],\n"
        "    queryFn: ({ signal }) => fetch(`/api/teams/${teamId}`, { signal }),\n"
        "  });\n"
        "  return <div>{String(Boolean(stats && team))}</div>;\n"
        "}\n"
    )
    findings = _run(source)
    assert _lines(findings) == [(7, Severity.WARNING)]
    assert "useSuspenseQueries" in findings[0].message


def test_flags_global_cache_nuke_invalidate_queries() -> None:
    source = (
        "export function resetCaches(queryClient: any, filters: any) {\n"
        "  queryClient.invalidateQueries();\n"
        "  queryClient.invalidateQueries({});\n"
        "  queryClient.invalidateQueries({ refetchType: 'all' });\n"
        "  queryClient.invalidateQueries({ queryKey: ['users'] });\n"
        "  queryClient.invalidateQueries({ predicate: () => true });\n"
        "  queryClient.invalidateQueries({ ...filters });\n"
        "  queryClient.invalidateQueries(filters);\n"
        "}\n"
    )
    findings = _run(source, path="src/cache.ts", language="typescript")
    assert _lines(findings) == [(2, Severity.ERROR), (3, Severity.ERROR), (4, Severity.ERROR)]


def test_ignores_method_call_receivers_in_query_fn_but_flags_missing_args() -> None:
    source = (
        "import { useQuery } from '@tanstack/react-query';\n"
        "export function useCases(api: { list: (id: string) => Promise<unknown> }, caseId: string) {\n"
        "  const ok = useQuery({ queryKey: ['cases', caseId], queryFn: () => api.list(caseId) });\n"
        "  const bad = useQuery({ queryKey: ['cases'], queryFn: () => api.list(caseId) });\n"
        "  return [ok, bad];\n"
        "}\n"
    )
    findings = _run(source, path="src/useCases.ts", language="typescript")
    assert _lines(findings) == [(4, Severity.ERROR)]
    assert "caseId" in findings[0].message and "api" not in findings[0].message


def test_flags_uncancelled_fetch_in_query_fn_and_exempts_tests_and_dts() -> None:
    source = (
        "import { queryOptions, useInfiniteQuery } from '@tanstack/react-query';\n"
        "export const postsQuery = queryOptions({\n"
        "  queryKey: ['posts'],\n"
        "  queryFn: () => fetch('/api/posts'),\n"
        "});\n"
        "export function useFeed(init: RequestInit) {\n"
        "  return useInfiniteQuery({\n"
        "    queryKey: ['feed', init],\n"
        "    queryFn: async ({ signal }) => {\n"
        "      await fetch('/api/a', { method: 'GET' });\n"
        "      await fetch('/api/b', { signal });\n"
        "      await fetch('/api/c', { ...init });\n"
        "      return fetch('/api/d', init);\n"
        "    },\n"
        "  });\n"
        "}\n"
    )
    findings = _run(source, path="src/hooks/useFeed.ts", language="typescript")
    assert _lines(findings) == [(4, Severity.WARNING), (10, Severity.WARNING)]
    assert _run(source, path="src/hooks/useFeed.test.ts", language="typescript") == []
    assert _run(source, path="src/hooks/useFeed.d.ts", language="typescript") == []


def test_checks_expression_arrows_quoted_keys_and_hoc_suspense() -> None:
    source = (
        "import { memo } from 'react';\n"
        "import { queryOptions, useQuery, useSuspenseQuery } from '@tanstack/react-query';\n"
        "export const useUser = (id: string) =>\n"
        "  useQuery({ 'queryKey': ['user'], 'queryFn': ({ signal }) => fetch(`/api/${id}`, { signal }) });\n"
        "export const userOpts = (id: string) =>\n"
        "  queryOptions({ queryKey: ['u'], queryFn: ({ signal }) => fetch(new Request(`/api/${id}`, { signal })) });\n"
        "export function useCleanParams(err: string, item: string) {\n"
        "  return useQuery({\n"
        "    queryKey: ['items'],\n"
        "    queryFn: async () => {\n"
        "      try { return [1].map((item) => item); } catch (err) { return String(err); }\n"
        "    },\n"
        "  });\n"
        "}\n"
        "export default memo(() => {\n"
        "  const a = useSuspenseQuery({ queryKey: ['a'], queryFn: () => fetch('/api/a') });\n"
        "  const b = useSuspenseQuery({ queryKey: ['b'], queryFn: () => fetch('/api/b') });\n"
        "  return <div>{String(Boolean(a && b))}</div>;\n"
        "});\n"
    )
    findings = _run(source)
    assert _lines(findings) == [(4, Severity.ERROR), (6, Severity.ERROR), (17, Severity.WARNING)]


def test_checks_broad_invalidations_and_undefined_signal_edges() -> None:
    source = (
        "import { queryOptions } from '@tanstack/react-query';\n"
        "export function cacheAndSignals(qc: any) {\n"
        "  qc.invalidateQueries({ queryKey: undefined });\n"
        "  qc.invalidateQueries({ queryKey: [] });\n"
        "  qc.invalidateQueries({ queryKey: [], exact: true });\n"
        "  return queryOptions({\n"
        "    queryKey: ['sig'],\n"
        "    queryFn: () => Promise.all([\n"
        "      fetch('/api/x', { signal: undefined }),\n"
        "      fetch(new Request('/api/y', { signal: undefined })),\n"
        "    ]),\n"
        "  });\n"
        "}\n"
    )
    findings = _run(source)
    assert _lines(findings) == [
        (3, Severity.ERROR),
        (4, Severity.ERROR),
        (9, Severity.WARNING),
        (10, Severity.WARNING),
    ]
