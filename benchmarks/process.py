from __future__ import annotations

import contextlib
import hashlib
import json
import os
import signal
import sys
import tempfile
import time
from pathlib import Path

SUMMARY_KEYS = (
    "checked_files",
    "unchecked_files",
    "unsupported_files",
    "skipped_files",
    "verification_failures",
    "missing_paths",
    "errors",
    "warnings",
)
INCOMPLETE = 3
VALID_EXIT_CODES = frozenset({0, 1, INCOMPLETE})
VALID_STATUSES = frozenset({"complete", "incomplete"})
SOURCE_EXTENSIONS = frozenset({".py", ".js", ".jsx", ".ts", ".tsx", ".mjs", ".cjs", ".rs"})
SKIP_DIRS = frozenset(
    {"node_modules", "vendor", "vendored", "third_party", "dist", "build", "target", "__pycache__", "generated"}
)
MIB_DIVISOR = 1048576.0 if sys.platform == "darwin" else 1024.0
POLL_INTERVAL_S = 0.001

type Sample = tuple[float, float, int, str]
type ParsedReport = tuple[int, dict[str, object], str, dict[str, int]]
type CacheSnapshot = dict[str, bytes]


def _kill_and_reap(pid: int) -> None:
    with contextlib.suppress(ProcessLookupError):
        os.killpg(pid, signal.SIGKILL)
    with contextlib.suppress(ChildProcessError):
        os.wait4(pid, 0)


def _poll_process(pid: int, deadline: float, timeout_s: float) -> tuple[int, int]:
    while True:
        wpid, status, rusage = os.wait4(pid, os.WNOHANG)
        if wpid == pid:
            return status, int(rusage.ru_maxrss)
        if time.monotonic() >= deadline:
            _kill_and_reap(pid)
            raise TimeoutError(f"Process group {pid} timed out after {timeout_s}s")
        time.sleep(POLL_INTERVAL_S)


def _wait_process_group(pid: int, timeout_s: float) -> tuple[int, int]:
    try:
        return _poll_process(pid, time.monotonic() + timeout_s, timeout_s)
    except KeyboardInterrupt:
        _kill_and_reap(pid)
        raise


def run_once(binary: Path, flags: tuple[str, ...], target: Path, cache_dir: Path, timeout_s: float) -> Sample:
    env = {**os.environ, "PRISTINE_CACHE_DIR": str(cache_dir)}
    argv = [str(binary), "check", "--json", *flags, str(target)]
    with tempfile.TemporaryFile() as out_f, tempfile.TemporaryFile() as err_f:
        actions = [(os.POSIX_SPAWN_DUP2, out_f.fileno(), 1), (os.POSIX_SPAWN_DUP2, err_f.fileno(), 2)]
        start = time.perf_counter()
        pid = os.posix_spawn(str(binary), argv, env, file_actions=actions, setsid=True)
        status, max_rss = _wait_process_group(pid, timeout_s)
        elapsed_s = time.perf_counter() - start
        out_f.seek(0)
        stdout = out_f.read().decode("utf-8", errors="replace")
        return elapsed_s, max_rss / MIB_DIVISOR, os.waitstatus_to_exitcode(status), stdout


def _validate_status(exit_code: int, status: str, counts: dict[str, int], label: str) -> None:
    if status not in VALID_STATUSES:
        raise ValueError(f"{label} invalid verification_status: {status!r}")
    if (exit_code == INCOMPLETE) != (status == "incomplete"):
        raise ValueError(f"{label} inconsistent verification status and exit code")
    if counts["verification_failures"] > 0 and status != "incomplete":
        raise ValueError(f"{label} has verification_failures with status {status!r}")
    if counts["checked_files"] <= 0:
        raise ValueError(f"{label} checked zero files")


def parse_report(sample: Sample, label: str) -> ParsedReport:
    exit_code, raw = sample[2], sample[3]
    if exit_code not in VALID_EXIT_CODES:
        raise ValueError(f"{label} exited with unexpected code {exit_code}")
    try:
        parsed: object = json.loads(raw)
    except json.JSONDecodeError as exc:
        raise ValueError(f"{label} emitted invalid JSON") from exc
    if not isinstance(parsed, dict):
        raise TypeError(f"{label} JSON root must be an object")
    obj: dict[str, object] = {str(k): v for k, v in parsed.items()}
    summary, findings, status = obj.get("summary"), obj.get("findings"), obj.get("verification_status")
    if not isinstance(summary, dict) or not isinstance(findings, list) or not isinstance(status, str):
        raise TypeError(f"{label} JSON missing summary, findings, or verification_status")
    counts = {key: int(summary[key]) for key in SUMMARY_KEYS}
    counts["findings"] = len(findings)
    _validate_status(exit_code, status, counts, label)
    return exit_code, obj, str(status), counts


def parse_consistent(samples: list[Sample], label: str) -> ParsedReport:
    first = parse_report(samples[0], label)
    for idx, sample in enumerate(samples[1:], start=2):
        current = parse_report(sample, f"{label}#{idx}")
        if current[0] != first[0] or current[1] != first[1]:
            raise ValueError(f"{label} repeat {idx} differed from repeat 1")
    return first


def diff_reports(b_data: ParsedReport, a_data: ParsedReport) -> str:
    deltas: list[str] = []
    if b_data[0] != a_data[0]:
        deltas.append(f"exit {b_data[0]}!={a_data[0]}")
    if (b_data[2], b_data[3]) != (a_data[2], a_data[3]):
        deltas.append(f"verify {(b_data[2], b_data[3])}!={(a_data[2], a_data[3])}")
    if b_data[1] != a_data[1]:
        keys = sorted(k for k in set(b_data[1]) | set(a_data[1]) if b_data[1].get(k) != a_data[1].get(k))
        deltas.append(f"json({','.join(keys)})")
    return "; ".join(deltas)


def cache_snapshot(cache_dir: Path) -> CacheSnapshot:
    snap: CacheSnapshot = {}
    for path in sorted(cache_dir.rglob("*")):
        if path.is_symlink() or not path.is_file() or path.name.startswith("."):
            continue
        data = path.read_bytes()
        if data:
            snap[str(path.relative_to(cache_dir))] = hashlib.sha256(data).digest()
    return snap


def _is_eligible_source(path: Path, root: Path) -> bool:
    rel = path.relative_to(root)
    if any(part.startswith(".") or part.lower() in SKIP_DIRS for part in rel.parts[:-1]):
        return False
    if path.name.startswith(".") or path.name.endswith(".d.ts"):
        return False
    return not path.is_symlink() and path.is_file() and path.suffix.lower() in SOURCE_EXTENSIONS


def _resolve_finding_path(item: object, root: Path) -> Path | None:
    raw = item.get("path") if isinstance(item, dict) else None
    if not isinstance(raw, str):
        return None
    candidate = Path(raw) if Path(raw).is_absolute() else (root / raw)
    if candidate.is_symlink() or not candidate.is_file():
        return None
    resolved = candidate.resolve()
    if resolved.is_relative_to(root) and _is_eligible_source(resolved, root):
        return resolved
    return None


def _probe_file(binary: Path, path: Path, timeout_s: float) -> bool:
    with tempfile.TemporaryDirectory(prefix="pbench-probe-") as cache:
        try:
            parse_report(run_once(binary, ("--no-cache",), path, Path(cache), timeout_s), "probe")
        except TypeError, ValueError:
            return False
        return True


def _first_finding_path(findings: object, root: Path) -> Path | None:
    if not isinstance(findings, list):
        return None
    for item in findings:
        found = _resolve_finding_path(item, root)
        if found is not None:
            return found
    return None


def select_checked_source(binary: Path, root: Path, report_obj: dict[str, object], timeout_s: float) -> Path:
    found = _first_finding_path(report_obj.get("findings"), root)
    if found is not None:
        return found
    for path in sorted(root.rglob("*")):
        if _is_eligible_source(path, root) and _probe_file(binary, path, timeout_s):
            return path
    raise ValueError(f"No checked non-hidden source file found in {root}")
