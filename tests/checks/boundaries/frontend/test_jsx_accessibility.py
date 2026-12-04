from tests.conftest import RunPristine, rule_findings


def test_flags_non_semantic_clickable_elements_missing_alt_and_placeholder_links(run_pristine: RunPristine) -> None:
    source = (
        "export function Toolbar({ onRun, props }: { onRun: () => void; props: Record<string, unknown> }) {\n"
        "  return (\n"
        "    <section>\n"
        "      <div onClick={onRun}>Bad</div>\n"
        "      <img src='/a.png' />\n"
        "      <a href='#'>Jump</a>\n"
        "      <a onClick={onRun}>Click</a>\n"
        "      <button type='button' onClick={onRun}>Good</button>\n"
        "      <div role='button' onClick={onRun} onKeyDown={onRun}>Accessible</div>\n"
        "      <div onClick={(event) => event.stopPropagation()}>Modal body</div>\n"
        "      <div role='presentation' onClick={onRun}>Backdrop</div>\n"
        "      <img src='/b.png' alt='' />\n"
        "      <img src='/c.png' {...props} />\n"
        "      <a href='/docs'>Docs</a>\n"
        "    </section>\n"
        "  );\n"
        "}\n"
    )
    exit_code, report = run_pristine({"Toolbar.tsx": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-22") == [(4, "error"), (5, "error"), (6, "error"), (7, "error")]


def test_flags_nullish_a11y_attrs_and_ignores_comments_in_jsx_and_stop_propagation(run_pristine: RunPristine) -> None:
    source = (
        "export function Panel({ onRun }: { onRun: () => void }) {\n"
        "  return (\n"
        "    <section>\n"
        "      <img /* comment */ src='/a.png' alt={undefined} />\n"
        "      <a onClick={onRun} href={null}>Action</a>\n"
        "      <div role='button' onClick={onRun} onKeyDown={undefined}>Click</div>\n"
        "      <div onClick={(e) => { /* keep */ e.stopPropagation(); }}>Modal</div>\n"
        "      <img /* comment */ src='/b.png' /* alt */ alt='' />\n"
        "    </section>\n"
        "  );\n"
        "}\n"
    )
    exit_code, report = run_pristine({"Panel.tsx": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-22") == [(4, "error"), (5, "error"), (6, "error")]
