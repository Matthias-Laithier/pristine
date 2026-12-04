from pristine.checks.composition.architecture.bundle_hygiene import CHECK
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file


def _run(path: str, source: str, language: str = "tsx") -> list[Finding]:
    return CHECK.run(parse_file(path, source, language))


def test_flags_mega_barrel_namespace_and_cjs_monolith_imports() -> None:
    source = (
        "import * as Icons from 'lucide-react';\n"
        "import * as Fa from 'react-icons/fa';\n"
        "import * as Hero from '@heroicons/react/24/solid';\n"
        "import * as DF from 'date-fns';\n"
        "import _ from 'lodash';\n"
        "import { debounce } from 'lodash';\n"
        "import moment from 'moment';\n"
        "import * as lodashNs from 'lodash';\n"
        "import { Search } from 'lucide-react';\n"
        "import debounceOnly from 'lodash/debounce';\n"
        "import type * as IconTypes from 'lucide-react';\n"
        "import { type DebouncedFunc } from 'lodash';\n"
        "import type { Moment } from 'moment';\n"
    )
    findings = _run("src/icons.ts", source, "typescript")
    assert [(f.line, f.check_id, f.severity) for f in findings] == [
        (line, "DEP-11", Severity.ERROR) for line in range(1, 9)
    ]


def test_flags_intra_directory_barrel_self_imports() -> None:
    source = (
        "import { a } from '.';\n"
        "import { b } from './';\n"
        "import { c } from './index';\n"
        "import { d } from './index.ts';\n"
        "import { e } from './index.tsx';\n"
        "import { f } from './index.js';\n"
        "import { ok } from './Button';\n"
        "import { parentOk } from '../index';\n"
    )
    findings = _run("src/feature/useThing.ts", source, "typescript")
    assert [(f.line, f.check_id, f.severity) for f in findings] == [
        (line, "DEP-11", Severity.ERROR) for line in range(1, 7)
    ]


def test_flags_anonymous_default_components_in_jsx_and_tsx() -> None:
    arrow_findings = _run("src/Anon.tsx", "export default () => <div />;\n", "tsx")
    fn_findings = _run("src/Anon.jsx", "export default function() { return <div />; }\n", "javascript")
    memo_findings = _run("src/Memo.tsx", "import { memo } from 'react';\nexport default memo(() => <div />);\n", "tsx")
    assert [(f.line, f.check_id, f.severity) for f in arrow_findings] == [(1, "DEP-11", Severity.WARNING)]
    assert [(f.line, f.check_id, f.severity) for f in fn_findings] == [(1, "DEP-11", Severity.WARNING)]
    assert [(f.line, f.check_id, f.severity) for f in memo_findings] == [(2, "DEP-11", Severity.WARNING)]
    assert _run("src/Named.tsx", "export default function Button() { return <button />; }\n", "tsx") == []
    assert _run("src/Helper.tsx", "export default () => 42;\n", "tsx") == []
    assert _run("src/Helper.ts", "export default () => 42;\n", "typescript") == []


def test_flags_mixed_component_and_non_component_exports_in_jsx_tsx() -> None:
    mixed_cva = "export const buttonVariants = cva('px-4');\nexport function Button() { return <button />; }\n"
    mixed_hook = "export function useAuth() { return null; }\nexport function AuthProvider() { return <div />; }\n"
    pure_components = "export function Card() { return <div />; }\nexport function CardBody() { return <div />; }\n"
    pure_helpers = "export const API_URL = '/api';\nexport function helper() { return 1; }\n"
    assert [(f.line, f.check_id, f.severity) for f in _run("src/Button.tsx", mixed_cva)] == [
        (1, "DEP-11", Severity.WARNING)
    ]
    assert [(f.line, f.check_id, f.severity) for f in _run("src/Auth.tsx", mixed_hook)] == [
        (1, "DEP-11", Severity.WARNING)
    ]
    assert _run("src/Card.tsx", pure_components) == []
    assert _run("src/helpers.tsx", pure_helpers) == []
    assert _run("src/helpers.ts", mixed_hook, "typescript") == []


def test_exempts_type_exports_router_exports_stories_tests_and_declarations() -> None:
    route_source = (
        "export type Props = { title: string };\n"
        "export interface State { open: boolean }\n"
        "export { type Props as RouteProps };\n"
        "export const loader = () => null;\n"
        "export const action = () => null;\n"
        "export const clientLoader = () => null;\n"
        "export const handle = { breadcrumb: 'Home' };\n"
        "export const meta = () => [];\n"
        "export function ErrorBoundary() { return <div>Error</div>; }\n"
        "export function HydrateFallback() { return <div>Loading</div>; }\n"
        "export default function Route() { return <main />; }\n"
    )
    bad_source = "import _ from 'lodash';\nexport const API = '/x';\nexport default () => <div />;\n"
    assert _run("src/routes/home.tsx", route_source) == []
    assert _run("src/Button.stories.tsx", bad_source) == []
    assert _run("src/Button.test.tsx", bad_source) == []
    assert _run("src/types.d.ts", bad_source, "typescript") == []


def test_recognizes_nextjs_route_config_exports_and_observer_styled_default_components() -> None:
    next_route = (
        "export const fetchCache = 'force-no-store';\n"
        "export const preferredRegion = 'iad1';\n"
        "export const maxDuration = 30;\n"
        "export default function Page() { return <main />; }\n"
    )
    observer_default = (
        "import { observer } from 'mobx-react-lite';\n"
        "export function Header() { return <header />; }\n"
        "export default observer(Body);\n"
    )
    styled_default = (
        "import styled from 'styled-components';\n"
        "export function Label() { return <span />; }\n"
        "export default styled.div`color: red;`;\n"
    )
    assert _run("src/app/page.tsx", next_route) == []
    assert _run("src/View.tsx", observer_default) == []
    assert _run("src/Box.tsx", styled_default) == []
