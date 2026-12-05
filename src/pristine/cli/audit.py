from collections import Counter
lazy import json
lazy from dataclasses import asdict

from pristine.audit.models import AuditReport, DependencyFinding
from pristine.cli.rendering import counted
from pristine.services.osv_scanner import ScannerResult

__all__ = ["audit_evidence_problems", "render_json", "render_text"]

SCOPE = (
    "Native-extracted PyPI package/version known-advisory matches only; no installed-dependency, package-origin, "
    "full-project, or exploitability assurance. Fixed versions are contextual advisory releases, not upgrade recommendations."
)
TEXT_SCOPE = (
    "Scope: known-advisory matches in native uv.lock/PyPI records; no installed/origin/project/exploitability assurance.\n"
    "Fixed releases are advisory context, not upgrade recommendations."
)


def audit_evidence_problems(result: ScannerResult, report: AuditReport) -> tuple[str, ...]:
    problems = list(report.problems)
    target_matches = (
        result.target_path is not None
        and len(report.sources) == 1
        and report.sources[0].path == result.target_path
        and report.sources[0].source_type == "lockfile"
    )
    if not target_matches and (result.target_path is not None or result.problem is None):
        problems.append("native source evidence does not match the requested lockfile")
    if result.problem is None and result.extracted_packages != report.counts["packages"]:
        problems.append("native extraction count contradicts its package evidence")
    if (result.returncode == 0 and report.findings) or (result.returncode == 1 and not report.findings):
        problems.append("OSV-Scanner exit status contradicts its advisory findings")
    return tuple(problems)


def render_json(report: AuditReport, limit: int | None) -> str:
    shown = report.findings[:limit]
    return json.dumps(
        {
            "scope": SCOPE,
            "verification_status": "incomplete" if report.verification_failed else "complete",
            "summary": {**report.counts, "omitted": len(report.findings) - len(shown)},
            "findings": [asdict(finding) for finding in shown],
            "sources": [asdict(source) for source in report.sources],
            "problems": report.problems,
            "next_step": "Assess advisory findings and resolve verification gaps within the stated audit scope.",
        },
        indent=2,
    )


def render_text(report: AuditReport, limit: int | None) -> str:
    shown = report.findings[:limit]
    lines = ["Dependency audit", TEXT_SCOPE, *_source_sections(report, shown)]
    omitted = len(report.findings) - len(shown)
    if omitted:
        lines.append(f"... {omitted} findings omitted; raise --max or remove --max to see them all")
    lines.extend(f"verify: {problem}" for problem in report.problems)
    if not report.verification_failed and not report.findings:
        lines.append("No known advisory matches; not proof of security.")
    lines.append("summary: " + ", ".join(f"{count} {name.replace('_', ' ')}" for name, count in report.counts.items()))
    lines.append("verification: " + ("incomplete" if report.verification_failed else "complete"))
    return "\n".join(lines)


def _finding_line(finding: DependencyFinding) -> str:
    details = [finding.advisory_id]
    if finding.aliases:
        details.append("aliases: " + ", ".join(finding.aliases))
    details.append("fixed releases: " + (", ".join(finding.fixed_versions) or "not reported"))
    return "    - " + "; ".join(details)


def _source_sections(report: AuditReport, shown: tuple[DependencyFinding, ...]) -> list[str]:
    packages: Counter[tuple[str, str]] = Counter()
    for source in report.sources:
        packages[source.path, source.source_type] += source.package_count
    by_source: dict[tuple[str, str], list[DependencyFinding]] = {}
    for finding in report.findings:
        by_source.setdefault((finding.source_path, finding.source_type), []).append(finding)
    shown_by_source: dict[tuple[str, str], list[DependencyFinding]] = {}
    for finding in shown:
        shown_by_source.setdefault((finding.source_path, finding.source_type), []).append(finding)
    lines: list[str] = []
    for source_key, package_count in (dict.fromkeys(by_source, 0) | dict(packages)).items():
        path, source_type = source_key
        source_findings = by_source.get(source_key, [])
        lines += [
            "",
            f"{path} ({source_type})",
            f"  {counted(package_count, 'package')}; {counted(len(source_findings), 'advisory record')}",
            *_package_sections(source_findings, shown_by_source.get(source_key, [])),
        ]
    return lines


def _package_sections(all_findings: list[DependencyFinding], shown: list[DependencyFinding]) -> list[str]:
    records = Counter((finding.ecosystem, finding.package, finding.version) for finding in all_findings)
    groups: dict[tuple[str, str, str], list[DependencyFinding]] = {identity: [] for identity in records}
    for finding in shown:
        groups[finding.ecosystem, finding.package, finding.version].append(finding)
    lines: list[str] = []
    for (ecosystem, package, version), findings in groups.items():
        lines += [
            f"  {ecosystem} {package}@{version}; {counted(records[ecosystem, package, version], 'advisory record')}",
            *(_finding_line(finding) for finding in findings),
        ]
    return lines
