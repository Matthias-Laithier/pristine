from pristine.checks.boundaries.frontend.react.agent_patterns.check import CHECK, CHECK_ID
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file


def _run(code: str, path: str = "src/App.tsx", language: str = "tsx") -> list[Finding]:
    return CHECK.run(parse_file(path, code, language))


def _lines(findings: list[Finding]) -> list[tuple[int, Severity]]:
    return [(f.line, f.severity) for f in findings]


def test_flags_manual_loading_state_shadowing_use_mutation() -> None:
    source = (
        "import React, { useState } from 'react';\n"
        "import { useMutation } from '@tanstack/react-query';\n"
        "export function SaveForm() {\n"
        "  const [isSubmitting, setIsSubmitting] = useState(false);\n"
        "  const [pending, setPending] = React.useState<boolean>(false);\n"
        "  const [open, setOpen] = useState(false);\n"
        "  const [isLoading, setIsLoading] = useState(true);\n"
        "  const mutation = useMutation({ mutationFn: async () => 1 });\n"
        "  return <div>{String(Boolean(isSubmitting && setIsSubmitting && pending && setPending && open && setOpen && isLoading && setIsLoading && mutation))}</div>;\n"
        "}\n"
        "export function PlainLoader() {\n"
        "  const [isLoading, setIsLoading] = useState(false);\n"
        "  return <div>{String(Boolean(isLoading && setIsLoading))}</div>;\n"
        "}\n"
    )
    findings = _run(source)
    assert all(f.check_id == CHECK_ID for f in findings)
    assert _lines(findings) == [(4, Severity.WARNING), (5, Severity.WARNING)]
    assert all("mutation.isPending" in f.message for f in findings)


def test_flags_manual_loading_state_shadowing_use_query() -> None:
    source = (
        "import { useState } from 'react';\n"
        "import { useQuery } from '@tanstack/react-query';\n"
        "export function UsersPanel() {\n"
        "  const [isLoading, setIsLoading] = useState(false);\n"
        "  const [isFetching, setIsFetching] = useState(false);\n"
        "  const [isSubmitting, setIsSubmitting] = useState(false);\n"
        "  const query = useQuery({ queryKey: ['users'], queryFn: async () => [] });\n"
        "  return <div>{String(Boolean(isLoading && setIsLoading && isFetching && setIsFetching && isSubmitting && setIsSubmitting && query))}</div>;\n"
        "}\n"
    )
    findings = _run(source)
    assert _lines(findings) == [(4, Severity.WARNING), (5, Severity.WARNING)]
    assert all("query.isPending" in f.message for f in findings)


def test_flags_jsx_element_maps_in_render_and_allows_hoisted_or_lazy_maps() -> None:
    source = (
        "const STATIC_MAP = { a: <span />, b: <div /> };\n"
        "export function Tabs({ tab }: { tab: string }) {\n"
        "  const localMap = { a: <span />, b: <div /> };\n"
        "  const lazyMap = { a: () => <span />, b: () => <div /> };\n"
        "  const immediate = ({ x: <p />, y: <section /> })[tab];\n"
        "  const single = { a: <span />, b: 'text' };\n"
        "  return <div>{STATIC_MAP[tab]}{localMap[tab]}{lazyMap[tab]()}{immediate}{single[tab]}</div>;\n"
        "}\n"
    )
    findings = _run(source)
    assert _lines(findings) == [(3, Severity.WARNING), (5, Severity.WARNING)]
    assert all("JSX element map" in f.message for f in findings)


def test_flags_imperative_dom_manipulation_in_react_components_only() -> None:
    source = (
        "import { useEffect } from 'react';\n"
        "const root = document.getElementById('root');\n"
        "function mountUtil() { document.querySelector('#x'); }\n"
        "export function Widget() {\n"
        "  useEffect(() => {\n"
        "    const el = document.getElementById('box');\n"
        "    document.querySelector('.item');\n"
        "    document.querySelectorAll('li');\n"
        "    document.body.appendChild(document.createElement('div'));\n"
        "    if (el) { el.innerHTML = '<b>hi</b>'; }\n"
        "    document.getElementById('main')?.focus();\n"
        "    document.getElementById('main').focus({ preventScroll: true });\n"
        "  }, []);\n"
        "  return <div>{String(Boolean(root && mountUtil))}</div>;\n"
        "}\n"
    )
    findings = _run(source)
    assert _lines(findings) == [
        (6, Severity.WARNING),
        (7, Severity.WARNING),
        (8, Severity.WARNING),
        (9, Severity.ERROR),
        (10, Severity.ERROR),
    ]
    assert all("imperative DOM manipulation" in f.message for f in findings)


def test_flags_nextjs_use_client_on_app_routes_and_server_only_imports() -> None:
    page_source = (
        "'use client';\n"
        "import type { User } from '@prisma/client';\n"
        "import fs from 'node:fs';\n"
        "import { headers } from 'next/headers';\n"
        "import { db } from 'drizzle-orm/pg-core';\n"
        "import { useState } from 'react';\n"
        "export default function Page() { return <div>{String(Boolean(fs && headers && db && useState))}</div>; }\n"
    )
    findings = _run(page_source, path="src/app/dashboard/page.tsx")
    assert _lines(findings) == [
        (1, Severity.WARNING),
        (3, Severity.ERROR),
        (4, Severity.ERROR),
        (5, Severity.ERROR),
    ]
    leaf_findings = _run(page_source, path="src/components/Widget.tsx")
    assert _lines(leaf_findings) == [(3, Severity.ERROR), (4, Severity.ERROR), (5, Severity.ERROR)]
    spa_source = (
        "import fs from 'node:fs';\nexport default function Page() { return <div>{String(Boolean(fs))}</div>; }\n"
    )
    assert _run(spa_source, path="src/app/page.tsx") == []


def test_flags_unvalidated_server_actions_and_allows_parsed_or_paramless() -> None:
    source = (
        "'use server';\n"
        "import { revalidatePath } from 'next/cache';\n"
        "export async function createUser(formData: FormData) {\n"
        "  await prisma.user.create({ data: formData });\n"
        "}\n"
        "export const deleteUser = async (id: string) => {\n"
        "  await db.delete(users);\n"
        "  revalidatePath('/users');\n"
        "};\n"
        "export async function safeCreate(input: unknown) {\n"
        "  const parsed = schema.safeParse(input);\n"
        "  await prisma.user.create({ data: parsed });\n"
        "}\n"
        "export async function refreshAll() {\n"
        "  revalidatePath('/');\n"
        "}\n"
    )
    findings = _run(source, path="src/app/actions.ts", language="typescript")
    assert _lines(findings) == [(3, Severity.WARNING), (6, Severity.WARNING)]
    assert all("Server Actions are public HTTP endpoints" in f.message for f in findings)
    assert _run(source, path="src/app/actions.test.ts", language="typescript") == []
    assert _run(source, path="src/app/actions.d.ts", language="typescript") == []


def test_flags_inline_use_server_action_without_validation() -> None:
    inline_source = (
        "export function Form() {\n"
        "  async function submit(data: FormData) {\n"
        "    'use server';\n"
        "    await fetch('/api/submit', { method: 'POST', body: data });\n"
        "  }\n"
        "  return <form action={submit} />;\n"
        "}\n"
    )
    assert _lines(_run(inline_source, path="src/app/form/page.tsx")) == [(2, Severity.WARNING)]
