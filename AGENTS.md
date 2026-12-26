# Working on pristine

[README.md](README.md) covers installation and usage. Before coding, run `pristine guide`; use `pristine checks [--json]` for executable coverage. Run the relevant checks while working and the project gate before finishing. Report failures, meaningful exceptions, and unverified behavior.

## Architecture

The distributed CLI is the Cargo binary in `src/main.rs` (library root `src/lib.rs`, build script `build.rs`).

- `src/checks/rules/` holds auto-discovered file, path, and project checks, one module per rule (`<group>_<number>_<name>/mod.rs`). `src/checks/definitions.rs` owns the check contracts; `src/checks/registry.rs` registers discovered checks in ID order. Shared helpers live in `src/checks/{core,boundaries,composition,testing}/`.
- File checks receive one parsed file (direct or batched via `VisitorFileCheck`). Path checks receive discovered paths and cached worker facts once in the main process.
- `src/project/` inspects root tooling configuration without executing the project's gate. Its inspection registry connects checks to repository loading, command parsing, and static-tool configuration readers.
- `src/catalog/` renders the seven-principle guide and executable check catalog from check descriptors. IDs identify findings and remain stable, without per-ID prose documents.
- `src/files/` owns discovery and classification; `src/syntax/` owns tree-sitter parsing and shared syntax helpers; `src/clients/` and `src/imports/` own external-client recognition and import-edge readers.
- `src/engine/` inspects files in isolated worker processes (default) or threads (`--in-process`). `src/services/` owns caching, native-tool provisioning, and scanner boundaries.
- `src/reports/` owns findings, per-file outcomes, triage, and aggregation; `src/cli/` owns arguments and text/JSON presentation.
- `src/audit/` validates native OSV evidence and advisory results. Keep extraction, lookup, and verification gaps distinct from security conclusions.

## Runtime contracts

- Workers run at most `--jobs N` processes, matching the available CPU cores by default, with binary IPC (`PRISTINE_WORKER_BIN=1`) and JSON-line `--inspect-worker` support. A crash or timeout leaves only the current file unchecked; replacement workers continue the scan.
- Tree-sitter grammars are bundled statically into the binary. Discovery respects exclusions and leaves out vendored directories. Missing paths are report evidence, not an aborted run.
- Text and JSON describe the same report. `--max N` caps displayed findings while totals and triage retain full counts. Complete verification covers only enabled detected patterns; unsupported inputs and failed boundaries remain explicit verification gaps.
- Native tools prefer exactly compatible installed binaries, otherwise verified pinned releases in a private cache. Provisioning and scanner failures are incomplete verification, never clean scans. Preserve input/output limits, finite deadlines, integrity checks, and advisory source evidence.

## Changing checks

1. Read [docs/extending-checks.md](docs/extending-checks.md). Each rule lives in `src/checks/rules/<group>_<number>_<name>/mod.rs`. Keep `CHECK`, `RUST_COVERAGE`, and behavioral tests in that module. Cargo discovers it automatically via `build.rs`. Run `make format` to format discovered modules.
2. Metadata names actual languages, patterns, and exemptions; it does not claim whole-field coverage.
3. Test observable behavior and boundaries through colocated Rust unit tests, `RUST_COVERAGE`, and end-to-end CLI integration tests in `tests/cli/`. Keep tests deterministic, with independent expected results.
4. For new detection behavior, run it on several real repositories and inspect every finding. Favor precision over recall; uncertain cases remain unverified rather than becoming false positives.
5. Keep hot-path performance invariants intact:
   - `VisitorFileCheck` `prefilter`, `start`, and `visit` must not call `parsed.has_kind(...)`, `parsed.nodes_of(...)`, or lazy semantic queries that initialize `CsrIndex` — defer those to `finish()` so `VisitorPlan::dispatch_walk` seeds `CsrIndex` in one pass (enforced by `src/engine/visitor_csr_tests.rs`).
   - Prefer `parsed.kind_of(node)` / `kind_id_for`, `field_ids(lang)` + `child_by_field_id`, and `kind_table(lang).is_leaf(id)` over `node.kind()`, `child_by_field_name`, and blind `goto_first_child()` in hot loops; avoid `node.parent()` root walks inside per-node loops (track ancestors in DFS preorder or gate cheaply first).
   - Leave `AhoCorasick` on default kind selection (do not force `AhoCorasickKind::DFA` on small pattern sets so it uses SIMD `Teddy` and avoids per-worker DFA startup cost).
   - Memoize repeated filesystem probes across files in `PathCheck`s, and bump cache format versions when changing persisted `OutcomeCache` / `PathCheckCache` / `GraphEdgeCache` schemas.

## Quality gate and pins

- `make check` builds debug and release binaries, checks formatting, lint, types, Rust unit tests, CLI integration tests, and benchmark harness tests, then scans `src`, `build.rs`, `tests`, and `benchmarks` with the release binary. It must pass with zero findings. `pristine project .` checks the Makefile and manifests and must report zero findings.
- Run `make check-all` before pushing; it adds a gitleaks history scan. No continuous CI workflow runs on pushes or PRs (the repository is private); run the gate locally before pushing.
- Native scanner tests replay reviewed responses and fake process/download boundaries; live advisory lookup and release downloads stay outside the gate.
- Native compatibility is pinned to OSV-Scanner 2.7.0. Update hashes, boundary tests, and compatibility evidence together when changing this release.
- Keep lint exceptions narrow in `pyproject.toml`: test assertions and bounded argument-list subprocess calls at test boundaries. Each exception must match intended behavior, not hide a defect.
- Commits use one-line conventional messages, `type(scope): summary`, and pass `make check`.

## Releases

- Distribution name on PyPI is `pristine-cli` (CLI command stays `pristine`). The published package is CLI-only (native Rust binary, no importable `pristine` Python module). `requires-python` is `>=3.9` for native wheel installs, while repository development tooling (`tests/cli/`, `benchmarks/`) stays pinned to Python 3.15 via `.python-version`, `[tool.uv]`, `[tool.ruff]`, and `[tool.ty.environment]`. Do not add private GitHub URLs to `[project.urls]` in `pyproject.toml`, and keep README images on public URLs (PyPI does not serve files from the wheel or private repo).
- To publish a release from `main`:
  1. Bump `version` in `pyproject.toml` and `Cargo.toml`, refresh both lockfiles, sync the dev environment, then pass `make check-all` and `pristine project .`.
  2. Commit `chore(release): prepare vX.Y.Z`, create an annotated tag `git tag -a vX.Y.Z -m "vX.Y.Z"` on `main`, and push `git push origin main vX.Y.Z`.
  3. `.github/workflows/publish.yml` runs on `v*` tag pushes (and manual `workflow_dispatch` on `main`), verifies the commit is on `origin/main`, checks `Cargo.toml`/`pyproject.toml`/tag version parity and MSRV 1.90.0, builds and smoke-tests native wheels (version metadata + all 5 bundled grammars) for Linux (`x86_64`, `aarch64` cross-compiled on `ubuntu-latest` and tested under QEMU) and macOS (`universal2`) with pinned maturin and Rust builder versions, builds and `cargo check --locked --all-targets`-verifies the trimmed sdist (Rust sources plus the two audit JSON fixtures), and publishes to PyPI via OIDC Trusted Publishing (`environment: pypi`, `attestations: false` because the repo is private). Windows is not supported.
  4. Verify the workflow run and `https://pypi.org/project/pristine-cli/`, then create the matching GitHub Release (`gh release create vX.Y.Z ...`).
