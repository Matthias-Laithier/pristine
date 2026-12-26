<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://gist.githubusercontent.com/Matthias-Laithier/c7285c0ee93d2471b2cf6161615e0930/raw/soap-bar-dark.svg">
    <img src="https://gist.githubusercontent.com/Matthias-Laithier/c7285c0ee93d2471b2cf6161615e0930/raw/soap-bar-light.svg" alt="pristine" width="400">
  </picture>
</p>

<p align="center">Code structure, architecture, and defect checks for Python, JavaScript, TypeScript, and Rust.</p>

<p align="center">
  <a href="https://pypi.org/project/pristine-cli/"><img src="https://img.shields.io/badge/PyPI-pristine--cli-blue" alt="PyPI"></a>
  <a href="https://pepy.tech/projects/pristine-cli"><img src="https://static.pepy.tech/personalized-badge/pristine-cli?period=total&units=INTERNATIONAL_SYSTEM&left_color=GREY&right_color=GREEN&left_text=downloads" alt="PyPI Downloads"></a>
  <img src="https://img.shields.io/badge/license-MIT-green" alt="MIT License">
  <img src="https://img.shields.io/badge/python-3.9%2B-blue" alt="Python 3.9+">
</p>

Pristine checks codebases for structural decay, duplicated logic, architectural boundary violations, and common runtime bugs. Each finding reports a stable check ID, file and line, and the fix.

## Install

Requires [uv](https://docs.astral.sh/uv/) (or `pip`/`pipx`) and Python 3.9+:

```sh
uv tool install pristine-cli
```

To update later, run `uv tool upgrade pristine-cli`. The installed command is `pristine`.

`pristine-cli` is a **CLI-only** distribution: wheels ship only the native Rust `pristine` executable with bundled grammars and no importable `pristine` Python package (breaking change from earlier pure-Python releases). Prebuilt wheels are published for Linux (`x86_64`, `aarch64`) and macOS (`universal2`); Windows is not supported.

To build from a source checkout, use Rust 1.90+ and `cargo install --locked --path .`. Repository development checks (`make check`) also use Python 3.15+ and `uv` for CLI integration tests and benchmarks.

## Quick start

```sh
pristine check src tests            # scan source and tests
pristine check --changed --context  # check git-modified files with source lines
pristine project .                  # check Makefile, lint/type config, and lockfiles
pristine guide                      # print the 7-line guide for coding agents
pristine checks                     # list the checks and their scope
pristine checks --language rust     # list checks applicable to Rust
pristine checks SAFE --language rust --json
```

To use Pristine with an AI coding agent, add this to `AGENTS.md` or `CLAUDE.md`:

```text
Before coding, run `pristine guide`. Run `pristine check` on touched directories and `pristine project` on the root, then the project's gate before finishing. Report failures, meaningful exceptions, and unverified behavior.
```

## What it checks

`pristine checks --json` includes `scope` (`file`, `path`, or `project`) and a `languages` array for each check. Use `--language` with `rust`, `python`, `javascript` (including JSX), `typescript` (including TSX), or `sql` (migration paths only). An empty array marks language-independent checks such as asset placement and project tooling. The filter applies to the catalog; `pristine check` selects checks from the files it discovers.

Checks cover `.py`, `.pyi`, `.js`, `.jsx`, `.mjs`, `.cjs`, `.ts`, `.tsx`, `.mts`, `.cts`, and `.rs`. Run Pristine alongside your formatter, linter, type checker, and test suite.

- **Structure (`STR`)** - file and function size, nesting depth, comments, exact and structural (renamed-variable) function clones, directory layout, and module cohesion.
- **Dependencies (`DEP`)** - import cycles, unidirectional directory flow, public facades, fan-out and unstable hubs, dead modules, scattered contract strings, full-stack API parity, and declared package dependencies.
- **Safety (`SAFE`)** - swallowed errors, missing timeouts, injection patterns, blocking async calls, unbounded fan-out, N+1 queries, secret logging, unvalidated boundary parsing (Pydantic and Zod), and FastAPI, SQLAlchemy, React, TanStack Query, Vite, and Tailwind issues.
- **Tests (`TEST`)** - test placement, assertion-free or existence-only tests, sleeps and unseeded randomness, skipped or focused tests, private state access, React Testing Library patterns, and untested production modules.
- **Project (`PROJ`, `audit`)** - Makefile targets, verification gates, strict formatter/lint/type-checker config, lockfiles, and optional `pristine audit` checks via OSV-Scanner.

Run `pristine checks [ID|GROUP]` to print exact coverage and exemptions.

To add a native file, path or project check, put its descriptor, implementation and tests in `src/checks/rules/<group>_<number>_<name>/mod.rs`. Cargo discovers the rule on the next build. See `docs/extending-checks.md` in the source checkout for examples and `benchmarks/README.md` for comparing two CLI builds.

For Rust, `pristine checks SAFE --language rust` lists patterns such as discarded I/O errors, detached Tokio tasks, synchronous lock guards held across `.await`, and unbounded queues. `pristine checks TEST --language rust` covers inline tests and separate test files. Pristine uses syntax and local bindings to recognize these patterns. It does not expand arbitrary macros, resolve all receiver types, or follow values through other functions. Run `cargo clippy` and `cargo test` alongside it.

## Common flags

- Scope to a diff with `--changed` or `--diff main` (add `--diff-lines` to report only touched lines).
- Filter or order output with `--only SAFE`, `--only STR-22`, `--triage topo`, `--fail-on-warning`, or `--json`.
- Inspect repo architecture with `pristine init` (starter `pristine.toml`), `pristine map` (dependency atlas), and `pristine impact --changed --tests-only` (affected tests).

## Architecture contract (`pristine.toml`)

Add `pristine.toml` at the repo root (or `[tool.pristine]` in `pyproject.toml`) to enforce layers, isolated features, forbidden imports, and ownership rules:

```toml
exclude = ["generated/**"]
layers = ["api", "services", "domain"]
isolated = ["src/features/*"]

[[boundaries]]
from = "src/domain/**"
forbid = ["src/api/**"]
reason = "keep domain independent of transport"

[[forbidden_imports]]
module = "requests"
reason = "use httpx instead"
allow_in = ["tests/**"]

[[ownership]]
only_in = ["src/paths.py"]
calls = ["pathlib.Path", "os.path.join"]
reason = "centralize filesystem paths"
```

## Performance

Pristine inspects files in isolated worker processes by default. `--jobs N` limits concurrency to N file workers and defaults to the available CPU cores, with a minimum of one. A failed or timed-out worker leaves its current file unchecked. File results in `.pristine_cache/` depend on the effective contract. Pass `--no-cache` to recheck every selected file.

For trusted local sources, `pristine check --in-process --jobs 4 .` runs file checks on threads and avoids worker startup and binary IPC transfer. Rust panics that unwind leave the affected file unchecked. Threads share a process: a native crash or stack overflow can terminate the scan, and a blocked read or parser has no per-file timeout. Use the default workers when you need fault isolation.

`--only` reuses complete cached results where available. On a miss it runs just the selected rules and their required analysis, leaving the full file cache untouched. Full scans save small edits in a bounded delta and periodically compact the cache. The import graph reuses resolved edges when the import records and resolution inputs still match, and unchanged full git-root scans reuse cached repository path-check results. Pass `--no-cache` to bypass all caches.

| Repository | Language | Files | Lines | First run | Repeat run |
| --- | --- | ---: | ---: | ---: | ---: |
| requests | Python | 37 | 12k | 0.22 s | 0.03 s |
| HTTPX | Python | 60 | 18k | 0.13 s | 0.03 s |
| Zod | TypeScript | 527 | 108k | 0.47 s | 0.07 s |
| TanStack Query | TypeScript | 2,306 | 279k | 1.44 s | 0.19 s |
| Django | Python | 2,985 | 564k | 2.51 s | 0.24 s |

## License

MIT
