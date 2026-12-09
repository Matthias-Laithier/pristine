import os
import stat
from collections.abc import Callable
from typing import Protocol, TypeGuard

from pristine.files.paths import PathResolver
from pristine.reports.findings import Finding
from pristine.reports.outcome_lines import decoded_body, decoded_checked, decoded_suppressed
from pristine.reports.outcomes import Checked, FileRead, Outcome, Skipped, Unsupported
from pristine.services.outcome_cache.preload.compact import IFMT_MASK, PredecodedOutcome, compact_findings

CACHEABLE = (Checked, Skipped, Unsupported)


class ReadsDecoder(Protocol):
    def compact(self, ids: object) -> dict[str, FileRead] | None: ...
    def verbose(self, rows: object, *, observed: bool) -> dict[str, FileRead] | None: ...


def _is_json_array(value: object) -> TypeGuard[list[object]]:
    return isinstance(value, list)


def valid_outcome(entry: dict[str, object], path: str, key: str, stored_reads: ReadsDecoder) -> Outcome | None:
    if entry.get("key") != key:
        return None
    try:
        if entry.get("kind") != "checked":
            outcome = decoded_body(entry)
            return outcome if isinstance(outcome, CACHEABLE) else None
        reads = (
            stored_reads.compact(entry["co"])
            if "co" in entry
            else stored_reads.verbose(entry.get("reads", entry.get("observed")), observed="reads" not in entry)
        )
        if reads is None:
            return None
        if "cf" in entry:
            return Checked(compact_findings(path, entry["cf"]), reads, decoded_suppressed(entry.get("suppressed")))
        findings = entry.get("findings")
        checked = decoded_checked(findings, reads, entry.get("suppressed")) if _is_json_array(findings) else None
        return checked if checked is not None and all(finding.path == path for finding in checked.findings) else None
    except (KeyError, ValueError, TypeError):  # fmt: skip
        return None


def fast_stat_matches(
    metadata: os.stat_result,
    entry: dict[str, object],
    location: str,
    cutoff_ns: int,
    dirs_get: Callable[[str], str | None],
    resolver: PathResolver,
) -> bool:
    if (metadata.st_mode & IFMT_MASK) == stat.S_IFLNK:
        return False
    mtime, ctime = metadata.st_mtime_ns, metadata.st_ctime_ns
    if mtime >= cutoff_ns or ctime >= cutoff_ns:
        return False
    stored_key, stored_sig, stored_res = entry.get("key"), entry.get("sig"), entry.get("res")
    if type(stored_key) is not str or type(stored_res) is not str or type(stored_sig) is not tuple:
        return False
    if (metadata.st_dev, metadata.st_ino, metadata.st_size, mtime, ctime) != stored_sig:
        return False
    if location == stored_res:
        directory = location.rpartition("/")[0]
        if directory and dirs_get(directory) == directory:
            return True
    return resolver.resolve(location, symlink=False) == stored_res


def _decode_fast_checked(
    entry: dict[str, object], path: str, stored_reads: ReadsDecoder, pre_cf: dict[str, list[Finding]]
) -> Outcome | None:
    co = entry["co"]
    try:
        reads = {} if type(co) is list and not co else stored_reads.compact(co)
        if reads is None:
            return None
        findings = pre_cf.get(path)
        if findings is None:
            findings = compact_findings(path, entry["cf"])
        sup_raw = entry.get("suppressed")
        return Checked(findings, reads, 0 if sup_raw is None else decoded_suppressed(sup_raw))
    except (KeyError, ValueError, TypeError):  # fmt: skip
        return None


def fast_decode_outcome(
    entry: dict[str, object], path: str, stored_reads: ReadsDecoder, pre_cf: dict[str, list[Finding]]
) -> Outcome | None:
    kind = entry.get("kind")
    if kind == "checked" and "co" in entry and "cf" in entry:
        return _decode_fast_checked(entry, path, stored_reads, pre_cf)
    if kind == "skipped" and type(reason := entry.get("reason")) is str:
        return Skipped(reason)
    if kind == "unsupported" and type(reason := entry.get("reason")) is str:
        return Unsupported(reason)
    key = entry.get("key")
    return valid_outcome(entry, path, key, stored_reads) if type(key) is str else None


def scan_predecoded(
    paths: list[str],
    cutoff_ns: int,
    pre_outcomes: dict[str, PredecodedOutcome],
    discovered: dict[str, os.stat_result],
    resolver: PathResolver,
    reused: list[str],
    fallback: Callable[[str], None],
) -> dict[str, Outcome]:
    hits: dict[str, Outcome] = {}
    pre_get, disc_get, reused_add = pre_outcomes.get, discovered.get, reused.append
    dirs_get, ifmt, iflnk = resolver.directories.get, IFMT_MASK, stat.S_IFLNK
    for path in paths:
        if (pre := pre_get(path)) is None or (meta := disc_get(pre[0])) is None or (meta.st_mode & ifmt) == iflnk:
            fallback(path)
            continue
        loc, directory, sig, res, outcome = pre
        mt, ct = meta.st_mtime_ns, meta.st_ctime_ns
        if mt >= cutoff_ns or ct >= cutoff_ns or (meta.st_dev, meta.st_ino, meta.st_size, mt, ct) != sig:
            fallback(path)
            continue
        if (loc == res and directory != "" and dirs_get(directory) == directory) or resolver.resolve(
            loc, symlink=False
        ) == res:
            hits[path] = outcome
            reused_add(path)
            continue
        fallback(path)
    return hits
