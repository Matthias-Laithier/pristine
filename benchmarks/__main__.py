from __future__ import annotations

import argparse
import dataclasses
import json
import math
import os
import sys
from pathlib import Path

from benchmarks.bench import COMPARISONS, MODES, Row, compare_mode


def _safe_path(raw: str, *, executable: bool) -> Path:
    path = Path(raw).expanduser()
    valid = (path.is_file() and os.access(path, os.X_OK)) if executable else path.is_dir()
    if not raw or (path.is_symlink() and not executable) or not valid:
        raise ValueError(f"Unsafe or invalid path: {raw}")
    return path.resolve()


def _safe_name(name: str) -> str:
    if not name or name == "." or "/" in name or "\\" in name or ".." in name:
        raise ValueError(f"Unsafe workload name: {name!r}")
    return name


def _resolve_entry(entry: object, base: Path | None) -> tuple[str, Path]:
    if not isinstance(entry, dict) or not isinstance(entry.get("name"), str):
        raise TypeError("Each workload entry must be an object with string 'name'")
    name, raw = _safe_name(entry["name"]), entry.get("path")
    if raw is not None and (not isinstance(raw, str) or not raw):
        raise ValueError(f"Invalid workload path: {name!r}")
    if base is None and raw is None:
        raise ValueError(f"Workload {name!r} has no 'path'; pass --corpora-dir")
    path = Path(raw or name).expanduser()
    resolved = _safe_path(str(base / path if base else path), executable=False)
    if base and not resolved.is_relative_to(base):
        raise ValueError(f"Workload path escapes corpora dir: {name!r}")
    return name, resolved


def _load_config(config_path: str, corpora_dir: str | None) -> list[tuple[str, Path]]:
    base = _safe_path(corpora_dir, executable=False) if corpora_dir is not None else None
    raw: object = json.loads(Path(config_path).expanduser().read_text(encoding="utf-8"))
    entries = raw.get("workloads") if isinstance(raw, dict) else None
    if isinstance(entries, dict):
        entries = [{"name": k, "path": v} for k, v in entries.items()]
    if isinstance(entries, list):
        return [_resolve_entry(item, base) for item in entries]
    raise ValueError("Config must be a JSON object with 'workloads'")


def load_workloads(cli_items: list[str] | None, config: str | None, corpora_dir: str | None) -> list[tuple[str, Path]]:
    workloads = _load_config(config, corpora_dir) if config is not None else []
    for item in cli_items or ():
        name, sep, raw_path = item.partition("=")
        if not sep:
            raise ValueError(f"Expected name=path for --workload, got {item!r}")
        workloads.append((_safe_name(name), _safe_path(raw_path, executable=False)))
    if not workloads or len({n for n, _ in workloads}) != len(workloads):
        raise ValueError("Provide unique non-empty workloads via --workload or --config")
    return workloads


def _filter_workloads(workloads: list[tuple[str, Path]], selected: list[str] | None) -> list[tuple[str, Path]]:
    if selected is None:
        return workloads
    known = {name for name, _ in workloads}
    unknown = sorted(set(selected) - known)
    if unknown:
        raise ValueError(f"Unknown workload(s): {', '.join(unknown)}")
    return [(n, p) for n, p in workloads if n in set(selected)]


def _render(rows: list[Row]) -> str:
    head = (
        f"{'workload':<14} {'mode':<12} {'before':>8} {'after':>8} {'speed':>6} "
        f"{'rss_b':>7} {'rss_a':>7} {'exit':>4} {'chk/unc':>8} {'finds':>6} {'verify':<9} parity"
    )
    lines = [head, "-" * len(head)]
    for r in rows:
        speed = r.before_s / r.after_s if r.after_s > 0.0 else 0.0
        c, parity = r.counts, "OK" if not r.delta else f"FAIL ({r.delta})"
        lines.append(
            f"{r.workload:<14} {r.mode:<12} {r.before_s:>7.3f}s {r.after_s:>7.3f}s {speed:>5.2f}x "
            f"{r.before_rss_mib:>6.1f}M {r.after_rss_mib:>6.1f}M {r.exit_code:>4} "
            f"{c['checked_files']:>4}/{c['unchecked_files']:<3} {c['findings']:>6} {r.status:<9} {parity}"
        )
    return "\n".join(lines) + "\n"


def _parse_args(argv: list[str] | None) -> argparse.Namespace:
    p = argparse.ArgumentParser(prog="python3 -m benchmarks")
    p.add_argument("--before", required=True)
    p.add_argument("--after", required=True)
    p.add_argument("--workload", action="append")
    p.add_argument("--config")
    p.add_argument("--corpora-dir")
    p.add_argument("--workloads", nargs="+")
    p.add_argument("--modes", nargs="+", choices=MODES + COMPARISONS, default=list(MODES))
    p.add_argument("--repeats", type=int, default=3)
    p.add_argument("--timeout", type=float, default=300.0)
    p.add_argument("--json-out")
    return p.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = _parse_args(argv)
    if args.repeats <= 0 or args.timeout <= 0 or not math.isfinite(args.timeout):
        raise ValueError("--repeats and --timeout must be positive")
    before, after = _safe_path(args.before, executable=True), _safe_path(args.after, executable=True)
    workloads = _filter_workloads(load_workloads(args.workload, args.config, args.corpora_dir), args.workloads)
    rows = [
        compare_mode(n, m, before, after, target, args.repeats, args.timeout)
        for n, target in workloads
        for m in args.modes
    ]
    sys.stdout.write(_render(rows))
    if args.json_out:
        out_path = Path(args.json_out).expanduser()
        if out_path.is_symlink() or out_path.is_dir():
            raise ValueError(f"Unsafe --json-out path: {args.json_out}")
        out = {"before": str(before), "after": str(after), "results": [dataclasses.asdict(r) for r in rows]}
        out_path.write_text(json.dumps(out, indent=2) + "\n", encoding="utf-8")
    return 0 if all(not r.delta for r in rows) else 1


if __name__ == "__main__":
    raise SystemExit(main())
