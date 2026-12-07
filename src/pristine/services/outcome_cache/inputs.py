import hashlib
import os
import stat
from collections.abc import Iterable

from pristine.engine.read_digests import ABSENT as ABSENT_READ
from pristine.engine.read_digests import file_signature, link_signature, read_digest, signature_of
from pristine.files.paths import PathResolver, discovered_file_stats, discovery_resolver
from pristine.reports.outcome_lines import signature_from_record
from pristine.reports.outcomes import Checked, FileRead, Outcome, Signature

KEY_VERSION = "file-key-2"
ABSENT = b"absent"


def digest_of(*fields: bytes | str) -> bytes:
    digest = hashlib.sha256()
    for field in fields:
        data = os.fsencode(field) if isinstance(field, str) else field
        digest.update(len(data).to_bytes(8, "big"))
        digest.update(data)
    return digest.digest()


class FileInputs:
    def __init__(self, cwd: str) -> None:
        self.cwd = cwd
        self.prefix = cwd.rstrip("/") + "/"
        self.discovered: dict[str, os.stat_result] = {}
        self.sources: dict[str, Signature | None] = {}
        self.reads: dict[str, Signature | None] = {}
        self.verified_reads: dict[str, Signature | None] = {}
        self.resolver = PathResolver(cache_ancestors=True)
        self.digests: dict[tuple[str, bool], str] = {}
        self.inputs_of: dict[str, tuple[str, ...]] = {}

    def reset(self) -> None:
        self.discovered = discovered_file_stats() or {}
        self.sources.clear()
        self.reads.clear()
        self.verified_reads.clear()
        self.resolver = discovery_resolver(self.cwd)
        self.digests.clear()
        self.inputs_of.clear()

    def source_digest(self, path: str) -> bytes:
        try:
            with open(path, "rb") as source:
                self.sources[path] = signature_of(os.fstat(source.fileno()))
                return hashlib.file_digest(source, "sha256").digest()
        except OSError:
            self.sources[path] = None
            return ABSENT

    def key(self, path: str) -> str | None:
        location = os.path.join(self.cwd, path)
        content = self.source_digest(location)
        if self.sources[location] is None:
            return None
        self.inputs_of[path] = (location,)
        return digest_of(KEY_VERSION, self.cwd, path, self.resolved(location), content).hex()

    def lookup_key(self, path: str, entry: dict[str, object] | None, cutoff_ns: int) -> str | None:
        if entry is None or cutoff_ns <= 0:
            return self.key(path)
        stored_key, stored_sig, stored_res = entry.get("key"), entry.get("sig"), entry.get("res")
        if not isinstance(stored_key, str) or not isinstance(stored_res, str):
            return self.key(path)
        location = path if path.startswith("/") else self.prefix + path
        expected = stored_sig if type(stored_sig) is tuple else signature_from_record(stored_sig)
        if expected is None:
            return self.key(path)
        try:
            metadata = self.discovered.get(location)
            if metadata is None:
                metadata = os.lstat(location)
        except OSError:
            return self.key(path)
        symlink = stat.S_ISLNK(metadata.st_mode)
        sig = file_signature(location) if symlink else signature_of(metadata)
        if (
            sig is not None
            and sig == expected
            and sig[3] < cutoff_ns
            and sig[4] < cutoff_ns
            and self.resolver.resolve(location, symlink=symlink) == stored_res
        ):
            self.sources[location] = sig
            self.inputs_of[path] = (location,)
            return stored_key
        return self.key(path)

    def source_metadata(self, path: str) -> tuple[Signature | None, str]:
        location = os.path.join(self.cwd, path)
        return self.sources.get(location), self.resolved(location)

    def current(self, path: str, read: FileRead, cutoff_ns: int = 0) -> bool:
        key = path, read.listed
        if (digest := self.digests.get(key)) is None:
            digest = self.digests[key] = self._current_digest(path, read, cutoff_ns)
        return digest == read.digest

    def _current_digest(self, path: str, read: FileRead, cutoff_ns: int) -> str:
        try:
            link = os.lstat(path)
        except FileNotFoundError, NotADirectoryError:
            self.verified_reads.setdefault(path, None)
            return ABSENT_READ
        except OSError:
            link = None
        signature = None if link is None else signature_of(link)
        self.verified_reads.setdefault(path, signature)
        if (
            link is not None
            and signature is not None
            and signature == read.signature
            and cutoff_ns > 0
            and signature[3] < cutoff_ns
            and signature[4] < cutoff_ns
            and not stat.S_ISLNK(link.st_mode)
        ):
            return read.digest
        return read_digest(path, listed=read.listed)

    def observed(self, path: str, outcome: Outcome, *, use_verified: bool = False) -> bool:
        if not isinstance(outcome, Checked):
            return True
        if outcome.reads is None:
            return False
        if not outcome.reads:
            return True
        self.inputs_of[path] = (*self.inputs_of.get(path, ()), *outcome.reads)
        for read_path, read in outcome.reads.items():
            signature = self.verified_reads[read_path] if use_verified else read.signature
            self.reads.setdefault(read_path, signature)
        return True

    def exists(self, path: str) -> bool:
        return os.path.lexists(os.path.join(self.cwd, path))

    def changed(self) -> set[str]:
        sources = {path for path, signature in self.sources.items() if file_signature(path) != signature}
        return sources | {path for path, signature in self.reads.items() if link_signature(path) != signature}

    def changed_paths(self, paths: Iterable[str]) -> frozenset[str]:
        changed = self.changed()
        return frozenset(path for path in paths if not changed.isdisjoint(self.inputs_of.get(path, (path,))))

    def resolved(self, location: str) -> str:
        return self.resolver.resolve(location)
