import argparse
import os
import sys
from contextlib import suppress
from pathlib import Path
lazy import json
lazy import tempfile

from pristine.cli.architecture.graph import EXIT_CLEAN, EXIT_USAGE
lazy from pristine.cli.architecture.contract_inference import InferredContract, infer_contract

CONTRACT_FILENAME = "pristine.toml"


def _format_toml_list(items: tuple[str, ...]) -> str:
    return "[" + ", ".join(json.dumps(item) for item in items) + "]"


def render_contract_toml(inferred: InferredContract) -> str:
    entries = (
        ("exclude", inferred.exclude),
        ("service_dirs", inferred.service_dirs),
        ("layers", inferred.layers),
        ("isolated", inferred.isolated),
    )
    lines = [f"{key} = {_format_toml_list(values)}" for key, values in entries if values]
    if not lines:
        lines = [f"{key} = []" for key, _ in entries]
    return "\n".join(lines) + "\n"


def _create_exclusive(destination: Path, rendered: str) -> str | None:
    try:
        with destination.open("x", encoding="utf-8") as handle:
            handle.write(rendered)
    except FileExistsError:
        return f"{destination} already exists; pass --force to overwrite"
    except OSError as error:
        return f"could not write {destination}: {error.strerror or error}"
    return None


def _replace_contract(destination: Path, rendered: str) -> None:
    with tempfile.NamedTemporaryFile(
        mode="w", encoding="utf-8", dir=destination.parent, prefix=".pristine-init-", delete=False
    ) as handle:
        temp_path = Path(handle.name)
        handle.write(rendered)
    try:
        os.replace(temp_path, destination)
    except OSError:
        with suppress(OSError):
            temp_path.unlink()
        raise


def _write_contract(destination: Path, rendered: str, *, force: bool) -> str | None:
    if not force:
        return _create_exclusive(destination, rendered)
    if destination.is_symlink():
        return f"refusing to overwrite symlink: {destination}"
    try:
        _replace_contract(destination, rendered)
    except OSError as error:
        return f"could not write {destination}: {error.strerror or error}"
    return None


def run_init(arguments: argparse.Namespace) -> int:
    raw_path = getattr(arguments, "path", Path("."))
    target = raw_path if isinstance(raw_path, Path) else Path(str(raw_path))
    write = bool(getattr(arguments, "write", False))
    force = bool(getattr(arguments, "force", False))
    if not target.is_dir():
        sys.stderr.write(f"pristine: not a directory: {target}\n")
        return EXIT_USAGE
    rendered = render_contract_toml(infer_contract(target))
    if not write:
        sys.stdout.write(rendered)
        return EXIT_CLEAN
    destination = target / CONTRACT_FILENAME
    error = _write_contract(destination, rendered, force=force)
    if error is not None:
        sys.stderr.write(f"pristine: {error}\n")
        return EXIT_USAGE
    sys.stdout.write(f"wrote {destination}\n")
    return EXIT_CLEAN
