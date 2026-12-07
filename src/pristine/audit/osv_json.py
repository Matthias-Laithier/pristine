from collections.abc import Mapping

from pristine.audit import schema
from pristine.audit.models import AuditReport, DependencyFinding, SourceEvidence
from pristine.audit.schema import MalformedNativeRecord, PackageIdentity

__all__ = ["parse_osv_json"]

ALLOWED_FIELDS: dict[str, frozenset[str]] = {
    "root": frozenset({"results", "experimental_config"}),
    "config": frozenset({"licenses"}),
    "licenses": frozenset({"summary", "allowlist"}),
    "source_result": frozenset({"source", "packages"}),
    "source": frozenset({"path", "type"}),
    "package_result": frozenset({"package", "vulnerabilities", "groups", "dependency_groups"}),
    "package": frozenset({"name", "version", "ecosystem", "purl"}),
    "group": frozenset({"ids", "aliases", "max_severity"}),
    "advisory": frozenset(
        {"schema_version", "id", "modified", "published", "withdrawn", "aliases", "related", "upstream"}
        | {"summary", "details", "affected", "references", "severity", "database_specific", "credits"}
    ),
}


def parse_osv_json(output: str, problems: tuple[str, ...] = ()) -> AuditReport:
    if not output and problems:
        return AuditReport((), (), problems)
    parser = _ResultParser(problems)
    try:
        parser.parse(schema.decode_output(output))
    except (ValueError, RecursionError) as error:
        parser.problems.append(str(error) if isinstance(error, MalformedNativeRecord) else "invalid native JSON")
    if not any(source.package_count > 0 for source in parser.sources):
        parser.problems.append("native output has no package evidence")
    return AuditReport(tuple(parser.findings), tuple(parser.sources), tuple(parser.problems))


class _ResultParser:
    def __init__(self, problems: tuple[str, ...]) -> None:
        self.findings: list[DependencyFinding] = []
        self.sources: list[SourceEvidence] = []
        self.problems = list(problems)

    def _inspect(self, document: Mapping[object, object], key: str, context: str) -> None:
        if not (document.keys() <= ALLOWED_FIELDS[key]):
            self.problems.append(f"{context} has unsupported fields")

    def _record(self, value: object, key: str, context: str) -> Mapping[object, object]:
        document = schema.object_record(value, context)
        self._inspect(document, key, context)
        return document

    def parse(self, document: Mapping[object, object]) -> None:
        self._inspect(document, "root", "native output")
        if "experimental_config" in document:
            self._analysis_config(document["experimental_config"])
        for index, value in enumerate(schema.array(document.get("results"), "native results")):
            try:
                self._source(value)
            except MalformedNativeRecord as error:
                self.problems.append(f"source {index}: {error}")

    def _analysis_config(self, value: object) -> None:
        try:
            config = self._record(value, "config", "native analysis configuration")
            licenses = self._record(config.get("licenses"), "licenses", "native license configuration")
            if licenses.get("summary") is not False or "allowlist" not in licenses or licenses["allowlist"] is not None:
                raise MalformedNativeRecord("native output has unsupported analysis configuration")
        except MalformedNativeRecord as error:
            self.problems.append(str(error))

    def _source(self, value: object) -> None:
        entry = self._record(value, "source_result", "source result")
        origin = self._record(entry.get("source"), "source", "source")
        path = schema.text(origin.get("path"), "source path")
        source_type = schema.text(origin.get("type"), "source type")
        packages = schema.array(entry.get("packages"), "source packages")
        source = SourceEvidence(path, source_type, len(packages))
        self.sources.append(source)
        if source_type != "lockfile":
            self.problems.append("unsupported native source type")
        for index, package in enumerate(packages):
            try:
                self._package(source, package)
            except MalformedNativeRecord as error:
                self.problems.append(f"{path}: package {index}: {error}")

    def _package(self, source: SourceEvidence, value: object) -> None:
        entry = self._record(value, "package_result", "package result")
        meta = self._record(entry.get("package"), "package", "package")
        identity = PackageIdentity(
            schema.text(meta.get("name"), "package name"),
            schema.text(meta.get("version"), "package version"),
            schema.text(meta.get("ecosystem"), "package ecosystem"),
        )
        if identity.ecosystem != "PyPI":
            self.problems.append("unsupported native package ecosystem")
        groups = self._groups(entry["groups"]) if "groups" in entry else {}
        first_finding = len(self.findings)
        if "vulnerabilities" in entry:
            self._vulnerabilities(source, identity, entry["vulnerabilities"], groups)
        if groups and not (groups.keys() <= {finding.advisory_id for finding in self.findings[first_finding:]}):
            self.problems.append("native groups refer to unreported advisories")
        if "purl" in meta:
            schema.text(meta["purl"], "package purl")
        if "dependency_groups" in entry:
            schema.texts(entry["dependency_groups"], "dependency groups")

    def _vulnerabilities(
        self, source: SourceEvidence, identity: PackageIdentity, value: object, groups: dict[str, tuple[str, ...]]
    ) -> None:
        for index, advisory in enumerate(schema.array(value, "vulnerabilities")):
            try:
                self.findings.append(self._advisory(source, identity, advisory, groups))
            except MalformedNativeRecord as error:
                self.problems.append(f"{source.path}: {identity.package}: advisory {index}: {error}")

    def _advisory(
        self, source: SourceEvidence, pkg: PackageIdentity, value: object, groups: dict[str, tuple[str, ...]]
    ) -> DependencyFinding:
        advisory = schema.object_record(value, "advisory")
        identifier = schema.text(advisory.get("id"), "advisory ID")
        self._inspect(advisory, "advisory", "advisory")
        raw = self._aliases(advisory["aliases"], "advisory aliases") if "aliases" in advisory else ()
        aliases = tuple(alias for alias in dict.fromkeys((*raw, *groups.get(identifier, ()))) if alias != identifier)
        releases: tuple[str, ...] = ()
        try:
            releases = schema.fixed_versions(advisory, pkg)
        except MalformedNativeRecord as error:
            self.problems.append(f"{identifier}: {error}")
        return DependencyFinding(
            source.path, source.source_type, pkg.package, pkg.version, pkg.ecosystem, identifier, aliases, releases
        )

    def _groups(self, raw_groups: object) -> dict[str, tuple[str, ...]]:
        grouped: dict[str, tuple[str, ...]] = {}
        try:
            groups = schema.array(raw_groups, "advisory groups")
        except MalformedNativeRecord as error:
            self.problems.append(str(error))
            return grouped
        for value in groups:
            try:
                self._group(value, grouped)
            except MalformedNativeRecord as error:
                self.problems.append(str(error))
        return grouped

    def _group(self, value: object, grouped: dict[str, tuple[str, ...]]) -> None:
        group = self._record(value, "group", "advisory group")
        identifiers = schema.texts(group.get("ids"), "group IDs")
        if not identifiers:
            raise MalformedNativeRecord("advisory group has no IDs")
        raw = self._aliases(group["aliases"], "group aliases") if "aliases" in group else ()
        aliases = tuple(dict.fromkeys((*identifiers, *raw)))
        if grouped and not grouped.keys().isdisjoint(identifiers):
            self.problems.append("advisory occurs in multiple native groups")
        for identifier in identifiers:
            existing = grouped.get(identifier)
            grouped[identifier] = aliases if existing is None else tuple(dict.fromkeys((*existing, *aliases)))
        if "max_severity" in group and not isinstance(group["max_severity"], str):
            raise MalformedNativeRecord("group severity is not text")

    def _aliases(self, value: object, context: str) -> tuple[str, ...]:
        try:
            entries = schema.array(value, context)
        except MalformedNativeRecord as error:
            self.problems.append(str(error))
            return ()
        aliases: list[str] = []
        for entry in entries:
            try:
                aliases.append(schema.text(entry, context))
            except MalformedNativeRecord as error:
                self.problems.append(str(error))
        return tuple(aliases)
