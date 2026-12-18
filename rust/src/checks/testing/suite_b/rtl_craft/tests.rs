use super::run;
use crate::checks::testing::suite_b::test_support::{lines, parse};
use crate::syntax::Language;

fn flagged(path: &str, source: &str, language: Language) -> Vec<(usize, &'static str)> {
    lines(&run(&parse(path, source, language)))
}

#[test]
fn flags_fragile_dom_queries_and_allows_accessible_queries() {
    let source = concat!(
        "import { render, screen } from '@testing-library/react';\n",
        "test('renders button', () => {\n",
        "  const { container } = render(<App />);\n",
        "  const a = container.querySelector('.btn');\n",
        "  const b = container.querySelectorAll('li');\n",
        "  const c = document.getElementsByClassName('item');\n",
        "  const d = container.firstChild;\n",
        "  const e = container.children[0];\n",
        "  const ok = screen.getByRole('button', { name: 'Save' });\n",
        "  expect([a, b, c, d, e, ok]).toBeDefined();\n",
        "});\n",
    );
    let findings = run(&parse("src/Button.test.tsx", source, Language::Tsx));
    assert_eq!(
        lines(&findings),
        [
            (4, "warning"),
            (5, "warning"),
            (6, "warning"),
            (7, "warning"),
            (8, "warning")
        ]
    );
    assert!(findings.iter().all(|finding| finding.check_id == "TEST-8"));
}

#[test]
fn flags_event_side_effects_inside_waitfor() {
    let source = concat!(
        "import { fireEvent, render, screen, waitFor } from '@testing-library/react';\n",
        "import userEvent from '@testing-library/user-event';\n",
        "let sharedUser: ReturnType<typeof userEvent.setup>;\n",
        "beforeEach(() => { sharedUser = userEvent.setup(); });\n",
        "test('submits', async () => {\n",
        "  const user = userEvent.setup();\n",
        "  const fake = { click: () => undefined };\n",
        "  await user.click(screen.getByRole('button'));\n",
        "  await waitFor(async () => {\n",
        "    fireEvent.click(screen.getByRole('button'));\n",
        "    await userEvent.type(screen.getByLabelText('Name'), 'Ada');\n",
        "    await user.keyboard('{Enter}');\n",
        "    await sharedUser.selectOptions(screen.getByRole('combobox'), 'a');\n",
        "    fake.click();\n",
        "    expect(screen.getByText('Saved')).toBeVisible();\n",
        "  });\n",
        "});\n",
    );
    assert_eq!(
        flagged("src/Button.test.tsx", source, Language::Tsx),
        [(10, "error"), (11, "error"), (12, "error"), (13, "error")]
    );
}

#[test]
fn flags_only_whole_dom_snapshots() {
    let source = concat!(
        "import { render } from '@testing-library/react';\n",
        "test('snapshots', () => {\n",
        "  const { container, baseElement, asFragment } = render(<App />);\n",
        "  expect(container).toMatchSnapshot();\n",
        "  expect(baseElement).toMatchInlineSnapshot();\n",
        "  expect(asFragment()).toMatchSnapshot();\n",
        "  expect(asFragment()).toMatchInlineSnapshot();\n",
        "  expect({ ok: true }).toMatchSnapshot();\n",
        "});\n",
    );
    assert_eq!(
        flagged("src/Button.test.tsx", source, Language::Tsx),
        [(4, "warning"), (5, "warning"), (6, "warning"), (7, "warning")]
    );
}

#[test]
fn skips_non_tests_and_tests_without_testing_library() {
    let rtl_source = concat!(
        "import { render } from '@testing-library/react';\n",
        "const { container } = render(<App />);\n",
        "expect(container).toMatchSnapshot();\n",
    );
    assert!(flagged("src/Button.tsx", rtl_source, Language::Tsx).is_empty());
    let plain = "test('dom helper', () => {\n  const el = document.querySelector('.box');\n});\n";
    assert!(flagged("src/dom.test.ts", plain, Language::TypeScript).is_empty());
}

#[test]
fn skips_deferred_arrows_but_flags_direct_and_extended_events() {
    let source = concat!(
        "import { fireEvent, screen, waitFor } from '@testing-library/react';\n",
        "import userEvent from '@testing-library/user-event';\n",
        "test('events', async () => {\n",
        "  const user = userEvent.setup();\n",
        "  await waitFor(async () => {\n",
        "    fireEvent(screen.getByRole('button'), new MouseEvent('click'));\n",
        "    await user.hover(screen.getByRole('button'));\n",
        "    await user.paste('hello');\n",
        "    const deferred = () => fireEvent.click(screen.getByRole('button'));\n",
        "    expect(deferred).toBeDefined();\n",
        "  });\n",
        "});\n",
    );
    assert_eq!(
        flagged("src/Button.test.tsx", source, Language::Tsx),
        [(6, "error"), (7, "error"), (8, "error")]
    );
}
