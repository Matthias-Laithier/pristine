from pristine.checks.boundaries.execution.script_pitfalls.check import CHECK
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file


def _run(source: str, path: str = "src/app.ts", language: str = "typescript") -> list[Finding]:
    return CHECK.run(parse_file(path, source, language))


def test_flags_async_foreach_and_promise_executor() -> None:
    source = (
        "items.forEach(async (x) => { await work(x); });\n"
        "items.forEach(async function (x) { await work(x); });\n"
        "items.forEach((x) => work(x));\n"
        "new Promise(async (resolve) => { resolve(await work()); });\n"
        "new Promise(async function (resolve) { resolve(1); });\n"
        "new Promise((resolve) => { resolve(1); });\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [
        (1, Severity.ERROR),
        (2, Severity.ERROR),
        (4, Severity.ERROR),
        (5, Severity.ERROR),
    ]


def test_flags_stateful_module_level_regex_in_functions() -> None:
    source = (
        "const GLOBAL_RE = /foo/g;\n"
        "const STICKY_RE = new RegExp('bar', 'yi');\n"
        "const SAFE_RE = /baz/i;\n"
        "const okTop = GLOBAL_RE.test('foo');\n"
        "function check(s: string) {\n"
        "  const localRe = /qux/g;\n"
        "  for (let m = GLOBAL_RE.exec(s); m; m = GLOBAL_RE.exec(s)) { void m; }\n"
        "  return GLOBAL_RE.test(s) || STICKY_RE.exec(s) || SAFE_RE.test(s) || localRe.test(s);\n"
        "}\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [
        (7, Severity.ERROR),
        (8, Severity.ERROR),
        (8, Severity.ERROR),
    ]
    assert all("matchAll()" in f.message for f in findings)


def test_flags_zero_arg_sort_and_mutating_react_sort_reverse() -> None:
    source = (
        "export function UserList({ items }: { items: number[] }) {\n"
        "  const a = items.sort();\n"
        "  const b = items.sort((x, y) => x - y);\n"
        "  const c = items.reverse();\n"
        "  const d = [...items].sort((x, y) => x - y);\n"
        "  const e = items.slice().reverse();\n"
        "  const f = Array.from(items).sort((x, y) => x - y);\n"
        "  const g = Object.keys(items).sort();\n"
        "  return <div>{a.length + b.length + c.length + d.length + e.length + f.length + g.length}</div>;\n"
        "}\n"
        "export function useSorted(items: number[]) {\n"
        "  return items.reverse();\n"
        "}\n"
        "export function plainHelper(items: number[], obj: Record<string, number>) {\n"
        "  const keys = Object.keys(obj).sort();\n"
        "  return items.sort((x, y) => x - y).reverse().concat(keys.length);\n"
        "}\n"
    )
    findings = _run(source, path="src/UserList.tsx", language="tsx")
    assert [(f.line, f.severity) for f in findings] == [
        (2, Severity.ERROR),
        (3, Severity.WARNING),
        (4, Severity.WARNING),
        (12, Severity.WARNING),
    ]


def test_flags_accumulating_spread_in_reduce() -> None:
    source = (
        "const a = items.reduce((acc, x) => ({ ...acc, [x]: true }), {});\n"
        "const b = items.reduce((acc, x) => [...acc, x], []);\n"
        "const c = items.reduce((acc, x) => {\n"
        "  return { ...acc, [x]: 1 };\n"
        "}, {});\n"
        "const d = items.reduce((acc, x) => {\n"
        "  acc[x] = 1;\n"
        "  return acc;\n"
        "}, {});\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [
        (1, Severity.ERROR),
        (2, Severity.ERROR),
        (3, Severity.ERROR),
    ]


def test_flags_runtime_enum_namespace_object_as_and_chained_casts() -> None:
    source = (
        "enum Color { Red, Blue }\n"
        "declare enum AmbientColor { Red }\n"
        "namespace Legacy { export const x = 1; }\n"
        "declare namespace AmbientLegacy { export const x: number; }\n"
        "declare module 'ext' { export const x: number; }\n"
        "const obj = { a: 1 } as MyType;\n"
        "const frozen = { a: 1 } as const;\n"
        "const anyObj = { a: 1 } as any;\n"
        "const unkObj = { a: 1 } as unknown;\n"
        "const cssVar = { '--gap': '8px' } as React.CSSProperties;\n"
        "const cssVarShort = { '--color': 'red', padding: 4 } as CSSProperties;\n"
        "const plainCss = { color: 'red' } as React.CSSProperties;\n"
        "const emptyMap = {} as Record<string, string>;\n"
        "const chained = val as Foo as Bar;\n"
        "const chainedAngle = <Bar>(<Foo>val);\n"
        "const viaUnknown = val as unknown as Bar;\n"
        "const viaAny = val as any as Bar;\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [
        (1, Severity.WARNING),
        (3, Severity.WARNING),
        (6, Severity.WARNING),
        (12, Severity.WARNING),
        (14, Severity.ERROR),
        (15, Severity.ERROR),
    ]


def test_flags_passthrough_catch_and_lost_error_cause() -> None:
    source = (
        "try { a(); } catch (e) { throw e; }\n"
        "try { a(); } catch (err) {\n"
        "  log(err);\n"
        "  throw new Error('boom');\n"
        "}\n"
        "try { a(); } catch (err) {\n"
        "  throw new TypeError('bad type');\n"
        "}\n"
        "try { a(); } catch (err) {\n"
        "  throw new ApiError('boom', 500);\n"
        "}\n"
        "try { a(); } catch (err) {\n"
        "  throw new Error('boom', { cause: err });\n"
        "}\n"
        "try { a(); } catch (err) {\n"
        "  throw new Error(String(err));\n"
        "}\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [
        (1, Severity.WARNING),
        (4, Severity.WARNING),
        (7, Severity.WARNING),
    ]


def test_skips_declaration_and_test_files() -> None:
    bad = "enum E { A }\nitems.forEach(async (x) => { await work(x); });\n"
    assert _run(bad, path="src/types.d.ts") == []
    assert _run(bad, path="src/app.test.ts") == []
