from __future__ import annotations

import json
import os
import stat
import sys
import tempfile
import unittest
from pathlib import Path

from benchmarks.__main__ import load_workloads, main
from benchmarks.bench import compare_mode
from benchmarks.process import INCOMPLETE, run_once

EXPECTED_CHECKED = 1


def _report_json(
    checked: int = 1,
    *,
    warnings: int = 0,
    failures: int = 0,
    status: str = "complete",
    finding_path: str | None = None,
) -> str:
    summary = {
        "checked_files": checked,
        "unchecked_files": 0,
        "unsupported_files": 0,
        "skipped_files": 0,
        "verification_failures": failures,
        "missing_paths": 0,
        "errors": 0,
        "warnings": warnings,
    }
    findings = [{"path": finding_path, "check": "STR-1"}] if finding_path is not None else []
    return json.dumps({"findings": findings, "verification_status": status, "summary": summary})


def _cache_script(cache_mode: str) -> list[str]:
    return [
        "t = pathlib.Path(sys.argv[-1])",
        "src = [t] if t.is_file() else sorted(p for p in t.rglob('*.py') if p.is_file())",
        "d = hashlib.sha256(b''.join(p.read_bytes() for p in src)).hexdigest()",
        f"m, cf = {cache_mode!r}, pathlib.Path(cache) / 'outcomes.bin'",
        "if '--no-cache' not in sys.argv and m != 'none':",
        "    cf.write_text(d if m == 'digest' else ('fixed' if m == 'static' else str(time.time_ns())))",
    ]


def _fake_bin(
    path: Path,
    *,
    tag: str = "x",
    log_path: Path | None = None,
    exit_code: int = 0,
    cache_mode: str = "digest",
    expected_flags: tuple[str, ...] | None = None,
    report_json: str | None = None,
    sleep_s: float = 0.0,
) -> None:
    out = _report_json() if report_json is None else report_json
    log_line = f"pathlib.Path({str(log_path)!r}).open('a').write({tag!r} + '\\n')" if log_path is not None else "pass"
    body = [
        f"#!{sys.executable}",
        "import hashlib, os, pathlib, sys, time",
        f"if {sleep_s} > 0: time.sleep({sleep_s})",
        "cache = os.environ.get('PRISTINE_CACHE_DIR', '')",
        "if not cache: sys.exit(2)",
        f"flags = {expected_flags!r}",
        "if flags is not None and (tuple(sys.argv[3:-1]) != flags or any(pathlib.Path(cache).iterdir())): sys.exit(2)",
        log_line,
        *_cache_script(cache_mode),
        f"sys.stdout.write({out!r}); sys.exit({exit_code})",
    ]
    path.write_text("\n".join(body) + "\n", encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)


class BenchTests(unittest.TestCase):
    def test_thread_and_selected_comparisons_start_with_empty_caches(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            before, after, source = root / "before", root / "after", root / "a.py"
            source.write_text("x = 1\n", encoding="utf-8")
            for mode, flags, extra in (
                ("threads", ("--no-cache",), ("--in-process",)),
                ("threads-str1", ("--no-cache", "--only", "STR-1"), ("--in-process",)),
                ("selected-str1", ("--only", "STR-1"), ()),
            ):
                _fake_bin(before, expected_flags=flags)
                _fake_bin(after, expected_flags=flags + extra)
                self.assertEqual(compare_mode("py", mode, before, after, source, 2, 30.0).delta, "")

    def test_interleaved_incremental_and_readonly_input(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            snap, log = root / "py", root / "order.log"
            (snap / "vendor").mkdir(parents=True)
            (snap / "vendor" / "a.py").write_text("v = 0\n", encoding="utf-8")
            src = snap / "b.py"
            src.write_text("x = 1\n", encoding="utf-8")
            mtime_before = src.stat().st_mtime_ns
            before, after = root / "before", root / "after"
            rep = _report_json(finding_path="b.py")
            _fake_bin(before, tag="b", log_path=log, report_json=rep)
            _fake_bin(after, tag="a", log_path=log, report_json=rep)
            row = compare_mode("py", "incremental", before, after, snap, 2, 30.0)
            self.assertEqual(row.delta, "")
            self.assertEqual(row.counts["checked_files"], EXPECTED_CHECKED)
            self.assertEqual(src.read_text(encoding="utf-8"), "x = 1\n")
            self.assertEqual(src.stat().st_mtime_ns, mtime_before)
            self.assertEqual(log.read_text(encoding="utf-8").splitlines()[1:], ["b", "a", "b", "a", "b", "a", "a", "b"])

    def test_incomplete_parity_and_cache_checks(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root, snap = Path(tmp), Path(tmp) / "py"
            snap.mkdir()
            (snap / "a.py").write_text("x = 1\n", encoding="utf-8")
            ok, warn, inc = root / "ok", root / "warn", root / "inc"
            stale, rewrite = root / "stale", root / "rewrite"
            _fake_bin(ok)
            _fake_bin(warn, report_json=_report_json(warnings=1))
            _fake_bin(inc, exit_code=INCOMPLETE, report_json=_report_json(failures=1, status="incomplete"))
            _fake_bin(stale, cache_mode="static")
            _fake_bin(rewrite, cache_mode="rewrite")
            inc_row = compare_mode("py", "cold", inc, inc, snap, 1, 30.0)
            self.assertEqual((inc_row.exit_code, inc_row.status, inc_row.delta), (INCOMPLETE, "incomplete", ""))
            self.assertNotEqual(compare_mode("py", "warm", ok, warn, snap, 1, 30.0).delta, "")
            self.assertNotEqual(compare_mode("py", "incremental", ok, warn, snap, 1, 30.0).delta, "")
            self.assertRaises(ValueError, compare_mode, "py", "warm", ok, rewrite, snap, 1, 30.0)
            self.assertRaises(ValueError, compare_mode, "py", "incremental", ok, stale, snap, 1, 30.0)

    def test_rejections_timeout_and_unsafe_paths(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root, snap = Path(tmp), Path(tmp) / "py"
            snap.mkdir()
            (snap / "a.py").write_text("x = 1\n", encoding="utf-8")
            ok, bad_inc, slow = root / "ok", root / "bad_inc", root / "slow"
            _fake_bin(ok)
            _fake_bin(bad_inc, exit_code=0, report_json=_report_json(failures=1, status="complete"))
            _fake_bin(slow, sleep_s=5.0)
            self.assertRaises(ValueError, compare_mode, "py", "no-cache", ok, bad_inc, snap, 1, 30.0)
            self.assertRaises(TimeoutError, run_once, slow, ("--no-cache",), snap, root, 0.1)
            self.assertRaises(ValueError, load_workloads, [f".={snap}"], None, None)
            out_link = root / "out.json"
            os.symlink(root / "target.json", out_link)
            cli_args = ["--before", str(ok), "--after", str(ok), "--workload", f"py={snap}", "--modes", "cold"]
            self.assertRaises(ValueError, main, [*cli_args, "--repeats", "1", "--json-out", str(out_link)])
