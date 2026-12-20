.PHONY: dev install check check-all format format-check lint typecheck test selfcheck binaries
export UV_NO_ENV_FILE := 1

dev:
	cargo run --locked -- check src build.rs tests benchmarks

install:
	uv sync --locked

format:
	uv run ruff format tests benchmarks
	uv run ruff check --fix tests benchmarks
	cargo fmt
	rustfmt --edition 2024 src/checks/rules/*.rs $(wildcard src/checks/rules/*/mod.rs)

check: format-check lint typecheck test selfcheck

check-all: check
	gitleaks git --redact --no-banner .

format-check:
	uv run ruff format --check tests benchmarks
	cargo fmt --check
	rustfmt --edition 2024 --check src/checks/rules/*.rs $(wildcard src/checks/rules/*/mod.rs)

lint:
	uv run ruff check tests benchmarks
	cargo clippy --locked --lib --bins -- -D warnings

typecheck:
	uv run ty check tests benchmarks

binaries:
	cargo build --locked
	cargo build --locked --release

test: binaries
	cargo test --locked --lib -q
	uv run python -m pytest -q tests benchmarks/tests

selfcheck: binaries
	target/release/pristine check src build.rs tests benchmarks --fail-on-warning
	target/release/pristine project .
