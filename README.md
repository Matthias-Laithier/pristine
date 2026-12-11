<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://gist.githubusercontent.com/Matthias-Laithier/c7285c0ee93d2471b2cf6161615e0930/raw/soap-bar-dark.svg">
    <img src="https://gist.githubusercontent.com/Matthias-Laithier/c7285c0ee93d2471b2cf6161615e0930/raw/soap-bar-light.svg" alt="pristine" width="400">
  </picture>
</p>

<p align="center">Fast structural, architectural, and defect checks for Python, JavaScript, and TypeScript — built for AI coding agents and the humans reviewing their code.</p>

<p align="center">
  <a href="https://pypi.org/project/pristine-cli/"><img src="https://img.shields.io/badge/PyPI-pristine--cli-blue" alt="PyPI"></a>
  <img src="https://img.shields.io/badge/license-MIT-green" alt="MIT License">
  <img src="https://img.shields.io/badge/python-3.15%2B-blue" alt="Python 3.15+">
</p>

Pristine catches the structural drift, copy-pasted logic, architectural shortcuts, and subtle runtime hazards that slip past standard formatters and linters. Every finding comes with a stable ID, exact location, and concrete fix.

## Install

Requires [uv](https://docs.astral.sh/uv/) and Python 3.15+:

```sh
uv tool install --python 3.15 pristine-cli
```

Upgrade later with `uv tool upgrade pristine-cli`. The installed command is `pristine`.

## Quick start

```sh
pristine check src tests            # scan source and tests
pristine check --changed --context  # check git-modified files with source lines
pristine project .                  # verify Makefile, lint/type strictness, and lockfiles
pristine guide                      # print the 7-line coding guide for agents
pristine checks                     # list all 85 checks
```

### Use with AI coding agents

Add this to your `AGENTS.md` or `CLAUDE.md`:

```text
Before coding, run `pristine guide`. Run `pristine check` on touched directories and `pristine project` on the root, then the project's gate before finishing. Report failures, meaningful exceptions, and unverified behavior.
```

## What it checks

85 high-precision checks across `.py`, `.pyi`, `.js`, `.jsx`, `.mjs`, `.cjs`, `.ts`, `.tsx`, `.mts`, and `.cts` — designed to run alongside your formatter, linter, type checker, and test suite:

- **Structure (`STR`)** — file and function size, nesting depth, noise comments, exact and structural (renamed-variable) logic clones, directory layout, and module cohesion.
- **Dependencies & Architecture (`DEP`)** — import cycles, unidirectional directory flow, public facades, fan-out and unstable hubs, dead modules, scattered contract strings, full-stack API parity, and declared package dependencies.
- **Runtime Safety (`SAFE`)** — swallowed failures, missing timeouts, injection patterns, blocking async calls, unbounded fan-out, N+1 queries, secret logging, unvalidated boundary parsing (Pydantic/Zod), and FastAPI / SQLAlchemy / React / TanStack Query / Vite / Tailwind hazards.
- **Tests (`TEST`)** — test placement, assertion-free or existence-only tests, nondeterministic sleeps and unseeded randomness, skipped/focused tests, private state access, React Testing Library craft, and untested production modules.
- **Project & Dependencies (`PROJ`, `audit`)** — Makefile targets, verification gates, strict formatter/lint/type-checker config, reproducible lockfiles, and optional `pristine audit` vulnerability checks via OSV-Scanner.

Run `pristine checks [ID|GROUP]` to see exact coverage and exemptions.

## Everyday workflow

- **Scope to your diff**: `pristine check --changed` or `--diff main` (add `--diff-lines` to report only touched lines).
- **Filter or prioritize**: `--only SAFE`, `--only STR-22`, `--triage topo` (fix foundations before callers), `--fail-on-warning`, `--json`.
- **Architecture tools**: `pristine init` generates a starter `pristine.toml`, `pristine map` prints an architectural atlas, and `pristine impact --changed --tests-only` lists the minimal tests affected by your changes.
- **Suppress one line**: add `# pristine: ignore` (or `// pristine: ignore` in JS/TS) inline or on the line above a declaration.

## Optional architecture contract (`pristine.toml`)

Drop a `pristine.toml` at your repo root (or `[tool.pristine]` in `pyproject.toml`) to enforce layers, isolated features, forbidden imports, and ownership rules:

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

## Fast by default

Pristine runs in parallel across isolated workers and automatically caches unchanged files in `.pristine_cache/` (disable with `--no-cache`):

| Repository | Language | Files | Lines | First run | Repeat run |
| --- | --- | ---: | ---: | ---: | ---: |
| requests | Python | 37 | 12k | 0.36 s | 0.19 s |
| HTTPX | Python | 60 | 18k | 0.33 s | 0.20 s |
| Zod | TypeScript | 520 | 92k | 0.86 s | 0.78 s |
| TanStack Query | TypeScript | 2,225 | 253k | 1.66 s | 1.60 s |
| Django | Python | 2,985 | 538k | 2.62 s | 2.04 s |

## License

MIT
