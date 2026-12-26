# Add a check to the native CLI

Create `src/checks/rules/<group>_<number>_<name>/mod.rs`, for example
`src/checks/rules/str_99_placeholder/mod.rs` for `STR-99`. This single file is
the entry point for the rule.
Cargo discovers the file on the next build. Keep the descriptor, implementation,
positive fixture and boundary tests together. The examples below are complete
files. Pick a free ID with `pristine checks` and describe exactly what triggers it.

## A rule for one source file

A `FileCheck` runs in a worker on an already parsed file. Use `parsed.nodes_of`
for specific syntax kinds and `parsed.text_of` for optional fields. This example
flags a function named `placeholder` in Python and Rust.

```rust
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of};

pub const CHECK: FileCheck = FileCheck {
    check_id: "STR-99",
    title: "Placeholder function",
    summary: "Python and Rust functions named placeholder, including tests.",
    languages: CheckLanguages::PythonAndRust,
    anchor: FindingScope::Line,
    run,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production("src/lib.rs", "fn placeholder() {}\n"));

fn run(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["function_definition", "function_item"])
        .into_iter()
        .filter(|node| parsed.text_of(node.child_by_field_name("name")) == Some("placeholder"))
        .map(|node| {
            Finding::code(
                &parsed.path,
                line_of(node),
                CHECK.check_id,
                Severity::Warning,
                "rename placeholder",
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::Language;

    #[test]
    fn checks_declarations_in_both_languages() {
        let python = ParsedFile::parse(
            "app.py".into(),
            Language::Python,
            "def placeholder(): pass".into(),
            false,
        )
        .unwrap();
        assert_eq!(run(&python)[0].line, 1);
        let rust = ParsedFile::parse(
            "app.rs".into(),
            Language::Rust,
            "fn real() { placeholder(); }".into(),
            false,
        )
        .unwrap();
        assert!(run(&rust).is_empty());
    }
}
```

Choose `CheckLanguages` in [definitions.rs](../src/checks/definitions.rs).
`ScriptOnly` includes JavaScript and TypeScript. JSX follows JavaScript; TSX follows
TypeScript. File dispatch and `checks --language` use the same declaration.

### Sharing a syntax traversal

Start with `FileCheck`. When a rule visits specific syntax kinds, it can share a
single traversal with other rules through `VisitorFileCheck`. See the
[Python match rule](../src/checks/rules/str_26_banned_match/mod.rs) for a
stateless callback and [function size](../src/checks/rules/str_2_function_size/mod.rs)
for per-file state. Keep the standalone `run` function delegated to
`CHECK.visitor.run(parsed)` so fixtures exercise the same callbacks. A prefilter
may skip a file only when that file cannot contain a match. Test the rule both
alone and with other visitors enabled.

Reuse the lazy semantic data on `ParsedFile` when resolving bindings. Python
checks can borrow `import_bindings_ref()` and `all_parameter_names_ref()`.
Rust checks can use `RustResolver` for scoped imports. JavaScript and TypeScript
test rules share `script_test_semantics()`.

Keep `prefilter`, `start`, and `visit` free of `parsed.has_kind(...)`,
`parsed.nodes_of(...)`, and lazy semantic queries that initialize `CsrIndex`:
the shared visitor walk populates `CsrIndex` at the end of the pass, so defer
index-backed or binding-backed work to `finish()` (`src/engine/visitor_csr_tests.rs`
enforces this). In hot loops, prefer `parsed.kind_of(node)` / `kind_id_for`,
`field_ids(lang)` + `child_by_field_id`, and `kind_table(lang).is_leaf(id)` over
`node.kind()`, `child_by_field_name`, and repeated `node.parent()` walks, and
let `AhoCorasick` pick its default SIMD engine rather than forcing `DFA` on
small pattern sets.

## A rule for paths or multiple files

A `PathCheck` runs once per scan (reused from `PathCheckCache` on unchanged full
git-root warm scans). Its language list informs the catalog. Use `SOURCE_LANGUAGES`
or a slice of lowercase names: `python`, `javascript`, `typescript`, `rust`, `sql`.
The check itself selects relevant paths from `ctx.files`. Memoize repeated
filesystem probes across files so monorepos do not trigger per-file `stat` storms.
Use `&[]` for language-independent checks, as in [asset placement](../src/checks/rules/str_7_asset_placement/mod.rs).

```rust
use crate::checks::definitions::{FindingScope, PathCheck, PathCheckContext};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use std::path::Path;

pub const CHECK: PathCheck = PathCheck {
    check_id: "STR-98",
    title: "Placeholder module",
    summary: "Rust source files named placeholder.rs in any directory.",
    languages: &["rust"],
    anchor: FindingScope::File,
    facts: &[],
    run,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/placeholder.rs",
    &[("src/placeholder.rs", "pub fn example() {}\n")],
));

fn run(ctx: &PathCheckContext) -> Vec<Finding> {
    ctx.files
        .iter()
        .filter(|path| Path::new(path).ends_with("placeholder.rs"))
        .map(|path| Finding::code(path, 1, CHECK.check_id, Severity::Warning, "rename placeholder.rs"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_only_the_exact_file_name() {
        let files = ["src/old_placeholder.rs".into(), "src/placeholder.rs".into()];
        let ctx = PathCheckContext {
            files: &files,
            outcomes: &Default::default(),
            graph_files: None,
        };
        let found = run(&ctx);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, "src/placeholder.rs");
    }
}
```

For cross-file analysis, read `ctx.outcomes` and declare the facts you need.
`--no-cache --only` extracts just the selected facts, so always test that mode.
`Fact::Imports` requests import records. `Fact::Graph` also expands changed scans
to repository targets and restricts code findings to changed paths. Unchanged
files may have no outcome. Preserve verification failures. Other available facts
are `Clones`, `Structural`, `Cohesion`, `Contracts`, `Types`, `Singletons` and
`RustBackend` (routes, mounts and environment keys). See [CheckedOutcome](../src/reports/outcomes.rs).
Adding a grammar or collecting a new kind of worker fact requires engine changes.

## A rule for project configuration

`pristine project` loads the repository once and runs each `ProjectCheck` in ID
order. Use the loaded `Project` and its reader to keep track of checked and
unreadable inputs. Never execute the project's commands. A project rule has no
source-language filter or Rust fixture. This example checks for a root Makefile
when the repository has a `Cargo.toml`.

```rust
use crate::checks::definitions::{FindingScope, ProjectCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::project::repository::loading::Project;
use crate::reports::findings::{Finding, Severity};

pub const CHECK: ProjectCheck = ProjectCheck {
    anchor: FindingScope::File,
    check_id: "PROJ-99",
    title: "Cargo build entry point",
    summary: "Require a root Makefile for Cargo projects.",
    run,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

fn run(project: &Project) -> Vec<Finding> {
    if project.makefile_path.is_some() || !project.entries.contains("Cargo.toml") {
        return Vec::new();
    }
    vec![Finding::code(
        project.shown("Cargo.toml"),
        1,
        CHECK.check_id,
        Severity::Warning,
        "add a root Makefile",
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests_support::{TempProject, loaded};

    #[test]
    fn checks_only_cargo_roots_without_a_makefile() {
        let root = TempProject::new();
        assert!(run(&loaded(&root)).is_empty());
        root.write("Cargo.toml", "[workspace]\n");
        assert_eq!(run(&loaded(&root)).len(), 1);
        root.write("Makefile", "check:\n\tcargo test\n");
        assert!(run(&loaded(&root)).is_empty());
    }
}
```

## Choose the finding location

| `FindingScope` | What `--diff-lines` includes | Display |
| --- | --- | --- |
| `Line` | Edits to the reported line | Line and optional context |
| `FileOnFirstLine` | Edits to the reported line | File for line 1, otherwise the line and optional context |
| `Function` | Edits inside a function whose declaration is on the reported line | Declaration line |
| `EnclosingFunction` | Edits inside a function containing the reported line | Reported line |
| `File` | Any edit to the file | File, without a snippet |
| `FileWithLine` | Any edit to the file | Line and optional context |

## Verify the rule

For rules covering Rust, supply a positive `RUST_COVERAGE` fixture as above.
Use `RustCoverage::test_file` for test code, `generated` for computed sources,
or `path_with_manifest` for a custom Cargo manifest. For other rules use
`#[cfg(test)] pub const RUST_COVERAGE: Option<RustCoverage> = None;`.
Add `#[cfg(test)]` tests for negative cases and each language you support.

```sh
cargo test --locked --lib rust_coverage
cargo run --locked -- checks STR-99 --language rust --json
cargo run --locked -- check --no-cache --only STR-99 path/to/fixture.rs
make check
```

Run `make format` before `make check`. Cargo alone cannot format modules discovered
by [the build script](../build.rs). Put rule-specific helpers and tests beside
`mod.rs`. Keep genuinely shared analysis in `checks/core`, `checks/boundaries`,
`checks/testing`, or `checks/composition`. Avoid importing one rule from another.
The repository contract declares rule entry files so `DEP-12` can follow helpers
without relying on local build artifacts.
