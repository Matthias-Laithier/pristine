import hmac
import os
from collections.abc import Callable, Sequence
from contextlib import suppress
from pathlib import Path

from pristine.checks.definitions import PathCheck
from pristine.files.path_probes import PathProbes, probe_stamp
from pristine.files.snapshot import RepoSnapshot, repo_snapshot
from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.services.git import cache_ls_files
from pristine.services.outcome_cache.files import (
    SEAL_LENGTH,
    SEAL_SEPARATOR,
    STORE_LIMIT_IN_BYTES,
    decode_verified_document,
    encode_document,
    read_limited_with_mtime,
    sealed_payload,
    write_atomically,
)
from pristine.services.outcome_cache.inputs import digest_of
from pristine.services.outcome_cache.opening import CacheSession
from pristine.services.outcome_cache.store import RACY_WINDOW_NS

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
STABLE_VERIFICATION_MESSAGE = "clone extraction could not parse JS/TS without syntax recovery"


def _seal(secret: bytes, payload: bytes | memoryview) -> bytes:
    return hmac.digest(secret, payload, "sha256").hex().encode()


def known_path_selectors(selectors: list[str], matches: Callable[[str, str], bool]) -> bool:
    known = PURE_PATH_CHECK_IDS | LIVE_PATH_CHECK_IDS
    return all(any(matches(check_id, selector) for check_id in known) for selector in selectors)


def _load(location: Path, secret: bytes) -> tuple[dict[str, object], int]:
    data, modified = read_limited_with_mtime(location)
    if (sealed := sealed_payload(data)) is None:
        return {}, 0
    seal, payload = sealed
    if not hmac.compare_digest(seal, _seal(secret, payload)):
        return {}, 0
    document = decode_verified_document(payload)
    if isinstance(document, dict) and len(document) <= ENTRY_LIMIT:
        return dict[str, object](document), modified - RACY_WINDOW_NS
    return {}, 0


def _decoded_finding(row: object, check_ids: tuple[str, ...]) -> Finding:
    if not isinstance(row, (list, tuple)) or len(row) != FINDING_FIELDS:
        raise ValueError("invalid path finding")
    path, line, check_id, severity, message, kind = row
    if type(path) is not str or type(line) is not int or type(check_id) is not str or type(message) is not str:
        raise ValueError("invalid path finding fields")
    if check_id not in check_ids or type(severity) is not str or type(kind) is not str:
        raise ValueError("invalid path finding fields")
    return Finding.from_fields(path, line, check_id, Severity(severity), message, FindingKind(kind))


def _matches(probe: object, cutoff: int) -> bool:
    if not isinstance(probe, (list, tuple)) or len(probe) != PROBE_FIELDS:
        return False
    path, listing, expected = probe
    if not isinstance(path, str) or not isinstance(listing, bool) or not isinstance(expected, str):
        return False
    stamp, latest = probe_stamp(path, listing=listing)
    return latest < cutoff and expected == stamp


def _repository_key(entry: object) -> str | None:
    if not isinstance(entry, (list, tuple)) or len(entry) != ENTRY_FIELDS or not isinstance(entry[0], str):
        return None
    return entry[0]


def _hit(entry: object, cutoff: int, check_ids: tuple[str, ...], snapshot: RepoSnapshot) -> list[Finding] | None:
    if not isinstance(entry, (list, tuple)) or len(entry) != ENTRY_FIELDS:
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


def _save(location: Path, secret: bytes, key: str, entry: object) -> None:
    entries, _ = _load(location, secret)
    entries.pop(key, None)
    entries[key] = entry
    payload = encode_document(dict(list(entries.items())[-ENTRY_LIMIT:]))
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
        pure = [
            (path, line, cid, severity.value, message, kind.value)
            for path, line, cid, severity, message, kind in findings
            if cid in check_ids
        ]
        _save(location, secret, snapshot.key, (snapshot.repository_key, snapshot.started_ns, stamps, pure))
    return result, findings


def _unstable_finding(finding: Finding) -> bool:
    return finding.kind is FindingKind.VERIFICATION and (
        finding.check_id != "STR-10" or finding.message != STABLE_VERIFICATION_MESSAGE
    )


def _recorded_check(probes: PathProbes, check: PathCheck) -> Callable[[list[str]], list[Finding]]:
    observe = check.check_id not in LIVE_PATH_CHECK_IDS
    return lambda files: probes.run(check.run, files, observe=observe)


def _reuse(location: Path, secret: bytes, snapshot: RepoSnapshot, ids: tuple[str, ...]) -> list[Finding] | None:
    entries, cutoff = _load(location, secret)
    if _repository_key(next(reversed(entries.values()), None)) != snapshot.repository_key:
        return None
    return _hit(entries.get(snapshot.key), cutoff, ids, snapshot)


def _cached_snapshot(
    session: CacheSession, files: list[str], ids: tuple[str, ...]
) -> tuple[Path, bytes, str, RepoSnapshot] | None:
    if not ids or not PURE_PATH_CHECK_IDS.issuperset(ids) or (opened := session.open_data_store(STORE_NAME)) is None:
        return None
    location, secret = opened
    key = hmac.digest(secret, digest_of(session.fingerprint, session.cwd, STORE_NAME), "sha256")
    cwd = os.path.realpath(os.getcwd())
    snapshot = repo_snapshot(cwd, files, ids, fresh=False)
    return None if snapshot is None else (location, key, cwd, snapshot)


def run_cached_path_checks[T](
    checks: Sequence[PathCheck] | Callable[[], Sequence[PathCheck]],
    files: list[str],
    session: CacheSession | None,
    runner: Callable[[Sequence[PathCheck]], tuple[T, list[Finding]]],
    *,
    enabled: bool,
    selected: Callable[[str], bool] = bool,
    load_live: Callable[[], Sequence[PathCheck]] | None = None,
) -> tuple[T, list[Finding]]:
    def load() -> list[PathCheck]:
        available = checks if isinstance(checks, Sequence) else checks()
        return [check for check in available if selected(check.check_id)]

    if not enabled or session is None:
        return runner(load())
    ids = (c.check_id for c in checks) if isinstance(checks, Sequence) else PURE_PATH_CHECK_IDS
    check_ids = tuple(sorted(filter(selected, set(ids) - LIVE_PATH_CHECK_IDS)))
    if (cached := _cached_snapshot(session, files, check_ids)) is None:
        return runner(load())
    location, secret, cwd, snapshot = cached
    if (hit := _reuse(location, secret, snapshot, check_ids)) is not None:
        live_ids = set(filter(selected, LIVE_PATH_CHECK_IDS))
        live_checks = () if not live_ids else (load() if load_live is None else load_live())
        result, live = runner([c for c in live_checks if c.check_id in live_ids])
        return result, hit + live
    return _run_and_record(
        runner, load(), files, cwd, check_ids, snapshot, PathProbes(snapshot.paths), location, secret
    )
