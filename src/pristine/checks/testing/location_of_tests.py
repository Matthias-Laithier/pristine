import os
from pathlib import PurePosixPath

from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import JEST_TEST_FOLDER, PYTEST_CONFTEST, TEST_FILE_NAME, is_test_folder
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import LANGUAGE_BY_SUFFIX

CHECK_ID = "TEST-2"
SOURCE_SIBLING_TEST_FOLDERS = frozenset({"test", "tests"})
PYTEST_ROOT_MARKERS = ("pyproject.toml", "setup.py", "setup.cfg", "pytest.ini", "tox.ini", ".git")
MOVE_HINT = "move it into the component's tests/ folder, mirroring the source layout"
CONFTEST_MESSAGE = "conftest.py sits outside tests/ and is no pytest root conftest"

type _Placement = tuple[bool, bool, str | None] | None


def placement_finding(path: str, severity: Severity, problem: str) -> Finding:
    return Finding(path, 1, CHECK_ID, severity, f"{problem}; {MOVE_HINT}")


def sits_in_source_tree(folders: tuple[str, ...], test_folder: int) -> bool:
    enclosing = [name.lower() for name in folders[:test_folder]]
    if "src" not in enclosing:
        return False
    return not (enclosing[-1] == "src" and folders[test_folder].lower() in SOURCE_SIBLING_TEST_FOLDERS)


def _directory_placement(directory: str) -> _Placement:
    folders = tuple(p for p in directory.split("/") if p and p != ".")
    if any(folder.startswith(".") or folder.lower() == "scripts" for folder in folders):
        return None
    first = next((index for index, folder in enumerate(folders) if is_test_folder(folder)), None)
    misplaced = folders[first] if first is not None and sits_in_source_tree(folders, first) else None
    return first is not None, JEST_TEST_FOLDER in folders, misplaced


def location_finding(path: str, directories: dict[str, _Placement] | None = None) -> Finding | None:
    slash = path.rfind("/")
    name = path[slash + 1 :]
    dot = name.rfind(".")
    candidate = name == PYTEST_CONFTEST or JEST_TEST_FOLDER in path or TEST_FILE_NAME.fullmatch(name) is not None
    if not candidate or dot <= 0 or name[dot:].lower() not in LANGUAGE_BY_SUFFIX:
        return None
    directory = path[:slash] if slash > 0 else "/" if slash == 0 else ""
    if directories is None:
        directories = {}
    if directory not in directories:
        directories[directory] = _directory_placement(directory)
    if (placement := directories[directory]) is None:
        return None
    has_test_folder, in_jest, misplaced = placement
    if name == PYTEST_CONFTEST:
        is_root = has_test_folder or any(os.path.exists(PurePosixPath(directory) / m) for m in PYTEST_ROOT_MARKERS)
        return None if is_root else placement_finding(path, Severity.WARNING, CONFTEST_MESSAGE)
    if not in_jest and TEST_FILE_NAME.fullmatch(name) is None:
        return None
    if not has_test_folder:
        return placement_finding(path, Severity.ERROR, "test file sits beside source, outside any tests/ folder")
    return (
        placement_finding(path, Severity.WARNING, f"test folder '{misplaced}' sits inside src/")
        if misplaced is not None
        else None
    )


def check_test_location(paths: list[str]) -> list[Finding]:
    directories: dict[str, _Placement] = {}
    return [finding for path in paths if (finding := location_finding(path, directories)) is not None]


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Test Placement",
    summary="Python, JavaScript/JSX and TypeScript/TSX test files outside a dedicated test folder such as tests/, test/, or spec/.",
    run=check_test_location,
)
