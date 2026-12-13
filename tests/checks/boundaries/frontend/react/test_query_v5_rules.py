from pristine.checks.boundaries.frontend.react.query_safety.check import CHECK, CHECK_ID
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file


def _run(code: str, path: str = "src/Users.tsx", language: str = "tsx") -> list[Finding]:
    return CHECK.run(parse_file(path, code, language))


def _lines(findings: list[Finding]) -> list[tuple[int, Severity]]:
    return [(f.line, f.severity) for f in findings]


def test_flags_deprecated_v4_query_callbacks() -> None:
    source = (
        "import { useQuery, queryOptions, useMutation } from '@tanstack/react-query';\n"
        "export const opts = queryOptions({\n"
        "  queryKey: ['a'],\n"
        "  queryFn: ({ signal }) => fetch('/a', { signal }),\n"
        "  onSuccess: () => {},\n"
        "  onError: () => {},\n"
        "});\n"
        "export function View() {\n"
        "  const q = useQuery({\n"
        "    queryKey: ['b'],\n"
        "    queryFn: ({ signal }) => fetch('/b', { signal }),\n"
        "    onSettled: () => {},\n"
        "  });\n"
        "  const m = useMutation({ mutationFn: async () => 1, onSuccess: () => {}, onError: () => {}, onSettled: () => {} });\n"
        "  return <div>{String(Boolean(q && m))}</div>;\n"
        "}\n"
    )
    findings = _run(source)
    assert all(f.check_id == CHECK_ID for f in findings)
    assert _lines(findings) == [(5, Severity.ERROR), (6, Severity.ERROR), (12, Severity.ERROR)]
    assert all("TanStack Query v5" in f.message for f in findings)


def test_flags_void_query_fn_and_allows_returning_query_fn() -> None:
    source = (
        "import { useQuery, useInfiniteQuery } from '@tanstack/react-query';\n"
        "export function Feed() {\n"
        "  const a = useQuery({\n"
        "    queryKey: ['a'],\n"
        "    queryFn: async ({ signal }) => {\n"
        "      await fetch('/api/a', { signal });\n"
        "    },\n"
        "  });\n"
        "  const b = useInfiniteQuery({\n"
        "    queryKey: ['b'],\n"
        "    queryFn: async ({ signal }) => {\n"
        "      const inner = () => 1;\n"
        "      await fetch('/api/b', { signal });\n"
        "      if (inner()) return;\n"
        "    },\n"
        "  });\n"
        "  const c = useQuery({ queryKey: ['c'], queryFn: ({ signal }) => fetch('/api/c', { signal }) });\n"
        "  const d = useQuery({ queryKey: ['d'], queryFn: async ({ signal }) => { return fetch('/api/d', { signal }); } });\n"
        "  return <div>{String(Boolean(a && b && c && d))}</div>;\n"
        "}\n"
    )
    findings = _run(source)
    assert _lines(findings) == [(5, Severity.ERROR), (11, Severity.ERROR)]
    assert all("queryFn must return data" in f.message for f in findings)


def test_flags_unhandled_mutate_async_and_allows_caught_try_or_returned() -> None:
    source = (
        "export function Editor({ mutation }: { mutation: any }) {\n"
        "  async function goodAwaitedHelper() {\n"
        "    await mutation.mutateAsync({ a: 1 });\n"
        "    const res = await mutation.mutateAsync({ a: 2 });\n"
        "    return res;\n"
        "  }\n"
        "  function badBareStatements() {\n"
        "    mutation.mutateAsync({ a: 3 });\n"
        "    void mutation.mutateAsync({ a: 4 });\n"
        "  }\n"
        "  async function badVoidAwait() {\n"
        "    void (await mutation.mutateAsync({ a: 5 }));\n"
        "  }\n"
        "  async function goodTry() {\n"
        "    try { await mutation.mutateAsync({ a: 6 }); } catch {}\n"
        "  }\n"
        "  function goodCatch() {\n"
        "    mutation.mutateAsync({ a: 7 }).catch(() => {});\n"
        "    mutation.mutateAsync({ a: 8 }).then(() => {}, () => {});\n"
        "  }\n"
        "  const goodReturn = () => mutation.mutateAsync({ a: 9 });\n"
        "  async function goodReturnStmt() { return await mutation.mutateAsync({ a: 10 }); }\n"
        "  return <div>{String(Boolean(goodAwaitedHelper && badBareStatements && badVoidAwait && goodTry && goodCatch && goodReturn && goodReturnStmt))}</div>;\n"
        "}\n"
    )
    findings = _run(source)
    assert _lines(findings) == [(8, Severity.WARNING), (9, Severity.WARNING), (12, Severity.WARNING)]
    assert all("mutateAsync" in f.message for f in findings)


def test_allows_awaited_mutate_async_in_async_callbacks_and_flags_jsx_handlers() -> None:
    source = (
        "export function Form({ mutation, run }: { mutation: any; run: (fn: () => Promise<void>) => void }) {\n"
        "  return (\n"
        "    <form onSubmit={(fd) => run(async () => { await mutation.mutateAsync(fd); })}>\n"
        "      <button onClick={() => mutation.mutateAsync({ a: 1 })} />\n"
        "      <button onClick={async () => { await mutation.mutateAsync({ a: 2 }); }} />\n"
        "      <button onClick={async () => { const r = await mutation.mutateAsync({ a: 3 }); return r; }} />\n"
        "      <button onClick={() => { return mutation.mutateAsync({ a: 4 }); }} />\n"
        "      <button onClick={async () => { try { await mutation.mutateAsync({ a: 5 }); } catch {} }} />\n"
        "      <button onClick={() => mutation.mutateAsync({ a: 6 }).catch(() => {})} />\n"
        "      <Modal onRecordDecision={async () => { await mutation.mutateAsync({ a: 7 }); }} />\n"
        "      <Modal onConfirm={() => mutation.mutateAsync({ a: 8 })} />\n"
        "      <Modal onConfirm={() => { mutation.mutateAsync({ a: 9 }); }} />\n"
        "    </form>\n"
        "  );\n"
        "}\n"
    )
    findings = _run(source)
    assert _lines(findings) == [
        (4, Severity.WARNING),
        (5, Severity.WARNING),
        (6, Severity.WARNING),
        (7, Severity.WARNING),
        (12, Severity.WARNING),
    ]
    assert all("mutateAsync" in f.message for f in findings)
