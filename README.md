<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/soap-bar-dark.svg">
    <img src="assets/brand/soap-bar-light.svg" alt="pristine" width="400">
  </picture>
</p>

<p align="center">Predictable code structure and defect checks for AI coding agents.</p>

<p align="center">
  <a href="https://github.com/Matthias-Laithier/pristine/actions/workflows/check.yml"><img src="https://github.com/Matthias-Laithier/pristine/actions/workflows/check.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/Matthias-Laithier/pristine/releases/latest"><img src="https://img.shields.io/github/v/release/Matthias-Laithier/pristine" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/Matthias-Laithier/pristine" alt="License"></a>
  <a href="pyproject.toml"><img src="https://img.shields.io/badge/python-3.15%2B-blue" alt="Python 3.15+"></a>
</p>

Pristine checks code structure and defect patterns in Python, JavaScript and TypeScript. Findings include a stable ID, location and fix. A seven-bullet guide handles decisions that need judgment.

## Quick start

```sh
uv tool install --python 3.15 git+https://github.com/Matthias-Laithier/pristine
```

```sh
pristine guide
pristine checks
pristine check src tests
pristine check --changed --context
pristine project .
```

Add to `AGENTS.md` or `CLAUDE.md`:

```
Before coding, run pristine guide. Run pristine check on touched directories and pristine project on the root, then the project's gate before finishing. Report failures, meaningful exceptions, and unverified behavior.
```

## What it checks

79 source checks cover file and function size, nesting, comments, placement, canonical filesystem paths (`paths.py`/`paths.ts`), `__init__.py` hygiene, feature & module cohesion, module gravity, unidirectional imports, public facades, fan-out & unstable hubs, dead modules, scattered contract strings, full-stack FastAPI/React parity, declared package deps, architecture & ownership contracts, singleton resource discipline, FastAPI/SQLAlchemy/Pydantic v2/Tenacity runtime safety, loop N+1 queries, cache & queue bounds, boundary parsing (Pydantic/Zod), HTTP response checks, transport safety, secret logging, injection patterns, async work, React/TanStack Query/Vite/Tailwind rules (including banned `useEffect`/`useLayoutEffect`/`useInsertionEffect`, Rules of Hooks, render purity & Context stability, nested components, index keys, accessibility, Zod/TS drift, Tailwind token discipline, client env secrets and HMR/tree-shaking hygiene) and test quality (including RTL craft and static test reachability). Four project check families inspect the Makefile, anti-hang verification gates, static tools (including ESLint v9 flat config and Biome) and reproducible/non-conflicting lockfiles. `pristine checks [ID|GROUP] [--json]` lists exact coverage from the implementations.

Check IDs are grouped as `STR` (structure), `DEP` (dependencies), `SAFE` (safety), `TEST` (tests) and `PROJ` (project). JSON uses `check_id`, `by_check` and `distinct_checks`. Version 0.12.0 replaces the old IDs and JSON field names without compatibility aliases.

Supported source: `.py`, `.pyi`, `.js`, `.jsx`, `.mjs`, `.cjs`, `.ts`, `.tsx`, `.mts`, `.cts`. Other languages are reported as unsupported. Python and Prisma SQL migrations retain history checks. Import-graph checks resolve both relative imports and TypeScript `tsconfig.json` `baseUrl`/`paths`/`extends`/`references`/`${configDir}` aliases.

Checks favor precision over recall. A clean scan establishes only the advertised patterns. Use Pristine alongside your formatter, linter, type checker and tests. Generic floating promises need type-aware ESLint; untyped JavaScript mutation and custom test frameworks remain outside the detected patterns.

## Repository contract (optional)

Add a `pristine.toml` at the repository root (or `[tool.pristine]` in `pyproject.toml`) to declare project exclusions, canonical path/service/shared directories, entrypoints, top-down layers (enforced transitively), isolated sibling features, cross-boundary restrictions, forbidden imports, single-home `[[ownership]]` rules, and `empty_init_files`:

```toml
exclude = ["generated/**"]
service_dirs = ["services", "src/adapters"]
path_files = ["src/paths.py"]
entrypoints = ["src/app/main.py"]
shared_dirs = ["src/contracts"]
empty_init_files = false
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
reason = "centralize filesystem paths in paths.py"
```

Run `pristine init` to infer a starter contract from the repository graph, `pristine map` for a deterministic architectural atlas, and `pristine impact --changed --tests-only` for reverse blast radius and minimal affected tests.

## Reports

Use `--changed` or `--diff <ref>` (optionally with `--diff-lines` to report only touched lines) to scope checks to git-modified and untracked files, `--only <ID|GROUP>` to filter reported findings, `--context` to include offending source lines, `--triage topo` to order fixes from upstream foundations to leaf consumers, `--baseline <file>` (with `pristine baseline --write <file>` and `--prune-baseline`) for a monotonic ratchet that also blocks suppression creep, `--fail-on-warning` to exit 1 on warnings, `--json` for structured results, `--max N` to limit displayed findings, and `--exclude <glob>` to skip paths. Totals retain every finding, and non-zero suppression counts are surfaced in the summary. Workers run in isolation, with half the CPU cores by default; `--jobs N` sets the limit. Grammars download on first use. Discovery respects git ignores and skips vendored and generated code.

Results of unchanged files are reused from `.pristine_cache/` at the repository root, which ignores itself in git. A file is checked again when its content or path changes, when any other file or directory the checks read while inspecting it changes, or when pristine, the parser packages, the grammars or Python change. Pristine records those reads as the checks run, so no check needs to declare them. Crashes and timeouts are never reused. `--no-cache` checks every file and leaves the cache untouched; `PRISTINE_CACHE_DIR` moves it. Without a writable location, every file is checked.

Exit codes: **0** completed without errors, **1** error findings (or warnings with `--fail-on-warning`), **2** invalid usage, **3** incomplete verification. Warnings alone return 0 by default. Scanner failures take priority over findings and never produce a clean verdict.

## Suppressions

A comment containing `pristine: ignore` suppresses the findings on its line. A standalone pragma comment, with nothing before it on its line, also suppresses the next line, so it can sit above a declaration. It works alongside another tool's directive in the same comment:

```py
value = compute()  # type: ignore[attr-defined]  # pristine: ignore
```

```py
# pristine: ignore
def legacy_settings() -> dict[str, Any]:
    ...
```

`//` and `/* */` comments work the same way in JavaScript and TypeScript. Pragmas suppress findings from source checks; path checks and project checks still report, and the comment check allows pragma comments.

<details>
<summary>Project-check coverage</summary>

`pristine project` inspects configuration without executing the project's gate. Python annotation coverage requires strict mypy or Ruff's ANN001/002/003/201/202/204/205/206 rules. Unsupported configurations, overrides and incomplete source scope produce verification findings. It complements the project's formatter, linter, type checker and tests.

</details>

## Dependency audit

Optional known-advisory lookup through [OSV-Scanner](https://github.com/google/osv-scanner):

```sh
pristine audit .
pristine audit path/to/uv.lock --json --max 10
```

Supports one `uv.lock`, or a directory containing it. Online lookup sends package identities to OSV. Results cover native-extracted PyPI package/version advisory matches; they establish neither exploitability nor the absence of vulnerabilities. Reported fixed versions are advisory context, not upgrade recommendations.

<details>
<summary>Native tools and verification limits</summary>

OSV-Scanner 2.7.0 uses a compatible installed binary or a verified official release cached in `~/.pristine-native-tools`. macOS/Linux on arm64 and x86_64 are supported. First use requires network access; the cached binary is rechecked for integrity. No global installation or audited-project dependency installation occurs. Failed provisioning or unsafe caches produce incomplete verification.

Audit input/output is capped at 8 MiB with a 300-second deadline. Downloads have a 64 MiB cap and finite deadline. Leaf symlinks are refused. Verification requires matching source evidence and a positive package count. Unknown diagnostics, skips, filters and contradictory exits remain failures. Advisory freshness, installed dependencies, package origins and reachability are outside the audit scope.

Requires [uv](https://docs.astral.sh/uv/) and Python 3.15+. The PyPI package named `pristine` is unrelated. `tree-sitter<0.26` avoids known parser crashes. Live advisory lookups and release downloads stay outside the test gate.

</details>

## Performance

Full-repository `pristine check . --json` on an Apple M5 Pro (macOS, Python 3.15) with nine workers and cached grammars, median of 5 runs measured 2026-11-12. A first run checks every file; a repeat run reuses results of unchanged files from `.pristine_cache/`.

| Repository at revision | Language | Files | Lines | First run | Repeat run |
| --- | --- | ---: | ---: | ---: | ---: |
| [requests](https://github.com/psf/requests/tree/3c7baaa05ab4aa49cc819ce3a819d260de19c157) | Python | 37 | 12,032 | 0.36 s | 0.19 s |
| [HTTPX](https://github.com/encode/httpx/tree/b5addb64f0161ff6bfe94c124ef76f6a1fba5254) | Python | 60 | 17,753 | 0.33 s | 0.20 s |
| [ky](https://github.com/sindresorhus/ky/tree/3541888878c4d303a8bc2ad61815f4e048f55a5d) | TypeScript | 98 | 36,231 | 0.41 s | 0.28 s |
| [Zod](https://github.com/colinhacks/zod/tree/19c40d2072288b4cafec851e9d056a72a88e5973) | TypeScript | 520 | 92,471 | 0.86 s | 0.78 s |
| [TanStack Query](https://github.com/TanStack/query/tree/9b528b5e51844197a6cb795822edc38569f1dff9) | TypeScript | 2,225 | 252,946 | 1.66 s | 1.60 s |
| [Django](https://github.com/django/django/tree/2d89a635128e1fe91fb01ebd6ec2672ab1f2dd0a) | Python | 2,985 | 537,551 | 2.62 s | 2.04 s |

## Contributing

See [AGENTS.md](AGENTS.md) for architecture, check metadata, tests, and the quality gate.

## License

[MIT](LICENSE)
