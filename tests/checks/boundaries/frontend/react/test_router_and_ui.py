from pathlib import Path

from pristine.checks.boundaries.frontend.react.router_and_ui import CHECK, CHECK_ID
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file

NETWORK_UI_SOURCE = (
    "export function Feed() {\n"
    "  const load = () => {\n"
    "    fetch('/api/items');\n"
    "    window.fetch('/api/items');\n"
    "    globalThis.fetch('/api/items');\n"
    "    new WebSocket('wss://example.com');\n"
    "    new EventSource('/events');\n"
    "    new XMLHttpRequest();\n"
    "  };\n"
    "  return <button onClick={load}>Load</button>;\n"
    "}\n"
)


def _run(code: str, path: str = "src/components/Page.tsx", language: str = "tsx") -> list[Finding]:
    return CHECK.run(parse_file(path, code, language))


def _lines(findings: list[Finding]) -> list[tuple[int, Severity]]:
    return [(f.line, f.severity) for f in findings]


def test_flags_direct_network_calls_in_jsx_ui_components() -> None:
    findings = _run(NETWORK_UI_SOURCE, path="src/components/Feed.tsx")
    assert all(f.check_id == CHECK_ID for f in findings)
    assert _lines(findings) == [(line, Severity.ERROR) for line in range(3, 9)]
    assert _run("export function go() { return fetch('/api/x'); }\n", path="src/components/helper.tsx") == []
    assert _run("export function go() { return fetch('/api/x'); }\n", path="src/http.ts", language="typescript") == []


def test_exempts_service_api_and_contract_service_dirs(tmp_path: Path) -> None:
    assert _run(NETWORK_UI_SOURCE, path="src/services/Feed.tsx") == []
    assert _run(NETWORK_UI_SOURCE, path="src/api/Feed.tsx") == []
    (tmp_path / "pristine.toml").write_text('service_dirs = ["src/gateways"]\n', encoding="utf-8")
    custom_file = tmp_path / "src/gateways/Feed.tsx"
    custom_file.parent.mkdir(parents=True)
    custom_file.write_text(NETWORK_UI_SOURCE, encoding="utf-8")
    assert _run(NETWORK_UI_SOURCE, path=str(custom_file)) == []


def test_flags_internal_anchors_only_when_importing_react_router() -> None:
    source = (
        "import { Link } from 'react-router-dom';\n"
        "export function Nav({ url }: { url: string }) {\n"
        "  return (\n"
        "    <nav>\n"
        "      <a href='/about'>About</a>\n"
        "      <a href={'/settings'}>Settings</a>\n"
        "      <a href={`/profile`}>Profile</a>\n"
        "      <a href='//cdn.example.com/x'>CDN</a>\n"
        "      <a href='/api/export'>API</a>\n"
        "      <a href='/docs/manual.pdf?v=1'>PDF</a>\n"
        "      <a href='/report.csv'>CSV</a>\n"
        "      <a href='/download-me' download>Download</a>\n"
        "      <a href='/new-tab' target='_blank'>New tab</a>\n"
        "      <a href='/outside' rel='noopener external'>External</a>\n"
        "      <a href={url}>Dynamic</a>\n"
        "      <Link to='/home'>Home</Link>\n"
        "    </nav>\n"
        "  );\n"
        "}\n"
    )
    assert _lines(_run(source)) == [(5, Severity.ERROR), (6, Severity.ERROR), (7, Severity.ERROR)]
    plain = source.replace("import { Link } from 'react-router-dom';\n", "").replace("<Link to='/home'>Home</Link>", "")
    assert _run(plain) == []


def test_flags_unsplit_data_routers_and_allows_lazy() -> None:
    unsplit = (
        "import { createBrowserRouter } from 'react-router';\n"
        "export const router = createBrowserRouter([\n"
        "  { path: '/', children: [\n"
        "    { path: 'a' }, { path: 'b' }, { path: 'c' }, { path: 'd' }, { path: 'e' }\n"
        "  ] },\n"
        "]);\n"
    )
    split = (
        "import { createHashRouter } from 'react-router-dom';\n"
        "export const router = createHashRouter([\n"
        "  { path: '/1' }, { path: '/2' }, { path: '/3' }, { path: '/4' }, { path: '/5' },\n"
        "  { path: '/6', lazy: () => import('./Six') },\n"
        "]);\n"
    )
    assert _lines(_run(unsplit, path="src/router.ts", language="typescript")) == [(2, Severity.WARNING)]
    assert _run(split, path="src/router.ts", language="typescript") == []
    assert _run(unsplit, path="src/router.d.ts", language="typescript") == []


def test_flags_unsplit_jsx_routes_and_allows_react_lazy_and_tests() -> None:
    unsplit = (
        "import { Routes, Route } from 'react-router-dom';\n"
        "export function AppRoutes() {\n"
        "  return (\n"
        "    <Routes>\n"
        "      <Route path='/1' /><Route path='/2' /><Route path='/3' />\n"
        "      <Route path='/4' /><Route path='/5' /><Route path='/6' />\n"
        "    </Routes>\n"
        "  );\n"
        "}\n"
    )
    lazy_jsx = (
        "import { lazy } from 'react';\n"
        "import { Routes, Route } from 'react-router-dom';\n"
        "const Six = lazy(() => import('./Six'));\n"
        "export function AppRoutes() {\n"
        "  return (\n"
        "    <Routes>\n"
        "      <Route path='/1' /><Route path='/2' /><Route path='/3' />\n"
        "      <Route path='/4' /><Route path='/5' /><Route path='/6' element={<Six />} />\n"
        "    </Routes>\n"
        "  );\n"
        "}\n"
    )
    assert _lines(_run(unsplit)) == [(4, Severity.WARNING)]
    assert _run(lazy_jsx) == []
    assert _run(unsplit, path="src/AppRoutes.test.tsx") == []


def test_scopes_network_checks_to_ui_components_and_hooks_and_checks_jsx_js() -> None:
    route_module = (
        "export const loader = () => fetch('/api/items');\n"
        "export async function action() { return fetch('/api/save'); }\n"
        "export function useBadFeed() { return fetch('/api/hook'); }\n"
        "export default function Page() {\n"
        "  const onClick = () => fetch('/api/click');\n"
        "  return <button onClick={onClick}>Go</button>;\n"
        "}\n"
    )
    assert _lines(_run(route_module, path="src/routes/Page.tsx")) == [(3, Severity.ERROR), (5, Severity.ERROR)]
    js_component = (
        "export function Feed() { const go = () => fetch('/api/x'); return <button onClick={go}>Go</button>; }\n"
    )
    assert _lines(_run(js_component, path="src/components/Feed.js", language="javascript")) == [(1, Severity.ERROR)]
