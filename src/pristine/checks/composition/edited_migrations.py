import re
from pathlib import Path, PurePath

from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path, is_vendored
from pristine.reports.findings import Finding, Severity
from pristine.services.git import edited_since_default_branch, repository_root

CHECK_ID = "SAFE-12"
MIGRATIONS_FOLDER = "migrations"
ALEMBIC_FOLDERS = (("alembic", "versions"), ("migrations", "versions"))
NUMBERED_MIGRATION = re.compile(r"\d+_\w+\.py|\d+[_.-].*\.sql")
PRISMA_MIGRATION_FOLDER = re.compile(r"\d+_.+")
MESSAGE = (
    "migration already merged on the default branch was edited; environments that ran it keep the old schema. "
    "Restore it and ship the change as a new migration"
)


def is_migration(path: PurePath) -> bool:
    is_alembic = path.suffix == ".py" and path.name != "__init__.py" and path.parts[-3:-1] in ALEMBIC_FOLDERS
    is_numbered = path.parent.name == MIGRATIONS_FOLDER and NUMBERED_MIGRATION.fullmatch(path.name) is not None
    is_prisma = (
        path.name == "migration.sql"
        and path.parent.parent.name == MIGRATIONS_FOLDER
        and PRISMA_MIGRATION_FOLDER.fullmatch(path.parent.name) is not None
    )
    return (is_alembic or is_numbered or is_prisma) and not (is_test_path(path) or is_vendored(path))


def _may_be_migration(path: str) -> bool:
    return path.endswith((".py", ".sql")) and (MIGRATIONS_FOLDER in path or "versions" in path)


def check_edited_migrations(paths: list[str]) -> list[Finding]:
    migrations = {
        path: Path(path).resolve() for path in paths if _may_be_migration(path) and is_migration(PurePath(path))
    }
    if not migrations:
        return []
    roots = {folder: repository_root(folder) for folder in {location.parent for location in migrations.values()}}
    by_root: dict[Path, list[str]] = {}
    for location in migrations.values():
        if (root := roots[location.parent]) is not None:
            by_root.setdefault(root, []).append(location.relative_to(root).as_posix())
    edited = {root: edited_since_default_branch(root, rel_paths) for root, rel_paths in by_root.items()}
    return [
        Finding(path, 1, CHECK_ID, Severity.ERROR, MESSAGE)
        for path, location in migrations.items()
        if (root := roots[location.parent]) is not None
        and (names := edited.get(root)) is not None
        and location.relative_to(root).as_posix() in names
    ]


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Changes to Merged Migrations",
    summary=(
        "Migration files (Alembic versions/, Django and SQL numbered migrations/, Prisma "
        "migration.sql) that exist on the origin default branch and whose content differs from it in the working "
        "tree or on the current branch; whitespace-only edits and unknown git state are not reported."
    ),
    run=check_edited_migrations,
)
