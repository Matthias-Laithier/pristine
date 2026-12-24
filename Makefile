.PHONY: dev install sync-rules check check-all format format-check lint typecheck test selfcheck binaries
export UV_NO_ENV_FILE := 1

dev: binaries
	target/release/pristine check tests benchmarks

install:
	uv sync --locked
	blood pkg fetch

sync-rules:
	python3 tools/sync_rules.py

format: sync-rules
	uv run ruff format tests benchmarks tools
	uv run ruff check --fix tests benchmarks tools

check: format-check lint typecheck test selfcheck

check-all: check
	gitleaks git --redact --no-banner .

format-check:
	python3 tools/sync_rules.py --check
	uv run ruff format --check tests benchmarks tools

lint:
	uv run ruff check tests benchmarks tools
	blood check
	blood lint app/src pkg/*/src

typecheck:
	uv run ty check tests benchmarks tools

binaries:
	mkdir -p target/debug target/release
	blood build --dev pristine.app.main -o target/debug/pristine
	blood build pristine.app.main -o target/release/pristine

test: binaries
	blood test --all-reaching
	uv run python -m pytest -q tests benchmarks/tests

selfcheck: binaries
	target/release/pristine check tests benchmarks --fail-on-warning
	target/release/pristine project .
