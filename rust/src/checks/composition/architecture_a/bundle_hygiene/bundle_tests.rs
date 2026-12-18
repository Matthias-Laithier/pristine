use super::{CHECK_ID, check_bundle_hygiene};
use crate::checks::composition::architecture_a::test_support::lines;
use crate::checks::core::placement::test_support::parse;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::Language;
fn run(path: &str, source: &str) -> Vec<Finding> {
    let language = match path.rsplit('.').next() {
        Some("tsx") => Language::Tsx,
        Some("js") | Some("jsx") => Language::JavaScript,
        _ => Language::TypeScript,
    };
    check_bundle_hygiene(&parse(path, source, language))
}
#[test]
fn flags_mega_barrel_namespace_and_cjs_monolith_imports() {
    let source = "import * as Icons from 'lucide-react';\n\
                  import * as Fa from 'react-icons/fa';\n\
                  import * as Hero from '@heroicons/react/24/solid';\n\
                  import * as DF from 'date-fns';\n\
                  import _ from 'lodash';\n\
                  import { debounce } from 'lodash';\n\
                  import moment from 'moment';\n\
                  import * as lodashNs from 'lodash';\n\
                  import { Search } from 'lucide-react';\n\
                  import debounceOnly from 'lodash/debounce';\n\
                  import type * as IconTypes from 'lucide-react';\n\
                  import { type DebouncedFunc } from 'lodash';\n\
                  import type { Moment } from 'moment';\n";
    let findings = run("src/icons.ts", source);
    assert_eq!(
        lines(&findings),
        (1..=8).map(|line| (line, Severity::Error)).collect::<Vec<_>>()
    );
    assert_eq!(findings[0].check_id, CHECK_ID);
}
#[test]
fn flags_intra_directory_barrel_self_imports() {
    let source = "import { a } from '.';\n\
                  import { b } from './';\n\
                  import { c } from './index';\n\
                  import { d } from './index.ts';\n\
                  import { e } from './index.tsx';\n\
                  import { f } from './index.js';\n\
                  import { ok } from './Button';\n\
                  import { parentOk } from '../index';\n";
    let findings = run("src/feature/useThing.ts", source);
    assert_eq!(
        lines(&findings),
        (1..=6).map(|line| (line, Severity::Error)).collect::<Vec<_>>()
    );
}
#[test]
fn flags_anonymous_default_components_in_jsx_and_tsx() {
    let cases = [
        ("src/Anon.tsx", "export default () => <div />;\n", 1),
        ("src/Anon.jsx", "export default function() { return <div />; }\n", 1),
        (
            "src/Memo.tsx",
            "import { memo } from 'react';\nexport default memo(() => <div />);\n",
            2,
        ),
    ];
    for (path, source, line) in cases {
        assert_eq!(lines(&run(path, source)), [(line, Severity::Warning)]);
    }
}
#[test]
fn allows_named_and_non_component_default_exports() {
    let cases = [
        (
            "src/Named.tsx",
            "export default function Button() { return <button />; }\n",
        ),
        ("src/Helper.tsx", "export default () => 42;\n"),
        ("src/Helper.ts", "export default () => 42;\n"),
    ];
    for (path, source) in cases {
        assert!(run(path, source).is_empty());
    }
}
#[test]
fn flags_mixed_component_and_non_component_exports_in_jsx_tsx() {
    let mixed_cva = "export const buttonVariants = cva('px-4');\nexport function Button() { return <button />; }\n";
    let mixed_hook = "export function useAuth() { return null; }\nexport function AuthProvider() { return <div />; }\n";
    let pure_components =
        "export function Card() { return <div />; }\nexport function CardBody() { return <div />; }\n";
    let pure_helpers = "export const API_URL = '/api';\nexport function helper() { return 1; }\n";
    let cases = [
        ("src/Button.tsx", mixed_cva, vec![(1, Severity::Warning)]),
        ("src/Auth.tsx", mixed_hook, vec![(1, Severity::Warning)]),
        ("src/Card.tsx", pure_components, vec![]),
        ("src/helpers.tsx", pure_helpers, vec![]),
        ("src/helpers.ts", mixed_hook, vec![]),
    ];
    for (path, source, expected) in cases {
        assert_eq!(lines(&run(path, source)), expected);
    }
}
#[test]
fn exempts_type_exports_router_exports_stories_tests_and_declarations() {
    let route_source = "export type Props = { title: string };\n\
                        export interface State { open: boolean }\n\
                        export { type Props as RouteProps };\n\
                        export const loader = () => null;\n\
                        export const action = () => null;\n\
                        export const clientLoader = () => null;\n\
                        export const handle = { breadcrumb: 'Home' };\n\
                        export const meta = () => [];\n\
                        export function ErrorBoundary() { return <div>Error</div>; }\n\
                        export function HydrateFallback() { return <div>Loading</div>; }\n\
                        export default function Route() { return <main />; }\n";
    let bad_source = "import _ from 'lodash';\nexport const API = '/x';\nexport default () => <div />;\n";
    assert!(run("src/routes/home.tsx", route_source).is_empty());
    for path in ["src/Button.stories.tsx", "src/Button.test.tsx", "src/types.d.ts"] {
        assert!(run(path, bad_source).is_empty());
    }
}
#[test]
fn recognizes_nextjs_route_config_exports_and_observer_styled_default_components() {
    let next_route = "export const fetchCache = 'force-no-store';\n\
                      export const preferredRegion = 'iad1';\n\
                      export const maxDuration = 30;\n\
                      export default function Page() { return <main />; }\n";
    let observer_default = "import { observer } from 'mobx-react-lite';\n\
                            export function Header() { return <header />; }\n\
                            export default observer(Body);\n";
    let styled_default = "import styled from 'styled-components';\n\
                          export function Label() { return <span />; }\n\
                          export default styled.div`color: red;`;\n";
    for (path, source) in [
        ("src/app/page.tsx", next_route),
        ("src/View.tsx", observer_default),
        ("src/Box.tsx", styled_default),
    ] {
        assert!(run(path, source).is_empty());
    }
}
