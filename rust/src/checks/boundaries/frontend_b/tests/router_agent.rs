use super::*;
use crate::checks::boundaries::frontend_a::common::test_cases;
#[test]
fn safe36_flags_direct_network_calls_in_jsx_ui_components() {
    let findings = run("SAFE-36", NETWORK_UI_SOURCE, "src/components/Feed.tsx", Language::Tsx);
    assert!(findings.iter().all(|finding| finding.check_id == "SAFE-36"));
    assert_eq!(lines(&findings), (3..=8).map(|line| (line, E)).collect::<Vec<_>>());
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
    let source = INTERNAL_ANCHOR_SOURCE;
    assert_eq!(lines(&tsx("SAFE-36", source)), [(5, E), (6, E), (7, E)]);
    let plain = source
        .replace("import { Link } from 'react-router-dom';\n", "")
        .replace("<Link to='/home'>Home</Link>", "");
    assert!(tsx("SAFE-36", &plain).is_empty());
}

#[test]
fn safe36_flags_unsplit_data_routers_and_allows_lazy_routes() {
    let unsplit = "import { createBrowserRouter } from 'react-router';\nexport const router = createBrowserRouter([\n  { path: '/', children: [\n    { path: 'a' }, { path: 'b' }, { path: 'c' }, { path: 'd' }, { path: 'e' }\n  ] },\n]);\n";
    let split = "import { createHashRouter } from 'react-router-dom';\nexport const router = createHashRouter([\n  { path: '/1' }, { path: '/2' }, { path: '/3' }, { path: '/4' }, { path: '/5' },\n  { path: '/6', lazy: () => import('./Six') },\n]);\n";
    assert_eq!(
        lines(&run("SAFE-36", unsplit, "src/router.ts", Language::TypeScript)),
        [(2, W)]
    );
    assert!(run("SAFE-36", split, "src/router.ts", Language::TypeScript).is_empty());
    assert!(run("SAFE-36", unsplit, "src/router.d.ts", Language::TypeScript).is_empty());
}

#[test]
fn safe36_flags_unsplit_jsx_routes_and_allows_react_lazy_and_tests() {
    let unsplit = "import { Routes, Route } from 'react-router-dom';\nexport function AppRoutes() {\n  return (\n    <Routes>\n      <Route path='/1' /><Route path='/2' /><Route path='/3' />\n      <Route path='/4' /><Route path='/5' /><Route path='/6' />\n    </Routes>\n  );\n}\n";
    let lazy = concat!(
        "import { lazy } from 'react';\nimport { Routes, Route } from 'react-router-dom';\nconst Six = lazy(() => import('./Six'));\nexport function AppRoutes() {\n  return (\n    <Routes>\n      <Route path='/1' /><Route path='/2' /><Route path='/3' />\n    ",
        "  <Route path='/4' /><Route path='/5' /><Route path='/6' element={<Six />} />\n    </Routes>\n  );\n}\n",
    );
    assert_eq!(lines(&tsx("SAFE-36", unsplit)), [(4, W)]);
    assert!(tsx("SAFE-36", lazy).is_empty());
    assert!(run("SAFE-36", unsplit, "src/AppRoutes.test.tsx", Language::Tsx).is_empty());
}

#[test]
fn safe36_scopes_network_checks_to_ui_and_hooks_and_checks_javascript() {
    let routes = concat!(
        "export const loader = () => fetch('/api/items');\nexport async function action() { return fetch('/api/save'); }\nexport function useBadFeed() { return fetch('/api/hook'); }\nexport default function Page() {\n  const onClick = () => fetch('/api/click'",
        ");\n  return <button onClick={onClick}>Go</button>;\n}\n",
    );
    assert_eq!(
        lines(&run("SAFE-36", routes, "src/routes/Page.tsx", Language::Tsx)),
        [(3, E), (5, E)]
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
        [(1, E)]
    );
}
test_cases! {
source, findings;
    safe41_flags_manual_loading_state_shadowing_use_mutation => (|source: &str| tsx("SAFE-41", source), concat!(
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
    safe41_flags_manual_loading_state_shadowing_use_query => (|source: &str| tsx("SAFE-41", source), concat!(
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
    safe41_flags_jsx_element_maps_and_allows_hoisted_or_lazy_maps => (|source: &str| tsx("SAFE-41", source), concat!(
        "const STATIC_MAP = { a: <span />, b: <div /> };\nexport function Tabs({ tab }: { tab: string }) {\n  const localMap = { a: <span />, b: <div /> };\n  const lazyMap = { a: () => <span />, b: () => <div /> };\n  const immediate = ({ x: <p />, y: <secti",
        "on /> })[tab];\n  const single = { a: <span />, b: 'text' };\n  return <div>{STATIC_MAP[tab]}{localMap[tab]}{lazyMap[tab]()}{immediate}{single[tab]}</div>;\n}\n",
        ), [(3, W), (5, W)], {
        assert!(
                findings
                    .iter()
                    .all(|finding| finding.message.contains("JSX element map"))
            );
    }),
    safe41_flags_imperative_dom_manipulation_only_in_components => (|source: &str| tsx("SAFE-41", source), concat!(
        "import { useEffect } from 'react';\nconst root = document.getElementById('root');\nfunction mountUtil() { document.querySelector('#x'); }\nexport function Widget() {\n  useEffect(() => {\n    const el = document.getElementById('box');\n    document.q",
        "uerySelector('.item');\n    document.querySelectorAll('li');\n    document.body.appendChild(document.createElement('div'));\n    if (el) { el.innerHTML = '<b>hi</b>'; }\n    document.getElementById('main')?.focus();\n    document.getElementById('main",
        "').focus({ preventScroll: true });\n  }, []);\n  return <div>{String(Boolean(root && mountUtil))}</div>;\n}\n",
        ), [(6, W), (7, W), (8, W), (9, E), (10, E),]),
    safe41_flags_unvalidated_server_actions_and_allows_parsed_or_paramless => (|source: &str| run("SAFE-41", source, "src/app/actions.ts", Language::TypeScript), concat!(
        "'use server';\nimport { revalidatePath } from 'next/cache';\nexport async function createUser(formData: FormData) {\n  await prisma.user.create({ data: formData });\n}\nexport const deleteUser = async (id: string) => {\n  await db.delete(users);\n  r",
        "evalidatePath('/users');\n};\nexport async function safeCreate(input: unknown) {\n  const parsed = schema.safeParse(input);\n  await prisma.user.create({ data: parsed });\n}\nexport async function refreshAll() {\n  revalidatePath('/');\n}\n",
        ), [(3, W), (6, W)], {
        assert!(
                findings
                    .iter()
                    .all(|finding| finding.message.contains("Server Actions are public HTTP endpoints"))
            );
        assert!(run("SAFE-41", source, "src/app/actions.test.ts", Language::TypeScript).is_empty());
        assert!(run("SAFE-41", source, "src/app/actions.d.ts", Language::TypeScript).is_empty());
    }),
    safe41_rejects_json_parse_as_server_action_validation => (|source: &str| run("SAFE-41", source, "actions.ts", Language::TypeScript), "\"use server\";\nexport async function updateProfile(raw: string) {\n  const data = JSON.parse(raw);\n  await db.update(data);\n}\n", [(2, W)]),
    safe41_flags_nextjs_navigation_traps_and_client_secret_exposure => (|source: &str| tsx("SAFE-41", source), concat!(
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
    assert_eq!(
        lines(&run("SAFE-41", source, "src/app/form/page.tsx", Language::Tsx)),
        [(2, W)]
    );
}
