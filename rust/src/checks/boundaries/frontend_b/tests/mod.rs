mod query;
mod router_agent;
use super::FILE_CHECKS;
use crate::checks::definitions::CheckLanguages;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};
const NETWORK_UI_SOURCE: &str = concat!(
    "export function Feed() {\n  const load = () => {\n    fetch('/api/items');\n    window.fetch('/api/items');\n    globalThis.fetch('/api/items');\n    new WebSocket('wss://example.com');\n    new EventSource('/events');\n    new XMLHttpRequest();\n  }",
    ";\n  return <button onClick={load}>Load</button>;\n}\n",
);
const REF_ACCESS_SOURCE: &str = concat!(
    "import React, { useEffect, useRef } from 'react';\nexport function Counter({ other }: { other: { current: number } }) {\n  const countRef = useRef(0);\n  const lazyRef = React.useRef<number | null>(null);\n  if (lazyRef.current === null) { lazyRef.cu",
    "rrent = 1; }\n  if (!lazyRef.current) { lazyRef.current = 2; }\n  countRef.current = countRef.current + 1;\n  const snap = countRef.current;\n  useEffect(() => { countRef.current += 1; }, []);\n  return <button onClick={() => { countRef.current = 0; ",
    "}}>{snap + other.current}</button>;\n}\nexport function useRenderCount() {\n  const r = useRef(0);\n  r.current++;\n  return r.current;\n}\n",
);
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
const INTERNAL_ANCHOR_SOURCE: &str = concat!(
    "import { Link } from 'react-router-dom';\nexport function Nav({ url }: { url: string }) {\n  return (\n    <nav>\n      <a href='/about'>About</a>\n      <a href={'/settings'}>Settings</a>\n      <a href={`/profile`}>Profile</a>\n      <a href='//cdn",
    ".example.com/x'>CDN</a>\n      <a href='/api/export'>API</a>\n      <a href='/docs/manual.pdf?v=1'>PDF</a>\n      <a href='/report.csv'>CSV</a>\n      <a href='/download-me' download>Download</a>\n      <a href='/new-tab' target='_blank'>New tab</a>\n ",
    "     <a href='/outside' rel='noopener external'>External</a>\n      <a href={url}>Dynamic</a>\n      <Link to='/home'>Home</Link>\n    </nav>\n  );\n}\n",
);
const E: Severity = Severity::Error;
const W: Severity = Severity::Warning;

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
fn safe41_flags_nextjs_client_routes_and_server_only_imports() {
    let page = concat!(
        "'use client';\nimport type { User } from '@prisma/client';\nimport fs from 'node:fs';\nimport { headers } from 'next/headers';\nimport { db } from 'drizzle-orm/pg-core';\nimport { useState } from 'react';\nexport default function Page() { return <div",
        ">{String(Boolean(fs && headers && db && useState))}</div>; }\n",
    );
    let findings = run("SAFE-41", page, "src/app/dashboard/page.tsx", Language::Tsx);
    assert_eq!(lines(&findings), [(1, W), (3, E), (4, E), (5, E),]);
    assert_eq!(
        lines(&run("SAFE-41", page, "src/components/Widget.tsx", Language::Tsx)),
        [(3, E), (4, E), (5, E)]
    );
    let spa =
        "import fs from 'node:fs';\nexport default function Page() { return <div>{String(Boolean(fs))}</div>; }\n";
    assert!(run("SAFE-41", spa, "src/app/page.tsx", Language::Tsx).is_empty());
}
