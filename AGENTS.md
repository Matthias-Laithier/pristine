# Working on pristine

[README.md](README.md) covers installation and usage. Before coding, run `pristine guide`; use `pristine checks [--json]` for executable coverage. Run the relevant checks while working and the project gate before finishing. Report failures, meaningful exceptions, and unverified behavior.

## Architecture

The distributed CLI is a native Blood 0.0.19 workspace (`workspace.blood`, `package.lock`), with the binary entrypoint in `app/src/main.blood` (`pristine.app.main`).

- `pkg/ts_ffi/` isolates the pinned Tree-sitter 0.27.3 runtime and C grammars (`python 0.25.0`, `javascript 0.25.0`, `typescript/tsx 0.23.2`, `rust 0.24.2`, fetched and SHA-256-verified into the gitignored `pkg/ts_ffi/vendor/` via `tools/fetch_grammars.py` / `make install`) behind a flat-CST C bridge (`c/ts_bridge.c`) so all checks remain pure Blood.
- `pkg/syntax/` provides the unified `ParsedFile` flat CST, CSR kind index, native pure-Blood 0.0.19 lexer/parser (`blood_*.blood`), and Python/JS-TS/Rust/Blood syntax, scope, call, and test-scope helpers.
- `pkg/model/` owns findings, per-file outcomes, reports, Tarjan SCC triage, settings, repository contracts (`pristine.toml` / `[tool.pristine]`), and catalog descriptors.
- `pkg/files/` owns discovery, exclusion globs, vendor/generated/test classification, path ops, and git diff/hunk readers.
- `pkg/clients/` owns external-client recognition and dependency-injection detection; `pkg/imports/` owns multi-language import extraction and repository dependency graphs (Python, JS/TS + `tsconfig`, Rust, and Blood namespaces).
- `pkg/project/` inspects root tooling configuration (Makefile, `pyproject.toml`, `package.json`, `Cargo.toml`, `package.blood`/`workspace.blood`, and static-tool configs) without executing project gates.
- `pkg/audit/` validates native OSV-Scanner 2.7.0 evidence and advisory results with pinned SHA-256 artifacts, bounded transport/process execution, and strict JSON/schema validation.
- `pkg/checks/` holds check descriptors (`definitions.blood`), shared helpers (`core_*`, `boundaries_*`, `composition_*`, `testing_*`), one rule file per check under `pkg/checks/src/rules/<group>_<number>_<name>.blood`, and the generated registry (`registry_generated.blood` via `tools/sync_rules.py`).
- `pkg/engine/` orchestrates single-file inspection, worker fact extraction, isolated worker processes (`--inspect-worker` with binary `PRISTINE_WORKER_BIN=1` and JSON-line codecs), `--in-process` execution, and the partitioned disk `OutcomeCache` (`outcomes-*.bin` + `.delta.bin`).
- `app/` owns CLI argument parsing, byte-exact text and JSON rendering, and `map`/`impact`/`init` subcommands.

## Runtime contracts

- Workers run at most `--jobs N` processes, half the CPU cores by default, with binary IPC (`PRISTINE_WORKER_BIN=1`) and JSON-line `--inspect-worker` support. A crash or timeout leaves only the current file unchecked; replacement workers continue the scan.
- Tree-sitter grammars are bundled statically into the binary; `.blood` files are parsed natively in pure Blood. Discovery respects exclusions and leaves out vendored directories. Missing paths are report evidence, not an aborted run.
- Text and JSON describe the same report. `--max N` caps displayed findings while totals and triage retain full counts. Complete verification covers only enabled detected patterns; unsupported inputs and failed boundaries remain explicit verification gaps.
- Native tools prefer exactly compatible installed binaries, otherwise verified pinned releases in a private cache. Provisioning and scanner failures are incomplete verification, never clean scans. Preserve input/output limits, finite deadlines, integrity checks, and advisory source evidence.

## Changing checks

1. Read [docs/extending-checks.md](docs/extending-checks.md). Add one file `pkg/checks/src/rules/<group>_<number>_<name>.blood` exporting `file_check()` (or `path_spec()` + `run_path()`, or `project_spec()` + `run_project()`), put its unit tests in `pkg/checks/tests/rules/<group>_<number>_<name>_tests.blood` (no tests in `src/`), then run `make sync-rules`.
2. Metadata names actual languages, patterns, and exemptions; it does not claim whole-field coverage.
3. Test observable behavior and boundaries through colocated Blood unit tests and end-to-end CLI integration tests in `tests/cli/`. Keep tests deterministic, with independent expected results.
4. For new detection behavior, run it on several real repositories and inspect every finding. Favor precision over recall; uncertain cases remain unverified rather than becoming false positives.

## Quality gate and pins

- `make check` verifies rule registry sync, checks formatting, runs `ruff`, `ty`, `blood check`, builds debug and release binaries (`target/debug/pristine` and `target/release/pristine`), runs `blood test --all-reaching`, `pytest` (`tests` and `benchmarks/tests`), and self-checks `tests`, `benchmarks`, and `pristine project .`.
- Run `make check-all` before pushing; it adds a gitleaks history scan.
- Native scanner tests replay reviewed responses and fake process/download boundaries; live advisory lookup and release downloads stay outside the gate.
- Native compatibility is pinned to OSV-Scanner 2.7.0. Update hashes, boundary tests, and compatibility evidence together when changing this release.
- Commits use one-line conventional messages, `type(scope): summary`, and pass `make check`.
