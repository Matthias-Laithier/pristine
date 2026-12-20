.PHONY: dev install check check-all format format-check lint typecheck test selfcheck binaries
export UV_NO_ENV_FILE := 1
export PYTHONPATH := $(CURDIR)/src

dev:
	cargo run --locked -- check src tests benchmarks

install:
	uv sync --locked

format:
	uv run ruff format src tests benchmarks
	uv run ruff check --fix src tests benchmarks
	cargo fmt
	rustfmt --edition 2024 rust/src/checks/rules/*.rs $(wildcard rust/src/checks/rules/*/mod.rs)

check: format-check lint typecheck test selfcheck

check-all: check
	gitleaks git --redact --no-banner .

format-check:
	uv run ruff format --check src tests benchmarks
	cargo fmt --check
	rustfmt --edition 2024 --check rust/src/checks/rules/*.rs $(wildcard rust/src/checks/rules/*/mod.rs)

lint:
	uv run ruff check src tests benchmarks
	cargo clippy --locked --lib --bins -- -D warnings

typecheck:
	uv run ty check src tests benchmarks

binaries:
	cargo build --locked
	cargo build --locked --release

test: binaries
	uv run python -m pytest -q tests benchmarks/tests
	cargo test --locked --lib -q

selfcheck: binaries
	target/release/pristine check src tests benchmarks rust/src rust/build.rs --fail-on-warning
	target/release/pristine project .
