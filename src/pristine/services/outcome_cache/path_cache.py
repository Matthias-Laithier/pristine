import hmac
import json
import os
from collections.abc import Callable, Sequence
from contextlib import suppress
from pathlib import Path

from pristine.checks.definitions import PathCheck
from pristine.files.path_probes import PathProbes, probe_stamp
from pristine.files.snapshot import RepoSnapshot, repo_snapshot
from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.services.git import cache_ls_files
from pristine.services.outcome_cache.files import STORE_LIMIT_IN_BYTES, read_limited_with_mtime, write_atomically
from pristine.services.outcome_cache.inputs import digest_of
from pristine.services.outcome_cache.opening import CacheSession
from pristine.services.outcome_cache.store import RACY_WINDOW_NS, SEAL_SEPARATOR

LIVE_PATH_CHECK_IDS = frozenset({"SAFE-12"})
PURE_PATH_CHECK_IDS = frozenset(
    {"STR-7", "STR-9", "STR-10", "STR-12", "STR-15", "STR-19", "TEST-2", "TEST-9"}
    | {"DEP-3", "DEP-6", "DEP-7", "DEP-8", "DEP-9", "DEP-10", "DEP-12", "DEP-13", "DEP-14", "DEP-15"}
)
STORE_NAME = "path-results-v1"
ENTRY_LIMIT = 8
FINDING_FIELDS = 6
ENTRY_FIELDS = 4
PROBE_FIELDS = 3
SEAL_LENGTH = 64
STABLE_VERIFICATION_MESSAGES = frozenset({"clone extraction could not parse JS/TS without syntax recovery"})


def _seal(secret: bytes, payload: bytes) -> bytes:
    return hmac.digest(secret, payload, "sha256").hex().encode()


def _load(location: Path, secret: bytes) -> tuple[dict[str, object], int]:
    data, modified = read_limited_with_mtime(location)
    if data is None:
        return {}, 0
    seal, separator, payload = data.partition(SEAL_SEPARATOR)
    if not separator or not hmac.compare_digest(seal, _seal(secret, payload)):
        return {}, 0
    try:
        document: object = json.loads(payload)
    except ValueError, RecursionError:
        return {}, 0
    if isinstance(document, dict) and len(document) <= ENTRY_LIMIT:
        return dict[str, object](document), modified - RACY_WINDOW_NS
    return {}, 0


def _decoded_finding(row: object, check_ids: tuple[str, ...]) -> Finding:
    if not isinstance(row, list) or len(row) != FINDING_FIELDS:
        raise ValueError("invalid path finding")
    path, line, check_id, severity, message, kind = row
    if type(path) is not str or type(line) is not int or type(check_id) is not str or type(message) is not str:
        raise ValueError("invalid path finding fields")
    if check_id not in check_ids or type(severity) is not str or type(kind) is not str:
        raise ValueError("invalid path finding fields")
    return Finding(path, line, check_id, Severity(severity), message, FindingKind(kind))


def _matches(probe: object, cutoff: int) -> bool:
    if not isinstance(probe, list) or len(probe) != PROBE_FIELDS:
        return False
    path, listing, expected = probe
    if not isinstance(path, str) or not isinstance(listing, bool) or not isinstance(expected, str):
        return False
    stamp, latest = probe_stamp(path, listing=listing)
    return latest < cutoff and expected == stamp


def _repository_key(entry: object) -> str | None:
    if not isinstance(entry, list) or len(entry) != ENTRY_FIELDS or not isinstance(entry[0], str):
        return None
    return entry[0]


def _hit(entry: object, cutoff: int, check_ids: tuple[str, ...], snapshot: RepoSnapshot) -> list[Finding] | None:
    if not isinstance(entry, list) or len(entry) != ENTRY_FIELDS:
        return None
    _, recorded, probes, findings = entry
    if type(recorded) is not int or not isinstance(probes, list) or not isinstance(findings, list):
        return None
    cutoff = min(cutoff, recorded - RACY_WINDOW_NS)
    if snapshot.latest_ns >= cutoff:
        return None
    try:
        matched = all(_matches(probe, cutoff) for probe in probes)
        return [_decoded_finding(row, check_ids) for row in findings] if matched else None
    except OSError, ValueError, TypeError:
        return None


def _record(finding: Finding) -> tuple[object, ...]:
    return finding.path, finding.line, finding.check_id, finding.severity, finding.message, finding.kind


def _save(location: Path, secret: bytes, key: str, entry: object) -> None:
    entries, _ = _load(location, secret)
    entries.pop(key, None)
    entries[key] = entry
    payload = json.dumps(dict(list(entries.items())[-ENTRY_LIMIT:]), separators=(",", ":")).encode()
    if len(payload) <= STORE_LIMIT_IN_BYTES - SEAL_LENGTH - len(SEAL_SEPARATOR):
        with suppress(OSError):
            write_atomically(location, _seal(secret, payload) + SEAL_SEPARATOR + payload)


def _run_and_record[T](
    runner: Callable[[Sequence[PathCheck]], tuple[T, list[Finding]]],
    checks: Sequence[PathCheck],
    files: list[str],
    cwd: str,
    check_ids: tuple[str, ...],
    snapshot: RepoSnapshot,
    probes: PathProbes,
    location: Path,
    secret: bytes,
) -> tuple[T, list[Finding]]:
    wrapped = [PathCheck(c.check_id, c.title, c.summary, _recorded_check(probes, c)) for c in checks]
    with probes.recording() as recording:
        result, findings = runner(wrapped if recording else checks)
    if not recording or any(map(_unstable_finding, findings)) or (stamps := probes.stamps()) is None:
        return result, findings
    with cache_ls_files():
        final = repo_snapshot(cwd, files, check_ids, fresh=True)
    if final is not None and final.key == snapshot.key:
        pure = [_record(finding) for finding in findings if finding.check_id in check_ids]
        _save(location, secret, snapshot.key, (snapshot.repository_key, snapshot.started_ns, stamps, pure))
    return result, findings


def _unstable_finding(finding: Finding) -> bool:
    if finding.kind is not FindingKind.VERIFICATION:
        return False
    return finding.check_id != "STR-10" or finding.message not in STABLE_VERIFICATION_MESSAGES


def _recorded_check(probes: PathProbes, check: PathCheck) -> Callable[[list[str]], list[Finding]]:
    observe = check.check_id not in LIVE_PATH_CHECK_IDS
    return lambda files: probes.run(check.run, files, observe=observe)


def run_cached_path_checks[T](
    checks: Sequence[PathCheck],
    files: list[str],
    session: CacheSession | None,
    runner: Callable[[Sequence[PathCheck]], tuple[T, list[Finding]]],
    *,
    enabled: bool,
) -> tuple[T, list[Finding]]:
    check_ids = tuple(c.check_id for c in checks if c.check_id not in LIVE_PATH_CHECK_IDS)
    if not enabled or session is None or not check_ids or not PURE_PATH_CHECK_IDS.issuperset(check_ids):
        return runner(checks)
    if (opened := session.open_data_store(STORE_NAME)) is None:
        return runner(checks)
    location, secret = opened
    secret = hmac.digest(secret, digest_of(session.fingerprint, session.cwd, STORE_NAME), "sha256")
    cwd = os.path.realpath(os.getcwd())
    if (snapshot := repo_snapshot(cwd, files, check_ids, fresh=False)) is None:
        return runner(checks)
    entries, cutoff = _load(location, secret)
    latest_repo = _repository_key(next(reversed(entries.values()), None))
    if (
        latest_repo == snapshot.repository_key
        and (hit := _hit(entries.get(snapshot.key), cutoff, check_ids, snapshot)) is not None
    ):
        result, live = runner([c for c in checks if c.check_id in LIVE_PATH_CHECK_IDS])
        return result, hit + live
    return _run_and_record(
        runner, checks, files, cwd, check_ids, snapshot, PathProbes(snapshot.paths), location, secret
    )
