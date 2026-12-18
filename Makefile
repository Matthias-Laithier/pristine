.PHONY: dev install check check-all format format-check lint typecheck test selfcheck binaries
export UV_NO_ENV_FILE := 1
export PYTHONPATH := $(CURDIR)/src

dev:
	cargo run --locked -- check src tests

install:
	uv sync --locked

format:
	uv run ruff format src tests
	uv run ruff check --fix src tests
	cargo fmt

check: format-check lint typecheck test selfcheck

check-all: check
	gitleaks git --redact --no-banner .

format-check:
	uv run ruff format --check src tests
	cargo fmt --check

lint:
	uv run ruff check src tests
	cargo clippy --locked --lib --bins -- -D warnings

typecheck:
	uv run ty check src tests

binaries:
	cargo build --locked
	cargo build --locked --release

test: binaries
	uv run pytest -q
	cargo test --locked --lib -q

selfcheck: binaries
	target/release/pristine check src tests rust/src --fail-on-warning
	target/release/pristine project .
