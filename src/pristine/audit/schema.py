import json
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from typing import NoReturn, TypeIs

__all__ = [
    "MalformedNativeRecord",
    "PackageIdentity",
    "array",
    "decode_output",
    "fields",
    "fixed_versions",
    "object_record",
    "text",
    "texts",
]

MAX_JSON_CHARACTERS = 8 * 1024 * 1024
RANGE_TYPES = frozenset({"SEMVER", "ECOSYSTEM", "GIT"})
EVENT_FIELDS = frozenset({"introduced", "fixed", "last_affected", "limit"})


@dataclass(frozen=True)
class PackageIdentity:
    package: str
    version: str
    ecosystem: str


class MalformedNativeRecord(ValueError):
    pass


def _unique_fields(pairs: list[tuple[str, object]]) -> dict[str, object]:
    document = dict(pairs)
    if len(document) != len(pairs):
        raise MalformedNativeRecord("native JSON has duplicate fields")
    return document


def _invalid_number(_: str) -> NoReturn:
    raise MalformedNativeRecord("native JSON has a nonfinite number")


def _is_record(value: object) -> TypeIs[Mapping[object, object]]:
    return isinstance(value, dict)


def decode_output(output: str) -> Mapping[object, object]:
    if len(output) > MAX_JSON_CHARACTERS:
        raise MalformedNativeRecord("native JSON exceeds the size limit")
    parsed = json.loads(output, object_pairs_hook=_unique_fields, parse_constant=_invalid_number)
    return object_record(parsed, "native output")


def object_record(value: object, context: str) -> Mapping[object, object]:
    if not _is_record(value):
        raise MalformedNativeRecord(f"{context} is not an object")
    return value


def array(value: object, context: str) -> Sequence[object]:
    if not isinstance(value, list):
        raise MalformedNativeRecord(f"{context} is not an array")
    return value


def text(value: object, context: str) -> str:
    if not isinstance(value, str) or not value or value.isspace() or not value.isprintable():
        raise MalformedNativeRecord(f"{context} is not nonempty printable text")
    return value


def texts(value: object, context: str) -> tuple[str, ...]:
    return tuple(text(entry, context) for entry in array(value, context))


def fields(document: Mapping[object, object], allowed: frozenset[str], context: str) -> None:
    if not (document.keys() <= allowed):
        raise MalformedNativeRecord(f"{context} has unsupported fields")


def _event_releases(interval: Mapping[object, object], *, allow_fixed: bool) -> list[str]:
    releases: list[str] = []
    for value in array(interval.get("events"), "range events"):
        event = object_record(value, "range event")
        fields(event, EVENT_FIELDS, "range event")
        if len(event) != 1:
            raise MalformedNativeRecord("range event must have exactly one boundary")
        boundary = text(next(iter(event.values())), "range boundary")
        if allow_fixed and "fixed" in event:
            releases.append(boundary)
    return releases


def fixed_versions(advisory: Mapping[object, object], package: PackageIdentity) -> tuple[str, ...]:
    if "affected" not in advisory:
        return ()
    releases: list[str] = []
    for value in array(advisory["affected"], "advisory affected"):
        affected = object_record(value, "affected entry")
        identity = object_record(affected.get("package"), "affected package")
        name = text(identity.get("name"), "affected package name")
        ecosystem = text(identity.get("ecosystem"), "affected ecosystem")
        if name == package.package and ecosystem == package.ecosystem and "ranges" in affected:
            releases.extend(_range_releases(affected["ranges"]))
    return tuple(dict.fromkeys(releases))


def _range_releases(raw_ranges: object) -> list[str]:
    releases: list[str] = []
    for value in array(raw_ranges, "affected ranges"):
        interval = object_record(value, "affected range")
        range_type = text(interval.get("type"), "range type")
        if range_type not in RANGE_TYPES:
            raise MalformedNativeRecord("unsupported affected range type")
        releases.extend(_event_releases(interval, allow_fixed=range_type != "GIT"))
    return releases
