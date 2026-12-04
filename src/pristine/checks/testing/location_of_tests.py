import os
from pathlib import PurePosixPath

from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import PYTEST_CONFTEST, is_test_file, is_test_folder
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import LANGUAGE_BY_SUFFIX

CHECK_ID = "TEST-2"
SOURCE_SIBLING_TEST_FOLDERS = frozenset({"test", "tests"})
PYTEST_ROOT_MARKERS = ("pyproject.toml", "setup.py", "setup.cfg", "pytest.ini", "tox.ini", ".git")
MOVE_HINT = "move it into the component's tests/ folder, mirroring the source layout"


def placement_finding(path: str, severity: Severity, problem: str) -> Finding:
    return Finding(path, 1, CHECK_ID, severity, f"{problem}; {MOVE_HINT}")


def sits_in_source_tree(folders: tuple[str, ...], test_folder: int) -> bool:
    enclosing = [name.lower() for name in folders[:test_folder]]
    if "src" not in enclosing:
        return False
    return not (enclosing[-1] == "src" and folders[test_folder].lower() in SOURCE_SIBLING_TEST_FOLDERS)


def location_finding(path: str) -> Finding | None:
    slash = path.rfind("/")
    name = path[slash + 1 :]
    dot = name.rfind(".")
    if dot <= 0 or name[dot:].lower() not in LANGUAGE_BY_SUFFIX:
        return None
    file_path = PurePosixPath(path)
    folders = file_path.parts[:-1]
    if any(folder.startswith(".") or folder.lower() == "scripts" for folder in folders):
        return None
    test_folder = next((index for index, folder in enumerate(folders) if is_test_folder(folder)), None)
    if name == PYTEST_CONFTEST:
        is_root = test_folder is not None or any(os.path.exists(file_path.parent / m) for m in PYTEST_ROOT_MARKERS)
        return (
            None
            if is_root
            else placement_finding(
                path, Severity.WARNING, "conftest.py sits outside tests/ and is no pytest root conftest"
            )
        )
    if not is_test_file(file_path):
        return None
    if test_folder is None:
        return placement_finding(path, Severity.ERROR, "test file sits beside source, outside any tests/ folder")
    return (
        placement_finding(path, Severity.WARNING, f"test folder '{folders[test_folder]}' sits inside src/")
        if sits_in_source_tree(folders, test_folder)
        else None
    )


def check_test_location(paths: list[str]) -> list[Finding]:
    return [finding for path in paths if (finding := location_finding(path)) is not None]


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Test Placement",
    summary="Python, JavaScript/JSX and TypeScript/TSX test files outside a dedicated test folder such as tests/, test/, or spec/.",
    run=check_test_location,
)
