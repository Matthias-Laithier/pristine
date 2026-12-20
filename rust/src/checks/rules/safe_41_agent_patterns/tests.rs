use super::check_agent_patterns;
use crate::checks::boundaries::frontend_a::common::test_cases;
use crate::checks::boundaries::frontend_a::common::tests::{E, W, lines, parse};
use crate::reports::findings::Finding;
use crate::syntax::Language;

fn run(source: &str, path: &str, language: Language) -> Vec<Finding> {
    check_agent_patterns(&parse(path, language, source))
}

fn tsx(source: &str) -> Vec<Finding> {
    run(source, "src/App.tsx", Language::Tsx)
}

#[test]
fn safe41_flags_nextjs_client_routes_and_server_only_imports() {
    let page = concat!(
        "'use client';\nimport type { User } from '@prisma/client';\nimport fs from 'node:fs';\nimport { headers } from 'next/headers';\nimport { db } from 'drizzle-orm/pg-core';\nimport { useState } from 'react';\nexport default function Page() { return <div",
        ">{String(Boolean(fs && headers && db && useState))}</div>; }\n",
    );
    let findings = run(page, "src/app/dashboard/page.tsx", Language::Tsx);
    assert_eq!(lines(&findings), [(1, W), (3, E), (4, E), (5, E),]);
    assert_eq!(
        lines(&run(page, "src/components/Widget.tsx", Language::Tsx)),
        [(3, E), (4, E), (5, E)]
    );
    let spa =
        "import fs from 'node:fs';\nexport default function Page() { return <div>{String(Boolean(fs))}</div>; }\n";
    assert!(run(spa, "src/app/page.tsx", Language::Tsx).is_empty());
}

test_cases! {
source, findings;
    safe41_flags_manual_loading_state_shadowing_use_mutation => (tsx, concat!(
        "import React, { useState } from 'react';\nimport { useMutation } from '@tanstack/react-query';\nexport function SaveForm() {\n  const [isSubmitting, setIsSubmitting] = useState(false);\n  const [pending, setPending] = React.useState<boolean>(false);\n ",
        " const [open, setOpen] = useState(false);\n  const [isLoading, setIsLoading] = useState(true);\n  const mutation = useMutation({ mutationFn: async () => 1 });\n  return <div>{String(Boolean(isSubmitting && setIsSubmitting && pending && setPending && ",
        "open && setOpen && isLoading && setIsLoading && mutation))}</div>;\n}\nexport function PlainLoader() {\n  const [isLoading, setIsLoading] = useState(false);\n  return <div>{String(Boolean(isLoading && setIsLoading))}</div>;\n}\n",
        ), [(4, W), (5, W)], {
        assert!(
                findings
                    .iter()
                    .all(|finding| finding.message.contains("mutation.isPending"))
            );
    }),
    safe41_flags_manual_loading_state_shadowing_use_query => (tsx, concat!(
        "import { useState } from 'react';\nimport { useQuery } from '@tanstack/react-query';\nexport function UsersPanel() {\n  const [isLoading, setIsLoading] = useState(false);\n  const [isFetching, setIsFetching] = useState(false);\n  const [isSubmitting,",
        " setIsSubmitting] = useState(false);\n  const query = useQuery({ queryKey: ['users'], queryFn: async () => [] });\n  return <div>{String(Boolean(isLoading && setIsLoading && isFetching && setIsFetching && isSubmitting && setIsSubmitting && query))}</",
        "div>;\n}\n",
        ), [(4, W), (5, W)], {
        assert!(
                findings
                    .iter()
                    .all(|finding| finding.message.contains("query.isPending"))
            );
    }),
    safe41_flags_jsx_element_maps_and_allows_hoisted_or_lazy_maps => (tsx, concat!(
        "const STATIC_MAP = { a: <span />, b: <div /> };\nexport function Tabs({ tab }: { tab: string }) {\n  const localMap = { a: <span />, b: <div /> };\n  const lazyMap = { a: () => <span />, b: () => <div /> };\n  const immediate = ({ x: <p />, y: <secti",
        "on /> })[tab];\n  const single = { a: <span />, b: 'text' };\n  return <div>{STATIC_MAP[tab]}{localMap[tab]}{lazyMap[tab]()}{immediate}{single[tab]}</div>;\n}\n",
        ), [(3, W), (5, W)], {
        assert!(
                findings
                    .iter()
                    .all(|finding| finding.message.contains("JSX element map"))
            );
    }),
    safe41_flags_imperative_dom_manipulation_only_in_components => (tsx, concat!(
        "import { useEffect } from 'react';\nconst root = document.getElementById('root');\nfunction mountUtil() { document.querySelector('#x'); }\nexport function Widget() {\n  useEffect(() => {\n    const el = document.getElementById('box');\n    document.q",
        "uerySelector('.item');\n    document.querySelectorAll('li');\n    document.body.appendChild(document.createElement('div'));\n    if (el) { el.innerHTML = '<b>hi</b>'; }\n    document.getElementById('main')?.focus();\n    document.getElementById('main",
        "').focus({ preventScroll: true });\n  }, []);\n  return <div>{String(Boolean(root && mountUtil))}</div>;\n}\n",
        ), [(6, W), (7, W), (8, W), (9, E), (10, E),]),
    safe41_flags_unvalidated_server_actions_and_allows_parsed_or_paramless => (|source: &str| run(source, "src/app/actions.ts", Language::TypeScript), concat!(
        "'use server';\nimport { revalidatePath } from 'next/cache';\nexport async function createUser(formData: FormData) {\n  await prisma.user.create({ data: formData });\n}\nexport const deleteUser = async (id: string) => {\n  await db.delete(users);\n  r",
        "evalidatePath('/users');\n};\nexport async function safeCreate(input: unknown) {\n  const parsed = schema.safeParse(input);\n  await prisma.user.create({ data: parsed });\n}\nexport async function refreshAll() {\n  revalidatePath('/');\n}\n",
        ), [(3, W), (6, W)], {
        assert!(
                findings
                    .iter()
                    .all(|finding| finding.message.contains("Server Actions are public HTTP endpoints"))
            );
        assert!(run(source, "src/app/actions.test.ts", Language::TypeScript).is_empty());
        assert!(run(source, "src/app/actions.d.ts", Language::TypeScript).is_empty());
    }),
    safe41_rejects_json_parse_as_server_action_validation => (|source: &str| run(source, "actions.ts", Language::TypeScript), "\"use server\";\nexport async function updateProfile(raw: string) {\n  const data = JSON.parse(raw);\n  await db.update(data);\n}\n", [(2, W)]),
    safe41_flags_nextjs_navigation_traps_and_client_secret_exposure => (tsx, concat!(
        "import { redirect } from 'next/navigation';\nconst secret = process.env.NEXT_PUBLIC_API_SECRET;\nconst safe = process.env.NEXT_PUBLIC_PUBLISHABLE_KEY;\nexport function Panel() {\n  try { redirect('/login'); } catch (error) { console.error(error); }\n ",
        " return <div>{String(Boolean(secret && safe))}</div>;\n}\n",
        ), [(2, E), (5, E)], {
        assert!(findings[0].message.contains("NEXT_PUBLIC_API_SECRET"));
        assert!(findings[1].message.contains("redirect()"));
        assert!(!findings.iter().any(|finding| finding.message.contains("PUBLISHABLE")));
    }),
}

#[test]
fn safe41_flags_inline_server_action_without_validation() {
    let source = "export function Form() {\n  async function submit(data: FormData) {\n    'use server';\n    await fetch('/api/submit', { method: 'POST', body: data });\n  }\n  return <form action={submit} />;\n}\n";
    assert_eq!(lines(&run(source, "src/app/form/page.tsx", Language::Tsx)), [(2, W)]);
}
