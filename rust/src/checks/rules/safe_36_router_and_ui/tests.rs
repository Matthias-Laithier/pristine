use super::check_router_and_ui;
use crate::checks::boundaries::frontend_a::common::tests::{E, W, lines, parse};
use crate::reports::findings::Finding;
use crate::syntax::Language;

const NETWORK_UI_SOURCE: &str = concat!(
    "export function Feed() {\n  const load = () => {\n    fetch('/api/items');\n    window.fetch('/api/items');\n    globalThis.fetch('/api/items');\n    new WebSocket('wss://example.com');\n    new EventSource('/events');\n    new XMLHttpRequest();\n  }",
    ";\n  return <button onClick={load}>Load</button>;\n}\n",
);
const INTERNAL_ANCHOR_SOURCE: &str = concat!(
    "import { Link } from 'react-router-dom';\nexport function Nav({ url }: { url: string }) {\n  return (\n    <nav>\n      <a href='/about'>About</a>\n      <a href={'/settings'}>Settings</a>\n      <a href={`/profile`}>Profile</a>\n      <a href='//cdn",
    ".example.com/x'>CDN</a>\n      <a href='/api/export'>API</a>\n      <a href='/docs/manual.pdf?v=1'>PDF</a>\n      <a href='/report.csv'>CSV</a>\n      <a href='/download-me' download>Download</a>\n      <a href='/new-tab' target='_blank'>New tab</a>\n ",
    "     <a href='/outside' rel='noopener external'>External</a>\n      <a href={url}>Dynamic</a>\n      <Link to='/home'>Home</Link>\n    </nav>\n  );\n}\n",
);

fn run(source: &str, path: &str, language: Language) -> Vec<Finding> {
    check_router_and_ui(&parse(path, language, source))
}

fn tsx(source: &str) -> Vec<Finding> {
    run(source, "src/App.tsx", Language::Tsx)
}

struct TestDir(std::path::PathBuf);

impl TestDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("pristine-safe36-{}", std::process::id()));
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
fn safe36_flags_direct_network_calls_in_jsx_ui_components() {
    let findings = run(NETWORK_UI_SOURCE, "src/components/Feed.tsx", Language::Tsx);
    assert!(findings.iter().all(|finding| finding.check_id == "SAFE-36"));
    assert_eq!(lines(&findings), (3..=8).map(|line| (line, E)).collect::<Vec<_>>());
    assert!(tsx("export function go() { return fetch('/api/x'); }\n").is_empty());
    assert!(
        run(
            "export function go() { return fetch('/api/x'); }\n",
            "src/http.ts",
            Language::TypeScript,
        )
        .is_empty()
    );
}

#[test]
fn safe36_exempts_service_api_and_contract_service_directories() {
    assert!(run(NETWORK_UI_SOURCE, "src/services/Feed.tsx", Language::Tsx).is_empty());
    assert!(run(NETWORK_UI_SOURCE, "src/api/Feed.tsx", Language::Tsx).is_empty());

    let root = TestDir::new();
    let source_path = root.0.join("src/gateways/Feed.tsx");
    std::fs::create_dir_all(source_path.parent().expect("parent")).expect("create test directories");
    std::fs::write(root.0.join("pristine.toml"), "service_dirs = [\"src/gateways\"]\n").expect("contract");
    std::fs::write(&source_path, NETWORK_UI_SOURCE).expect("source");
    assert!(
        run(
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
    assert_eq!(lines(&tsx(source)), [(5, E), (6, E), (7, E)]);
    let plain = source
        .replace("import { Link } from 'react-router-dom';\n", "")
        .replace("<Link to='/home'>Home</Link>", "");
    assert!(tsx(&plain).is_empty());
}

#[test]
fn safe36_flags_unsplit_data_routers_and_allows_lazy_routes() {
    let unsplit = "import { createBrowserRouter } from 'react-router';\nexport const router = createBrowserRouter([\n  { path: '/', children: [\n    { path: 'a' }, { path: 'b' }, { path: 'c' }, { path: 'd' }, { path: 'e' }\n  ] },\n]);\n";
    let split = "import { createHashRouter } from 'react-router-dom';\nexport const router = createHashRouter([\n  { path: '/1' }, { path: '/2' }, { path: '/3' }, { path: '/4' }, { path: '/5' },\n  { path: '/6', lazy: () => import('./Six') },\n]);\n";
    assert_eq!(lines(&run(unsplit, "src/router.ts", Language::TypeScript)), [(2, W)]);
    assert!(run(split, "src/router.ts", Language::TypeScript).is_empty());
    assert!(run(unsplit, "src/router.d.ts", Language::TypeScript).is_empty());
}

#[test]
fn safe36_flags_unsplit_jsx_routes_and_allows_react_lazy_and_tests() {
    let unsplit = "import { Routes, Route } from 'react-router-dom';\nexport function AppRoutes() {\n  return (\n    <Routes>\n      <Route path='/1' /><Route path='/2' /><Route path='/3' />\n      <Route path='/4' /><Route path='/5' /><Route path='/6' />\n    </Routes>\n  );\n}\n";
    let lazy = concat!(
        "import { lazy } from 'react';\nimport { Routes, Route } from 'react-router-dom';\nconst Six = lazy(() => import('./Six'));\nexport function AppRoutes() {\n  return (\n    <Routes>\n      <Route path='/1' /><Route path='/2' /><Route path='/3' />\n    ",
        "  <Route path='/4' /><Route path='/5' /><Route path='/6' element={<Six />} />\n    </Routes>\n  );\n}\n",
    );
    assert_eq!(lines(&tsx(unsplit)), [(4, W)]);
    assert!(tsx(lazy).is_empty());
    assert!(run(unsplit, "src/AppRoutes.test.tsx", Language::Tsx).is_empty());
}

#[test]
fn safe36_scopes_network_checks_to_ui_and_hooks_and_checks_javascript() {
    let routes = concat!(
        "export const loader = () => fetch('/api/items');\nexport async function action() { return fetch('/api/save'); }\nexport function useBadFeed() { return fetch('/api/hook'); }\nexport default function Page() {\n  const onClick = () => fetch('/api/click'",
        ");\n  return <button onClick={onClick}>Go</button>;\n}\n",
    );
    assert_eq!(
        lines(&run(routes, "src/routes/Page.tsx", Language::Tsx)),
        [(3, E), (5, E)]
    );
    let javascript =
        "export function Feed() { const go = () => fetch('/api/x'); return <button onClick={go}>Go</button>; }\n";
    assert_eq!(
        lines(&run(javascript, "src/components/Feed.js", Language::JavaScript)),
        [(1, E)]
    );
}
