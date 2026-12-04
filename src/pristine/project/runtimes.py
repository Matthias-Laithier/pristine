from dataclasses import dataclass

from pristine.project.repository.loading import Project
from pristine.project.repository.tools import Ecosystem
from pristine.reports.findings import Finding, Severity

CHECK_ID = "PROJ-4"


@dataclass(frozen=True)
class RuntimePin:
    ecosystem: Ecosystem
    runtime: str
    version_files: tuple[str, ...]
    manifest_field: str


RUNTIME_PINS = (
    RuntimePin(Ecosystem.PYTHON, "Python", (".python-version",), "requires-python"),
    RuntimePin(Ecosystem.JAVASCRIPT, "Node.js", (".nvmrc", ".node-version"), "engines.node"),
)


def unpinned(project: Project, pin: RuntimePin) -> list[Finding]:
    manifest = project.root_manifest(pin.ecosystem)
    if manifest is None or manifest.pins_runtime or not project.entries.isdisjoint(pin.version_files):
        return []
    locations = f"set {pin.manifest_field} in {manifest.path}"
    if pin.version_files:
        locations = f"{locations} or add one of {', '.join(pin.version_files)}"
    return [
        Finding(
            project.shown(manifest.path),
            1,
            CHECK_ID,
            Severity.WARNING,
            f"the {pin.runtime} version is not pinned; {locations}",
        )
    ]


def unpinned_runtimes(project: Project) -> list[Finding]:
    return [finding for pin in RUNTIME_PINS for finding in unpinned(project, pin)]


CHECKS = (unpinned_runtimes,)
