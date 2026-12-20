from __future__ import annotations

import dataclasses
import shutil
import statistics
import tempfile
from collections.abc import Callable
from pathlib import Path

from benchmarks.process import (
    CacheSnapshot,
    ParsedReport,
    Sample,
    cache_snapshot,
    diff_reports,
    parse_consistent,
    parse_report,
    run_once,
    select_checked_source,
)

MODES = ("no-cache", "cold", "warm", "incremental", "only-str1", "jobs-1", "jobs-2", "jobs-4")
COMPARISONS = ("threads", "threads-str1", "selected-str1")
STATIC_FLAGS: dict[str, tuple[str, ...]] = {
    "no-cache": ("--no-cache",),
    "cold": (),
    "only-str1": ("--only", "STR-1", "--no-cache"),
    "jobs-1": ("--no-cache", "--jobs", "1"),
    "jobs-2": ("--no-cache", "--jobs", "2"),
    "jobs-4": ("--no-cache", "--jobs", "4"),
    "threads": ("--no-cache",),
    "threads-str1": ("--no-cache", "--only", "STR-1"),
    "selected-str1": ("--only", "STR-1"),
}


@dataclasses.dataclass(frozen=True)
class Row:
    workload: str
    mode: str
    before_s: float
    after_s: float
    before_rss_mib: float
    after_rss_mib: float
    exit_code: int
    status: str
    counts: dict[str, int]
    delta: str


def _interleaved_pair(b_fn: Callable[[], Sample], a_fn: Callable[[], Sample], index: int) -> tuple[Sample, Sample]:
    if index % 2 == 0:
        return b_fn(), a_fn()
    a_sample = a_fn()
    return b_fn(), a_sample


def _run_interleaved(
    b_fn: Callable[[], Sample], a_fn: Callable[[], Sample], repeats: int
) -> tuple[list[Sample], list[Sample]]:
    pairs = [_interleaved_pair(b_fn, a_fn, idx) for idx in range(repeats)]
    return [p[0] for p in pairs], [p[1] for p in pairs]


def _run_isolated(binary: Path, flags: tuple[str, ...], target: Path, timeout_s: float) -> Sample:
    with tempfile.TemporaryDirectory(prefix="pbench-") as cache:
        sample = run_once(binary, flags, target, Path(cache), timeout_s)
        if not flags and not cache_snapshot(Path(cache)):
            raise ValueError("Cold scan produced no cache file")
        return sample


def _verify_cold_pair(
    b_sample: Sample, a_sample: Sample, b_cache: Path, a_cache: Path, label: str
) -> tuple[ParsedReport, ParsedReport, CacheSnapshot, CacheSnapshot]:
    b_rep = parse_report(b_sample, f"{label}/before-warmup")
    a_rep = parse_report(a_sample, f"{label}/after-warmup")
    b_snap, a_snap = cache_snapshot(b_cache), cache_snapshot(a_cache)
    if not b_snap or not a_snap:
        raise ValueError(f"{label} warmup produced no cache file")
    return b_rep, a_rep, b_snap, a_snap


def _measure_static(
    before: Path, after: Path, mode: str, target: Path, repeats: int, timeout_s: float, label: str
) -> tuple[list[Sample], list[Sample], str]:
    flags = STATIC_FLAGS[mode]
    after_flags = (*flags, "--in-process") if mode in {"threads", "threads-str1"} else flags
    parse_report(_run_isolated(before, flags, target, timeout_s), f"{label}/before-warmup")
    parse_report(_run_isolated(after, after_flags, target, timeout_s), f"{label}/after-warmup")
    b_list, a_list = _run_interleaved(
        lambda: _run_isolated(before, flags, target, timeout_s),
        lambda: _run_isolated(after, after_flags, target, timeout_s),
        repeats,
    )
    return b_list, a_list, ""


def _measure_warm(
    before: Path, after: Path, target: Path, repeats: int, timeout_s: float, label: str
) -> tuple[list[Sample], list[Sample], str]:
    with (
        tempfile.TemporaryDirectory(prefix="pbench-b-") as b_tmp,
        tempfile.TemporaryDirectory(prefix="pbench-a-") as a_tmp,
    ):
        b_cache, a_cache = Path(b_tmp), Path(a_tmp)
        b_cold = run_once(before, (), target, b_cache, timeout_s)
        a_cold = run_once(after, (), target, a_cache, timeout_s)
        b_rep, a_rep, b_pre, a_pre = _verify_cold_pair(b_cold, a_cold, b_cache, a_cache, label)
        b_list, a_list = _run_interleaved(
            lambda: run_once(before, (), target, b_cache, timeout_s),
            lambda: run_once(after, (), target, a_cache, timeout_s),
            repeats,
        )
        parse_consistent([b_cold, *b_list], f"{label}/before")
        parse_consistent([a_cold, *a_list], f"{label}/after")
        if cache_snapshot(b_cache) != b_pre or cache_snapshot(a_cache) != a_pre:
            raise ValueError(f"{label} warm scan rewrote cache store")
        return b_list, a_list, diff_reports(b_rep, a_rep)


def _run_incremental_repeat(
    before: Path, after: Path, snap: Path, edit_file: Path, original: bytes, idx: int, timeout_s: float, label: str
) -> tuple[Sample, Sample, str]:
    with (
        tempfile.TemporaryDirectory(prefix="pbench-b-") as b_tmp,
        tempfile.TemporaryDirectory(prefix="pbench-a-") as a_tmp,
    ):
        b_cache, a_cache = Path(b_tmp), Path(a_tmp)
        edit_file.write_bytes(original)
        b_rep, a_rep, b_pre, a_pre = _verify_cold_pair(
            run_once(before, (), snap, b_cache, timeout_s),
            run_once(after, (), snap, a_cache, timeout_s),
            b_cache,
            a_cache,
            label,
        )
        edit_file.write_bytes(original + b"\n")
        b_s, a_s = _interleaved_pair(
            lambda: run_once(before, (), snap, b_cache, timeout_s),
            lambda: run_once(after, (), snap, a_cache, timeout_s),
            idx,
        )
        if cache_snapshot(b_cache) == b_pre or cache_snapshot(a_cache) == a_pre:
            raise ValueError(f"{label} incremental edit did not rewrite cache digest")
        return b_s, a_s, diff_reports(b_rep, a_rep)


def _measure_incremental(
    before: Path, after: Path, target: Path, repeats: int, timeout_s: float, label: str
) -> tuple[list[Sample], list[Sample], str]:
    with tempfile.TemporaryDirectory(prefix="pbench-snap-") as snap_root:
        snap = (Path(snap_root) / "snapshot").resolve()
        shutil.copytree(target, snap, symlinks=True)
        with tempfile.TemporaryDirectory(prefix="pbench-init-") as init_cache:
            init_rep = parse_report(run_once(before, (), snap, Path(init_cache), timeout_s), f"{label}/init")
        edit_file = select_checked_source(before, snap, init_rep[1], timeout_s)
        edit_file.chmod(edit_file.stat().st_mode | 0o200)
        original = edit_file.read_bytes()
        runs = [
            _run_incremental_repeat(before, after, snap, edit_file, original, i, timeout_s, label)
            for i in range(repeats)
        ]
        warm_delta = next((r[2] for r in runs if r[2]), "")
        return [r[0] for r in runs], [r[1] for r in runs], warm_delta


def compare_mode(name: str, mode: str, before: Path, after: Path, target: Path, repeats: int, timeout_s: float) -> Row:
    label = f"{name}/{mode}"
    if mode in STATIC_FLAGS:
        b_samples, a_samples, extra = _measure_static(before, after, mode, target, repeats, timeout_s, label)
    elif mode == "warm":
        b_samples, a_samples, extra = _measure_warm(before, after, target, repeats, timeout_s, label)
    elif mode == "incremental":
        b_samples, a_samples, extra = _measure_incremental(before, after, target, repeats, timeout_s, label)
    else:
        raise ValueError(f"Unknown mode: {mode}")
    b_data = parse_consistent(b_samples, f"{label}/before")
    a_data = parse_consistent(a_samples, f"{label}/after")
    delta = diff_reports(b_data, a_data) or (f"warmup: {extra}" if extra else "")
    b_med, a_med = statistics.median(s[0] for s in b_samples), statistics.median(s[0] for s in a_samples)
    b_rss, a_rss = statistics.median(s[1] for s in b_samples), statistics.median(s[1] for s in a_samples)
    return Row(name, mode, b_med, a_med, b_rss, a_rss, b_data[0], b_data[2], b_data[3], delta)
