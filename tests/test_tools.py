import io
import tarfile
from pathlib import Path

import pytest

from tools.fetch_grammars import GrammarPin, extract_pin, is_vendor_ready, manifest_digest, safe_relative_member
from tools.sync_rules import generate_registry, rule_id_from_path, rule_sort_key


def _make_tgz(entries: dict[str, bytes]) -> bytes:
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as tf:
        for name, data in entries.items():
            info = tarfile.TarInfo(name=name)
            info.size = len(data)
            tf.addfile(info, io.BytesIO(data))
    return buf.getvalue()


def test_fetch_grammars_rejects_traversal_and_extracts_allowed_files(tmp_path: Path) -> None:
    pin = GrammarPin(
        crate="tree-sitter-demo",
        version="1.0.0",
        sha256="0" * 64,
        dest_dir="demo",
        prefixes=("src/", "LICENSE"),
    )
    assert safe_relative_member("tree-sitter-demo-1.0.0/src/parser.c", "tree-sitter-demo-1.0.0", pin.prefixes) == Path(
        "src/parser.c"
    )
    assert safe_relative_member("tree-sitter-demo-1.0.0/README.md", "tree-sitter-demo-1.0.0", pin.prefixes) is None
    with pytest.raises(RuntimeError, match="unsafe archive member path"):
        safe_relative_member("tree-sitter-demo-1.0.0/src/../../etc/passwd", "tree-sitter-demo-1.0.0", pin.prefixes)

    archive = _make_tgz(
        {
            "tree-sitter-demo-1.0.0/src/parser.c": b"int ok(void) { return 0; }\n",
            "tree-sitter-demo-1.0.0/README.md": b"ignored\n",
        }
    )
    extract_pin(pin, archive, tmp_path)
    assert (tmp_path / "demo" / "src" / "parser.c").read_bytes() == b"int ok(void) { return 0; }\n"
    assert not (tmp_path / "demo" / "README.md").exists()
    assert not is_vendor_ready(tmp_path)
    assert len(manifest_digest()) == 64


def test_sync_rules_discovers_and_orders_rules(tmp_path: Path) -> None:
    (tmp_path / "safe_2_demo.blood").write_text("pub fn path_spec() {}\n", encoding="utf-8")
    (tmp_path / "str_1_demo.blood").write_text("pub fn file_check() {}\n", encoding="utf-8")
    (tmp_path / "proj_1_demo.blood").write_text("pub fn project_spec() {}\n", encoding="utf-8")

    assert rule_id_from_path(tmp_path / "str_1_demo.blood") == "STR-1"
    assert rule_sort_key(tmp_path / "str_1_demo.blood") < rule_sort_key(tmp_path / "safe_2_demo.blood")

    rendered = generate_registry(tmp_path)
    assert "pristine.checks.rules.str_1_demo.file_check()" in rendered
    assert '        "SAFE-2" => pristine.checks.rules.safe_2_demo.run_path(ctx)' in rendered
    assert '        "PROJ-1" => pristine.checks.rules.proj_1_demo.run_project(proj)' in rendered
