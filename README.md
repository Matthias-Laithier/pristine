<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://gist.githubusercontent.com/Matthias-Laithier/c7285c0ee93d2471b2cf6161615e0930/raw/soap-bar-dark.svg">
    <img src="https://gist.githubusercontent.com/Matthias-Laithier/c7285c0ee93d2471b2cf6161615e0930/raw/soap-bar-light.svg" alt="pristine" width="400">
  </picture>
</p>

<p align="center">Code structure, architecture, and defect checks for Python, JavaScript, and TypeScript.</p>

<p align="center">
  <a href="https://pypi.org/project/pristine-cli/"><img src="https://img.shields.io/badge/PyPI-pristine--cli-blue" alt="PyPI"></a>
  <img src="https://img.shields.io/badge/license-MIT-green" alt="MIT License">
  <img src="https://img.shields.io/badge/python-3.15%2B-blue" alt="Python 3.15+">
</p>

Pristine checks codebases for structural decay, duplicated logic, architectural boundary violations, and common runtime bugs. Each finding reports a stable check ID, file and line, and the fix.

## Install

Requires [uv](https://docs.astral.sh/uv/) and Python 3.15+:

```sh
uv tool install --python 3.15 pristine-cli
```

To update later, run `uv tool upgrade pristine-cli`. The installed command is `pristine`.

## Quick start

```sh
pristine check src tests            # scan source and tests
pristine check --changed --context  # check git-modified files with source lines
pristine project .                  # check Makefile, lint/type config, and lockfiles
pristine guide                      # print the 7-line guide for coding agents
pristine checks                     # list all 92 checks
```

To use Pristine with an AI coding agent, add this to `AGENTS.md` or `CLAUDE.md`:

```text
Before coding, run `pristine guide`. Run `pristine check` on touched directories and `pristine project` on the root, then the project's gate before finishing. Report failures, meaningful exceptions, and unverified behavior.
```

## What it checks

92 checks cover `.py`, `.pyi`, `.js`, `.jsx`, `.mjs`, `.cjs`, `.ts`, `.tsx`, `.mts`, and `.cts`. Run Pristine alongside your formatter, linter, type checker, and test suite.

- **Structure (`STR`)** - file and function size, nesting depth, comments, exact and structural (renamed-variable) function clones, directory layout, and module cohesion.
- **Dependencies (`DEP`)** - import cycles, unidirectional directory flow, public facades, fan-out and unstable hubs, dead modules, scattered contract strings, full-stack API parity, and declared package dependencies.
- **Safety (`SAFE`)** - swallowed errors, missing timeouts, injection patterns, blocking async calls, unbounded fan-out, N+1 queries, secret logging, unvalidated boundary parsing (Pydantic and Zod), and FastAPI, SQLAlchemy, React, TanStack Query, Vite, and Tailwind issues.
- **Tests (`TEST`)** - test placement, assertion-free or existence-only tests, sleeps and unseeded randomness, skipped or focused tests, private state access, React Testing Library patterns, and untested production modules.
- **Project (`PROJ`, `audit`)** - Makefile targets, verification gates, strict formatter/lint/type-checker config, lockfiles, and optional `pristine audit` checks via OSV-Scanner.

Run `pristine checks [ID|GROUP]` to print exact coverage and exemptions.

## Common flags

- Scope to a diff with `--changed` or `--diff main` (add `--diff-lines` to report only touched lines).
- Filter or order output with `--only SAFE`, `--only STR-22`, `--triage topo`, `--fail-on-warning`, or `--json`.
- Inspect repo architecture with `pristine init` (starter `pristine.toml`), `pristine map` (dependency atlas), and `pristine impact --changed --tests-only` (affected tests).
- Suppress a line with `# pristine: ignore` (or `// pristine: ignore` in JS/TS), either inline or on the line above a declaration.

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

Pristine runs across parallel worker processes and caches unchanged files in `.pristine_cache/` (pass `--no-cache` to bypass it).

| Repository | Language | Files | Lines | First run | Repeat run |
| --- | --- | ---: | ---: | ---: | ---: |
| requests | Python | 37 | 12k | 0.36 s | 0.19 s |
| HTTPX | Python | 60 | 18k | 0.33 s | 0.20 s |
| Zod | TypeScript | 520 | 92k | 0.86 s | 0.78 s |
| TanStack Query | TypeScript | 2,225 | 253k | 1.66 s | 1.60 s |
| Django | Python | 2,985 | 538k | 2.62 s | 2.04 s |

## License

MIT
