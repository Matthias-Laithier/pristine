lazy import json

lazy from pristine.checks.registry import file_checks, path_checks

GROUP_ORDER = ("STR", "DEP", "SAFE", "TEST", "PROJ")
PROJECT_CHECKS = (
    ("PROJ-1", "Makefile Contract", "Root Makefile targets and component Makefile locations."),
    ("PROJ-2", "Verification Gates", "The complete gate includes the fast gate."),
    ("PROJ-3", "Static Analysis", "Supported formatter, lint, type-checker configuration and gate commands."),
    ("PROJ-4", "Reproducible Dependencies", "Supported lockfiles, frozen installs and runtime declarations."),
)


def check_order(entry: dict[str, str]) -> tuple[int, int]:
    prefix, _, number = entry["check_id"].partition("-")
    return GROUP_ORDER.index(prefix), int(number)


def check_entries() -> list[dict[str, str]]:
    entries = [
        {"check_id": check.check_id, "title": check.title, "checked_by": "check", "summary": check.summary}
        for check in (*file_checks(), *path_checks())
    ]
    entries.extend(
        {"check_id": check_id, "title": title, "checked_by": "project", "summary": summary}
        for check_id, title, summary in PROJECT_CHECKS
    )
    return sorted(entries, key=check_order)


def matches_selector(check_id: str, selector: str) -> bool:
    normalized = selector.upper()
    return check_id == normalized or check_id.startswith(f"{normalized}-")


def select_entries(filters: list[str]) -> tuple[list[dict[str, str]], list[str]]:
    entries = check_entries()
    if not filters:
        return entries, []
    normalized = [(item, item.upper(), f"{item.upper()}-") for item in filters]
    unknown = [
        item
        for item, exact, prefix in normalized
        if not any(entry["check_id"] == exact or entry["check_id"].startswith(prefix) for entry in entries)
    ]
    matched = [
        entry
        for entry in entries
        if any(entry["check_id"] == exact or entry["check_id"].startswith(prefix) for _, exact, prefix in normalized)
    ]
    return matched, unknown


def render_checks_json(entries: list[dict[str, str]] | None = None) -> str:
    return json.dumps(check_entries() if entries is None else entries, indent=2)


def render_checks_text(entries: list[dict[str, str]] | None = None) -> str:
    selected = check_entries() if entries is None else entries
    return "\n".join(
        f"{entry['check_id']} {entry['title']} ({entry['checked_by']}): {entry['summary']}" for entry in selected
    )
