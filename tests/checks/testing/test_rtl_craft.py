from pristine.checks.testing.rtl_craft import CHECK
from pristine.reports.findings import Finding
from pristine.syntax.parsing import parse_file


def _run(source: str, path: str = "src/Button.test.tsx", language: str = "tsx") -> list[Finding]:
    return CHECK.run(parse_file(path, source, language))


def _lines_and_severities(findings: list[Finding]) -> list[tuple[int, str]]:
    return [(finding.line, finding.severity.value) for finding in findings]


def test_flags_fragile_dom_queries_and_allows_accessible_queries() -> None:
    source = (
        "import { render, screen } from '@testing-library/react';\n"
        "test('renders button', () => {\n"
        "  const { container } = render(<App />);\n"
        "  const a = container.querySelector('.btn');\n"
        "  const b = container.querySelectorAll('li');\n"
        "  const c = document.getElementsByClassName('item');\n"
        "  const d = container.firstChild;\n"
        "  const e = container.children[0];\n"
        "  const ok = screen.getByRole('button', { name: 'Save' });\n"
        "  expect([a, b, c, d, e, ok]).toBeDefined();\n"
        "});\n"
    )
    findings = _run(source)
    assert _lines_and_severities(findings) == [
        (4, "warning"),
        (5, "warning"),
        (6, "warning"),
        (7, "warning"),
        (8, "warning"),
    ]
    assert all(finding.check_id == "TEST-8" for finding in findings)


def test_flags_event_side_effects_inside_wait_for_and_allows_clean_usage() -> None:
    source = (
        "import { fireEvent, render, screen, waitFor } from '@testing-library/react';\n"
        "import userEvent from '@testing-library/user-event';\n"
        "let sharedUser: ReturnType<typeof userEvent.setup>;\n"
        "beforeEach(() => { sharedUser = userEvent.setup(); });\n"
        "test('submits', async () => {\n"
        "  const user = userEvent.setup();\n"
        "  const fake = { click: () => undefined };\n"
        "  await user.click(screen.getByRole('button'));\n"
        "  await waitFor(async () => {\n"
        "    fireEvent.click(screen.getByRole('button'));\n"
        "    await userEvent.type(screen.getByLabelText('Name'), 'Ada');\n"
        "    await user.keyboard('{Enter}');\n"
        "    await sharedUser.selectOptions(screen.getByRole('combobox'), 'a');\n"
        "    fake.click();\n"
        "    expect(screen.getByText('Saved')).toBeVisible();\n"
        "  });\n"
        "});\n"
    )
    findings = _run(source)
    assert _lines_and_severities(findings) == [
        (10, "error"),
        (11, "error"),
        (12, "error"),
        (13, "error"),
    ]


def test_flags_whole_dom_snapshots_and_allows_non_dom_snapshots() -> None:
    source = (
        "import { render } from '@testing-library/react';\n"
        "test('snapshots', () => {\n"
        "  const { container, baseElement, asFragment } = render(<App />);\n"
        "  expect(container).toMatchSnapshot();\n"
        "  expect(baseElement).toMatchInlineSnapshot();\n"
        "  expect(asFragment()).toMatchSnapshot();\n"
        "  expect(asFragment()).toMatchInlineSnapshot();\n"
        "  expect({ ok: true }).toMatchSnapshot();\n"
        "});\n"
    )
    findings = _run(source)
    assert _lines_and_severities(findings) == [
        (4, "warning"),
        (5, "warning"),
        (6, "warning"),
        (7, "warning"),
    ]


def test_skips_non_test_files_and_tests_without_testing_library() -> None:
    rtl_source = (
        "import { render } from '@testing-library/react';\n"
        "const { container } = render(<App />);\n"
        "expect(container).toMatchSnapshot();\n"
    )
    plain_test = (
        "test('dom helper', () => {\n  const el = document.querySelector('.box');\n  expect(el).not.toBeNull();\n});\n"
    )
    assert _run(rtl_source, path="src/Button.tsx") == []
    assert _run(plain_test, path="src/dom.test.ts", language="typescript") == []


def test_flags_direct_fire_event_and_extended_user_methods_while_skipping_deferred_arrows() -> None:
    source = (
        "import { fireEvent, screen, waitFor } from '@testing-library/react';\n"
        "import userEvent from '@testing-library/user-event';\n"
        "test('events', async () => {\n"
        "  const user = userEvent.setup();\n"
        "  await waitFor(async () => {\n"
        "    fireEvent(screen.getByRole('button'), new MouseEvent('click'));\n"
        "    await user.hover(screen.getByRole('button'));\n"
        "    await user.paste('hello');\n"
        "    const deferred = () => fireEvent.click(screen.getByRole('button'));\n"
        "    expect(deferred).toBeDefined();\n"
        "  });\n"
        "});\n"
    )
    assert _lines_and_severities(_run(source)) == [(6, "error"), (7, "error"), (8, "error")]
