# Working on pristine

[README.md](README.md) covers installation and usage. Before coding, run `pristine guide`; use `pristine checks [--json]` for executable coverage. Run the relevant checks while working and the project gate before finishing. Report failures, meaningful exceptions, and unverified behavior.

## Architecture

The distributed CLI is the Cargo binary in `rust/src/main.rs`. Use `src/pristine` as the Python reference for shared behavior. The Python-specific paths below describe that reference. For CLI changes, compare the binaries with the reference in `tests/cli/test_rust_parity.py`.

- `checks/` groups file and path checks by concern: `core/`, `boundaries/`, `composition/`, and `testing/`, split into cohesive subtopics. Each module or package defines a `CHECK` descriptor beside its implementation. `checks/definitions.py` owns the contracts; `checks/registry.py` explicitly imports and lists checks in ID order. Thresholds and detected patterns live in code. Checks share helpers through neutral modules.
- File checks receive one parsed file. Path checks receive discovered paths once in the main process and never parse with tree-sitter.
- `project/` inspects root tooling configuration without executing the project's gate. Its inspection registry connects checks to repository loading, command parsing, and static-tool configuration readers.
- `catalog/` renders the seven-principle guide and executable check catalog. File/path descriptors live with their code; project metadata describes enabled project checks. IDs identify findings and remain stable, without per-ID prose documents.
- `files/` owns discovery and classification; `syntax/` owns tree-sitter parsing and shared syntax helpers; `clients/` and `imports/` own external-client recognition and import-edge readers.
- `engine/` inspects files in isolated workers. `services/` owns process, git, scanner, grammar, and verified native-tool boundaries.
- `reports/` owns findings, per-file outcomes, worker JSON-line encoding, and aggregation; `cli/` owns arguments and text/JSON presentation. `cli/main.py` is the console entry point.
- `audit/` validates native OSV evidence and advisory results. Keep extraction, lookup, and verification gaps distinct from security conclusions.

## Runtime contracts

- Workers run at most `--jobs N` processes, half the CPU cores by default, and emit one JSON line per completed file. A crash or timeout leaves only the current file unchecked; replacement workers continue the scan.
- Rust bundles grammars. Python grammar downloads share the worker budget and announce first use on stderr. Discovery respects exclusions and leaves out vendored directories. Missing paths are report evidence, not an aborted run.
- Text and JSON describe the same report. `--max N` caps displayed findings while totals and triage retain full counts. Complete verification covers only enabled detected patterns; unsupported inputs and failed boundaries remain explicit verification gaps.
- Native tools prefer exactly compatible installed binaries, otherwise verified pinned releases in a private cache. Provisioning and scanner failures are incomplete verification, never clean scans. Preserve input/output limits, finite deadlines, integrity checks, and advisory source evidence.

## Changing checks

1. For native file, path and project checks, read [docs/extending-checks.md](docs/extending-checks.md). Each rule lives in `rust/src/checks/rules/<group>_<number>_<name>/mod.rs`. Keep `CHECK`, `RUST_COVERAGE`, and behavioral tests in that module. Cargo discovers it automatically. Run `make format` to include discovered modules.
2. For Python reference checks, define the check and its precise descriptor together, then register it explicitly in ID order. Metadata names actual languages, patterns, and exemptions; it does not claim whole-field coverage.
3. Test observable behavior and boundaries through `run_pristine` in `tests/conftest.py` (Python reference) and colocated unit tests plus `RUST_COVERAGE` (Rust). Keep tests deterministic, with independent expected results.
4. For new detection behavior, run it on several real repositories and inspect every finding. Favor precision over recall; uncertain cases remain unverified rather than becoming false positives.

## Quality gate and pins

- `make check` builds debug and release binaries, checks formatting, lint, types, tests and CLI parity, then scans Rust and Python sources and tests with the release binary. It must pass with zero findings. `pristine project .` checks the Makefile and manifests and must report zero findings.
- Run `make check-all` before pushing; it adds a gitleaks history scan. No continuous CI workflow runs on pushes or PRs (the repository is private); run the gate locally before pushing.
- Tests parse real grammars, so first use needs network access. Native scanner tests replay reviewed responses and fake process/download boundaries; live advisory lookup and release downloads stay outside the gate.
- `tree-sitter>=0.27,<0.28` and `tree-sitter-language-pack>=2.1,<3` are validated across large TS/TSX/Python codebases; keep `named_child(i)` / `child(i)` calls guarded by `named_child_count` / `child_count` because 0.27 raises `IndexError` on out-of-range indices.
- Native compatibility is pinned to OSV-Scanner 2.7.0. Update hashes, boundary tests, and compatibility evidence together when changing this release.
- Keep lint exceptions narrow in `pyproject.toml`: test assertions, bounded argument-list subprocess calls at service/test boundaries, and CLI output. Each exception must match intended behavior, not hide a defect.
- Commits use one-line conventional messages, `type(scope): summary`, and pass `make check`.

## Releases

- Distribution name on PyPI is `pristine-cli` (CLI command stays `pristine`). The published package is CLI-only (native Rust binary, no importable `pristine` Python module; breaking change from earlier pure-Python releases). `requires-python` is `>=3.9` for native wheel installs, while repository development and gates stay pinned to Python 3.15 via `.python-version`, `[tool.uv]`, `[tool.ruff]`, and `[tool.ty.environment]`. Do not add private GitHub URLs to `[project.urls]` in `pyproject.toml`, and keep README images on public URLs (PyPI does not serve files from the wheel or private repo).
- To publish a release from `main`:
  1. Bump `version` in `pyproject.toml` and `Cargo.toml`, refresh both lockfiles, sync the dev environment, then pass `make check-all` and `pristine project .`.
  2. Commit `chore(release): prepare vX.Y.Z`, create an annotated tag `git tag -a vX.Y.Z -m "vX.Y.Z"` on `main`, and push `git push origin main vX.Y.Z`.
  3. `.github/workflows/publish.yml` runs on `v*` tag pushes (and manual `workflow_dispatch` on `main`), verifies the commit is on `origin/main`, checks `Cargo.toml`/`pyproject.toml`/tag version parity and MSRV 1.90.0, builds and smoke-tests native wheels (version metadata + all 5 bundled grammars) for Linux (`x86_64`, `aarch64` cross-compiled on `ubuntu-latest` and tested under QEMU) and macOS (`universal2`) with pinned maturin and Rust builder versions, builds and `cargo check --locked --all-targets`-verifies the trimmed sdist (Rust sources plus the three `include_str!` fixtures), and publishes to PyPI via OIDC Trusted Publishing (`environment: pypi`, `attestations: false` because the repo is private). Windows is not supported.
  4. Verify the workflow run and `https://pypi.org/project/pristine-cli/`, then create the matching GitHub Release (`gh release create vX.Y.Z ...`).
