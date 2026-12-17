import hashlib
import hmac
import json
import marshal
import os
import stat
from pathlib import Path
from typing import TypeGuard

STORE_LIMIT_IN_BYTES = 256 * 1024 * 1024
READ_FLAGS = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
MARSHAL_HEADER = b"M1\n"
SEAL_LENGTH = 64
SEAL_SEPARATOR = b"\n"
STORE_FORMAT = "indexed-reads-1"
STORE_FIELDS = 3
INVALID_DOCUMENT = (ValueError, EOFError, TypeError, RecursionError)


def is_dict(value: object) -> TypeGuard[dict[str, object]]:
    return isinstance(value, dict)


def is_list(value: object) -> TypeGuard[list[object]]:
    return isinstance(value, list)


def encode_document(document: dict[str, object] | list[object]) -> bytes:
    return MARSHAL_HEADER + marshal.dumps(document, 4, allow_code=False)


def sealed_payload(data: bytes | None) -> tuple[bytes, memoryview] | None:
    if data is None or data[SEAL_LENGTH : SEAL_LENGTH + 1] != SEAL_SEPARATOR:
        return None
    return data[:SEAL_LENGTH], memoryview(data)[SEAL_LENGTH + 1 :]


def decode_verified_document(payload: memoryview) -> object:
    try:
        if payload[: len(MARSHAL_HEADER)] == MARSHAL_HEADER:
            return marshal.loads(payload[len(MARSHAL_HEADER) :], allow_code=False)  # noqa: S302
        return json.loads(payload.tobytes())
    except INVALID_DOCUMENT:
        return None


def read_limited_with_mtime(path: Path, limit: int = STORE_LIMIT_IN_BYTES) -> tuple[bytes | None, int]:
    try:
        with os.fdopen(os.open(path, READ_FLAGS), "rb") as source:
            metadata = os.fstat(source.fileno())
            is_bounded = stat.S_ISREG(metadata.st_mode) and metadata.st_size <= limit
            data = source.read(limit + 1) if is_bounded else b""
            return (data, metadata.st_mtime_ns) if is_bounded and len(data) <= limit else (None, 0)
    except OSError:
        return None, 0


def seal_payload(secret: bytes, payload: bytes | memoryview) -> bytes:
    return hmac.digest(secret, payload, hashlib.sha256).hex().encode()


def load_outcome_store(
    location: Path, secret: bytes, racy_window_ns: int
) -> tuple[dict[str, object], list[object], int]:
    data, modified_ns = read_limited_with_mtime(location)
    sealed = sealed_payload(data)
    if sealed is None or not hmac.compare_digest(sealed[0], seal_payload(secret, sealed[1])):
        return {}, [], 0
    document = decode_verified_document(sealed[1])
    cutoff_ns = modified_ns - racy_window_ns
    if is_dict(document):
        return document, [], cutoff_ns
    if is_list(document) and len(document) == STORE_FIELDS:
        version, entries, rows = document
        if version == STORE_FORMAT and is_dict(entries) and is_list(rows):
            return entries, rows, cutoff_ns
    return {}, [], 0


def load_path_store(
    location: Path, secret: bytes, racy_window_ns: int, entry_limit: int
) -> tuple[dict[str, object], int]:
    data, modified = read_limited_with_mtime(location)
    if (sealed := sealed_payload(data)) is None:
        return {}, 0
    seal, payload = sealed
    if not hmac.compare_digest(seal, seal_payload(secret, payload)):
        return {}, 0
    document = decode_verified_document(payload)
    if is_dict(document) and len(document) <= entry_limit:
        return dict[str, object](document), modified - racy_window_ns
    return {}, 0
