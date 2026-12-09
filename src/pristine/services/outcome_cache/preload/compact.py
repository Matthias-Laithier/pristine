import os
import stat
from threading import Event

from pristine.files.path_probes import probe_stamp
from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.reports.outcome_lines import decoded_suppressed, signature_from_record
from pristine.reports.outcomes import Checked, Outcome, Signature, Skipped, Unsupported

SIGNATURE_FIELDS = 5
COMPACT_CODE_FIELDS = 4
COMPACT_EXTENDED_FIELDS = 5
PATH_FINDING_FIELDS = 6
PROBE_FIELDS = 3
IFMT_MASK = 0o170000
MISSING_STAMP = '["missing"]'
_SEVERITIES = {severity.value: severity for severity in Severity}
_KINDS = {kind.value: kind for kind in FindingKind}

type PredecodedOutcome = tuple[str, str, Signature, str, Outcome]


def signature_tuple(value: object) -> Signature | None:
    if type(value) is tuple and len(value) == SIGNATURE_FIELDS:
        d, i, s, m, c = value
        if type(d) is int and type(i) is int and type(s) is int and type(m) is int and type(c) is int:
            return d, i, s, m, c
        return None
    return signature_from_record(value)


def _decode_compact_row(path: str, fields: object) -> Finding:
    if not isinstance(fields, (tuple, list)) or (size := len(fields)) not in (
        COMPACT_CODE_FIELDS,
        COMPACT_EXTENDED_FIELDS,
    ):
        raise ValueError("a compact finding does not have four or five fields")
    line, check_id, severity, message = fields[0], fields[1], fields[2], fields[3]
    if type(line) is not int or type(check_id) is not str or type(severity) is not str or type(message) is not str:
        raise ValueError("a compact finding lacks a line, check ID, severity, or message")
    if size == COMPACT_CODE_FIELDS:
        return Finding(path, line, check_id, _SEVERITIES[severity], message, FindingKind.CODE)
    kind_raw = fields[4]
    if type(kind_raw) is not str:
        raise ValueError("a compact finding lacks a valid kind")
    return Finding(path, line, check_id, _SEVERITIES[severity], message, _KINDS[kind_raw])


def compact_findings(path: str, records: object) -> list[Finding]:
    if type(records) is not list:
        raise ValueError("the compact findings are not an array")
    if not records:
        return []
    new, cls, code, severities = tuple.__new__, Finding, FindingKind.CODE, _SEVERITIES
    findings: list[Finding] = []
    append = findings.append
    for fields in records:
        if type(fields) is not tuple or len(fields) != COMPACT_CODE_FIELDS:
            append(_decode_compact_row(path, fields))
            continue
        line, check_id, severity, message = fields
        if type(line) is int and type(check_id) is str and type(severity) is str and type(message) is str:
            append(new(cls, (path, line, check_id, severities[severity], message, code)))
        else:
            append(_decode_compact_row(path, fields))
    return findings


def predecode_entry(
    path: str, entry: dict[str, object], prefix: str
) -> tuple[PredecodedOutcome | None, list[Finding] | None]:
    stored_key, stored_sig, stored_res = entry.get("key"), entry.get("sig"), entry.get("res")
    if type(stored_key) is not str or type(stored_res) is not str:
        return None, None
    sig = signature_tuple(stored_sig)
    if sig is None:
        return None, None
    kind = entry.get("kind")
    if kind == "checked" and "cf" in entry and "co" in entry:
        return _predecode_checked(path, entry, prefix, sig, stored_res)
    if kind in ("skipped", "unsupported") and type(reason := entry.get("reason")) is str:
        outcome: Outcome = Skipped(reason) if kind == "skipped" else Unsupported(reason)
        location = path if path.startswith("/") else prefix + path
        return (location, location.rpartition("/")[0], sig, stored_res, outcome), None
    return None, None


def _predecode_checked(
    path: str, entry: dict[str, object], prefix: str, sig: Signature, stored_res: str
) -> tuple[PredecodedOutcome | None, list[Finding] | None]:
    co = entry["co"]
    if type(co) is not list:
        return None, None
    try:
        findings = compact_findings(path, entry["cf"])
        if not co:
            sup_raw = entry.get("suppressed")
            sup = 0 if sup_raw is None else decoded_suppressed(sup_raw)
            location = path if path.startswith("/") else prefix + path
            return (location, location.rpartition("/")[0], sig, stored_res, Checked(findings, {}, sup)), None
    except (KeyError, ValueError, TypeError):  # fmt: skip
        return None, None
    return None, findings


def decode_path_findings(rows: list[object], allowed: frozenset[str]) -> list[Finding]:
    new, cls, severities, kinds = tuple.__new__, Finding, _SEVERITIES, _KINDS
    findings: list[Finding] = []
    append = findings.append
    for row in rows:
        if not isinstance(row, (tuple, list)) or len(row) != PATH_FINDING_FIELDS:
            raise ValueError("invalid path finding")
        path, line, check_id, severity, message, kind = row
        if (
            type(path) is not str
            or type(line) is not int
            or type(check_id) is not str
            or type(severity) is not str
            or type(message) is not str
            or type(kind) is not str
            or check_id not in allowed
        ):
            raise ValueError("invalid path finding fields")
        append(new(cls, (path, line, check_id, severities[severity], message, kinds[kind])))
    return findings


def _fast_non_listing_match(path: str, expected: str, cutoff: int) -> bool | None:
    try:
        meta = os.lstat(path)
    except FileNotFoundError, NotADirectoryError:
        return expected == MISSING_STAMP
    kind = meta.st_mode & IFMT_MASK
    if kind == stat.S_IFDIR:
        return expected == f"[{meta.st_mode},{meta.st_dev},{meta.st_ino}]"
    if kind == stat.S_IFLNK:
        return None
    mtime, ctime = meta.st_mtime_ns, meta.st_ctime_ns
    if mtime >= cutoff or ctime >= cutoff:
        return False
    return expected == f"[{meta.st_mode},{meta.st_dev},{meta.st_ino},{meta.st_size},{mtime},{ctime}]"


def matches_probes(probes: list[object], cutoff: int, stop: Event | None = None) -> bool | None:
    if cutoff <= 0:
        return False
    for index, probe in enumerate(probes):
        if stop is not None and (index & 0xFF) == 0 and stop.is_set():
            return None
        if not _probe_matches(probe, cutoff):
            return False
    return True


def _probe_matches(probe: object, cutoff: int) -> bool:
    if cutoff <= 0 or not isinstance(probe, (tuple, list)) or len(probe) != PROBE_FIELDS:
        return False
    path, listing, expected = probe
    if type(path) is not str or type(listing) is not bool or type(expected) is not str:
        return False
    if not listing:
        fast = _fast_non_listing_match(path, expected, cutoff)
        if fast is not None:
            return fast
    stamp, latest = probe_stamp(path, listing=listing)
    return latest < cutoff and expected == stamp
