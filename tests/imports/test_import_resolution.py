import json
import time
from pathlib import Path

import pytest

from pristine.imports.edges import SourceFile
from pristine.imports.python_modules import ModuleIndex, PythonModule
from pristine.imports.python_statements import PythonImport
from pristine.imports.repository.files import repository_files
from pristine.imports.repository.session import import_graph_session
from pristine.imports.script_imports.edges import read_script_edges
from pristine.imports.script_imports.specifiers import script_external_imports
from pristine.imports.script_imports.tsconfig import TsConfigLookup, alias_targets, find_ts_config
from tests.conftest import run_git


def test_python_module_index_deduplicates_targets() -> None:
    importer = PythonModule("app.py", "app", "")
    helper = PythonModule("pkg/helper.py", "pkg.helper", "")
    index = ModuleIndex([importer, helper])
    statement = PythonImport(1, 0, "pkg.helper", ("first", "second", "third"))
    assert index.targets(importer, statement) == ["pkg/helper.py"]


def test_repository_files_cache_is_scoped_to_graph_session(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    run_git(tmp_path, "init", "--quiet")
    (tmp_path / "a.py").write_text("x = 1\n", encoding="utf-8")
    monkeypatch.chdir(tmp_path)
    cwd = tmp_path.resolve().as_posix()
    with import_graph_session():
        assert repository_files(tmp_path, cwd) == ("a.py",)
        (tmp_path / "b.py").write_text("y = 2\n", encoding="utf-8")
        assert repository_files(tmp_path, cwd) == ("a.py",)
    assert repository_files(tmp_path, cwd) == ("a.py", "b.py")


def test_script_external_imports_handles_type_only_and_avoids_cross_statement_and_backtracking() -> None:
    sample = (
        "export default x\n"
        'import type { Foo } from "react"\n'
        'import { type A, type B } from "type-only-pkg"\n'
        'export { type C } from "type-only-reexport"\n'
        'import { type A, B } from "mixed-pkg"\n'
        'import type from "default-type-pkg"\n'
        'import { type as myType } from "aliased-type-pkg"\n'
    )
    runtime = [spec for spec, _ in script_external_imports(sample, runtime_only=True)]
    assert runtime == ["mixed-pkg", "default-type-pkg", "aliased-type-pkg"]
    all_specs = [spec for spec, _ in script_external_imports(sample, runtime_only=False)]
    assert "react" in all_specs and "type-only-pkg" in all_specs
    many_exports = "export const a = 1\n" * 4000
    started = time.monotonic()
    assert script_external_imports(many_exports) == []
    assert time.monotonic() - started < 1.0


def _write_tsconfig_fixture(root: Path) -> None:
    (root / "tsconfig.base.json").write_text(
        json.dumps({"compilerOptions": {"paths": {"@old/*": ["legacy/*"]}}}), encoding="utf-8"
    )
    paths = {"*": ["fallback/*"], "@/*": ["src/*"], "@/ui/*": ["src/design/*"], "@/ui/btn": ["src/special/button"]}
    (root / "tsconfig.json").write_text(
        json.dumps({"extends": "./tsconfig.base.json", "compilerOptions": {"paths": paths}}), encoding="utf-8"
    )
    (root / "src" / "a" / "b").mkdir(parents=True)


def test_tsconfig_paths_replace_inherited_and_match_exact_before_longest_prefix(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    _write_tsconfig_fixture(tmp_path)
    monkeypatch.chdir(tmp_path)
    config = find_ts_config(str(tmp_path))
    assert config is not None
    assert list(alias_targets("@old/foo", config)) == ["fallback/@old/foo"]
    assert next(alias_targets("@/ui/btn", config)) == "src/special/button"
    assert next(alias_targets("@/ui/card", config)) == "src/design/card"
    assert TsConfigLookup().find(str(tmp_path / "src" / "a" / "b")) == config
    edges = read_script_edges(
        [
            SourceFile("src/app.ts", 'import b from "@/ui/btn"\n'),
            SourceFile("src/special/button.ts", "export default 1\n"),
        ]
    )
    assert [(edge.source, edge.target) for edge in edges] == [("src/app.ts", "src/special/button.ts")]
