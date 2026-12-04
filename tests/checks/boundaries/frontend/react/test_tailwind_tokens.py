from pristine.checks.boundaries.frontend.react.tailwind_tokens import CHECK
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file


def _run(path: str, source: str, language: str = "tsx") -> list[Finding]:
    return CHECK.run(parse_file(path, source, language))


def test_flags_arbitrary_raw_colors_and_exempts_css_vars() -> None:
    source = (
        "export function Swatch() {\n"
        "  return (\n"
        "    <div className='bg-[#ff0000] text-[rgb(10,20,30)] border-[rgba(0,0,0,0.5)] fill-[hsl(210,50%,50%)] stroke-[oklch(0.7_0.15_180)]'>\n"
        "      <span className='bg-[var(--brand-bg)] text-[var(--fg,#fff)]' />\n"
        "      <em className='bg-slate-900' />\n"
        "    </div>\n"
        "  );\n"
        "}\n"
    )
    findings = _run("src/Swatch.tsx", source)
    assert [(f.line, f.check_id, f.severity) for f in findings] == [(3, "STR-17", Severity.WARNING)] * 5


def test_flags_important_hacks_and_ignores_non_class_strings() -> None:
    source = (
        "export function Banner({ active, status }: { active: boolean; status: string }) {\n"
        "  const note = '!important';\n"
        "  return (\n"
        "    <div className='!bg-red-500 hover:!p-0 text-sm!'>\n"
        "      <span className={cn('md:hover:!text-white', clsx({ 'px-4!': active }))} />\n"
        "      <em className={status === '!bad' ? 'p-2' : 'p-4'}>{note}</em>\n"
        "    </div>\n"
        "  );\n"
        "}\n"
    )
    findings = _run("src/Banner.tsx", source)
    assert [(f.line, f.check_id, f.severity) for f in findings] == [
        (4, "STR-17", Severity.WARNING),
        (4, "STR-17", Severity.WARNING),
        (4, "STR-17", Severity.WARNING),
        (5, "STR-17", Severity.WARNING),
        (5, "STR-17", Severity.WARNING),
    ]


def test_flags_magic_arbitrary_scale_values_and_exempts_layout_and_css_funcs() -> None:
    source = (
        "export function Spacing() {\n"
        "  return (\n"
        "    <div className='p-[13px] md:px-[1.25rem] text-[15px] rounded-[6px] gap-x-[14px] leading-[18px] tracking-[0.5px]'>\n"
        "      <span className='p-[0px] px-[1px] py-[var(--sp)] pt-[calc(1rem+4px)] text-[clamp(1rem,2vw,1.5rem)] pb-[min(2rem,4vw)] pl-[max(1rem,2vw)]' />\n"
        "      <aside className='w-[320px] h-[48px] max-w-[600px] grid-cols-[200px_1fr]' />\n"
        "    </div>\n"
        "  );\n"
        "}\n"
    )
    findings = _run("src/Spacing.tsx", source)
    assert [(f.line, f.check_id, f.severity) for f in findings] == [(3, "STR-17", Severity.WARNING)] * 7


def test_flags_conflicting_utilities_and_allows_distinct_variants_and_bg_modifiers() -> None:
    source = (
        "export function Conflicts() {\n"
        "  return (\n"
        "    <div className='px-2 px-4 py-1 py-3 p-2 p-4 bg-red-500 bg-blue-500 hover:bg-red-500 hover:bg-green-500 rounded-md rounded-lg'>\n"
        "      <span className='p-4 px-6 bg-cover bg-center bg-no-repeat bg-opacity-50 bg-slate-900 hover:bg-slate-800 rounded-t-md rounded-b-lg text-sm text-gray-700 text-center' />\n"
        "    </div>\n"
        "  );\n"
        "}\n"
    )
    findings = _run("src/Conflicts.tsx", source)
    assert [(f.line, f.check_id, f.severity) for f in findings] == [(3, "STR-17", Severity.WARNING)] * 6


def test_flags_static_inline_styles_and_exempts_dynamic_and_custom_props() -> None:
    source = (
        "export function Box({ themeColor, active }: { themeColor: string; active: boolean }) {\n"
        "  return (\n"
        "    <div\n"
        "      style={{\n"
        "        color: '#fff',\n"
        "        backgroundColor: 'red',\n"
        "        padding: 16,\n"
        "        marginTop: -4,\n"
        "        fontSize: '14px',\n"
        "        borderRadius: '8px',\n"
        "        gap: 8,\n"
        "        boxShadow: '0 1px 2px #000',\n"
        "        background: themeColor,\n"
        "        margin: active ? 8 : 4,\n"
        "        '--brand': '#fff',\n"
        "        width: '100%',\n"
        "      }}\n"
        "    />\n"
        "  );\n"
        "}\n"
    )
    findings = _run("src/Box.tsx", source)
    assert [(f.line, f.check_id, f.severity) for f in findings] == [
        (line, "STR-17", Severity.WARNING) for line in range(5, 13)
    ]


def test_exempts_test_and_declaration_files() -> None:
    source = "export const Card = () => <div className='bg-[#ff0000] !p-0 p-[13px]' style={{ color: 'red' }} />;\n"
    assert _run("src/Card.test.tsx", source) == []
    assert _run("src/Card.d.ts", source, "typescript") == []


def test_exempts_space_reverse_bg_v4_modifiers_and_css_var_inline_styles() -> None:
    source = (
        "export function Styled() {\n"
        "  return (\n"
        "    <div\n"
        "      className='space-x-4 space-x-reverse space-y-2 space-y-reverse bg-red-500 bg-top-left bg-size-auto bg-position-top'\n"
        "      style={{ color: 'var(--brand-fg)', padding: `VAR(--space-md)` }}\n"
        "    />\n"
        "  );\n"
        "}\n"
    )
    assert _run("src/Styled.tsx", source) == []
