.PHONY: dev install check check-all format format-check lint typecheck test selfcheck

dev:
	uv run pristine check src tests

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

test:
	uv run pytest -q
	cargo test --locked --lib -q

selfcheck:
	uv run pristine check src tests
