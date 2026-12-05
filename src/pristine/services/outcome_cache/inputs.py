import hashlib
import os
import stat
from collections.abc import Iterable

from pristine.engine.read_digests import file_signature, link_signature, read_digest, signature_of
from pristine.files.paths import PathResolver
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
        self.sources: dict[str, Signature | None] = {}
        self.reads: dict[str, Signature | None] = {}
        self.verified_reads: dict[str, Signature | None] = {}
        self.resolver = PathResolver(cache_ancestors=True)
        self.digests: dict[tuple[str, bool], str] = {}
        self.inputs_of: dict[str, tuple[str, ...]] = {}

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
        stored_key = entry.get("key")
        stored_sig = signature_from_record(entry.get("sig"))
        stored_res = entry.get("res")
        if not isinstance(stored_key, str) or stored_sig is None or not isinstance(stored_res, str):
            return self.key(path)
        location = os.path.join(self.cwd, path)
        try:
            metadata = os.lstat(location)
        except OSError:
            return self.key(path)
        symlink = stat.S_ISLNK(metadata.st_mode)
        sig = file_signature(location) if symlink else signature_of(metadata)
        if (
            sig is not None
            and sig == stored_sig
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
        digest = self.digests.get((path, read.listed))
        if digest is not None:
            return digest == read.digest
        if (
            read.signature is not None
            and cutoff_ns > 0
            and read.signature[3] < cutoff_ns
            and read.signature[4] < cutoff_ns
        ):
            try:
                link = os.lstat(path)
            except OSError:
                link = None
            if link is not None and not stat.S_ISLNK(link.st_mode) and signature_of(link) == read.signature:
                self.verified_reads.setdefault(path, read.signature)
                self.digests[path, read.listed] = read.digest
                return True
            self.verified_reads.setdefault(path, None if link is None else signature_of(link))
        else:
            self.verified_reads.setdefault(path, link_signature(path))
        digest = self.digests[path, read.listed] = read_digest(path, listed=read.listed)
        return digest == read.digest

    def reusable(self, outcome: Outcome, cutoff_ns: int = 0) -> bool:
        if not isinstance(outcome, Checked):
            return True
        reads = outcome.reads
        return reads is not None and (
            not reads or all(self.current(path, read, cutoff_ns) for path, read in reads.items())
        )

    def observed(self, path: str, outcome: Outcome, *, use_verified: bool = False) -> bool:
        if not isinstance(outcome, Checked):
            return True
        if outcome.reads is None:
            return False
        if not outcome.reads:
            return True
        self.inputs_of[path] = (*self.inputs_of.get(path, ()), *outcome.reads)
        for read_path, read in outcome.reads.items():
            if use_verified:
                signature = (
                    self.verified_reads[read_path] if read_path in self.verified_reads else link_signature(read_path)
                )
            else:
                signature = read.signature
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
