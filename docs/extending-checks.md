# Add a check to the Blood CLI

Create `pkg/checks/src/rules/<group>_<number>_<name>.blood`, for example
`pkg/checks/src/rules/str_99_placeholder.blood` for `STR-99`, then run
`make sync-rules` (which updates `pkg/checks/src/registry_generated.blood`).
Put tests in `pkg/checks/tests/rules/<group>_<number>_<name>_tests.blood` —
never put inline `test "..."` blocks or `*_tests.blood` files under `src/`.
Pick a free ID with `pristine checks` and describe exactly what triggers it.

## A rule for one source file

A `FileCheck` is a pure Blood function running on a parsed `ParsedFile` across
Python, JavaScript, TypeScript, TSX, Rust, and Blood (`.blood`).

```blood
namespace pristine.checks.rules.str_99_placeholder

pub fn run(parsed: pristine.syntax.ParsedFile) -> Vec<pristine.model.Finding> {
    let out: Vec<pristine.model.Finding> = []
    let nodes = pristine.syntax.ParsedFile.nodes_of_any(parsed, ["function_definition", "function_item"])
    for i in 0..nodes.len() {
        let id = nodes[i]
        if pristine.syntax.ParsedFile.function_name(parsed, id) == .Some("placeholder") {
            let line = pristine.syntax.ParsedFile.line_of(parsed, id)
            out.push(pristine.model.Finding.code(parsed.path, line, "STR-99", .Warning, "rename placeholder"))
        }
    }
    out
}

pub fn file_check() -> pristine.checks.FileCheck {
    pristine.checks.make_file_check(
        "STR-99",
        "Placeholder function",
        "check",
        "Functions named placeholder.",
        pristine.checks.LANGS_ALL,
        run,
    )
}
```

Then add its unit tests in `pkg/checks/tests/rules/str_99_placeholder_tests.blood`:

```blood
namespace pristine.checks.rules.str_99_placeholder

test "str_99_flags_placeholder_in_blood" {
    let parsed = pristine.syntax.ParsedFile.parse_blood_pure("app.blood", "pub fn placeholder() -> u64 { 1 }\n", false)
    let found = run(parsed)
    assert(found.len() == 1)
    assert(found[0].line == 1)
}
```

Choose a language bitmask in [definitions.blood](../pkg/checks/src/definitions.blood)
(`LANGS_ALL`, `LANGS_ALL_CORE`, `LANGS_PYTHON_ONLY`, `LANGS_SCRIPT_ONLY`,
`LANGS_RUST_ONLY`, `LANGS_RUST_AND_BLOOD`, etc.). File dispatch and
`checks --language` read the same declaration.

## A rule for paths or multiple files

A `PathCheck` runs once per scan, including on cache hits. Export `path_spec()`
and `run_path(ctx)`. Declare any worker facts required (`FACT_IMPORTS`,
`FACT_GRAPH`, `FACT_CLONES`, `FACT_STRUCTURAL`, `FACT_COHESION`,
`FACT_CONTRACTS`, `FACT_TYPES`, `FACT_SINGLETONS`, `FACT_RUST_BACKEND`).

```blood
namespace pristine.checks.rules.str_98_placeholder_module

pub fn path_spec() -> pristine.checks.PathCheckSpec {
    pristine.checks.make_path_spec(
        "STR-98",
        "Placeholder module",
        "check",
        "Source files named placeholder.blood in any directory.",
        ["blood"],
        0,
    )
}

pub fn run_path(
    ctx: pristine.checks.PathCheckContext,
) -> Vec<pristine.model.Finding> needs { std.sys.Fs, std.sys.Env, std.sys.Process, pristine.ts_ffi.TsC } {
    let out: Vec<pristine.model.Finding> = []
    for i in 0..ctx.files.len() {
        let p = ctx.files[i]
        if p.ends_with("placeholder.blood") {
            out.push(pristine.model.Finding.code(p, 1, "STR-98", .Warning, "rename placeholder.blood"))
        }
    }
    out
}
```

## A rule for project configuration

`pristine project` loads the repository once and runs each `ProjectCheck` in ID
order. Export `project_spec()` and `run_project(proj)`. Never execute the
project's commands.

## Verify the rule

```sh
make sync-rules
blood check
blood test pkg/checks/src/rules/str_99_placeholder.blood
make check
```
