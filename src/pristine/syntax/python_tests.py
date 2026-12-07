lazy from tree_sitter import Node

from pristine.files.path_roles import PYTEST_CONFTEST
from pristine.syntax.parsing import ParsedFile, node_text, typed_nodes

TEST_PREFIXES = {"function_definition": "test", "class_definition": "Test"}


def is_test_definition(node: Node) -> bool:
    prefix = TEST_PREFIXES.get(node.type)
    if prefix is None:
        return False
    return (node_text(node.child_by_field_name("name")) or "").startswith(prefix)


def defines_tests(source: Node | ParsedFile) -> bool:
    return any(is_test_definition(node) for node in typed_nodes(source, *TEST_PREFIXES))


def _compute_is_python_test_module(parsed: ParsedFile) -> bool:
    if parsed.language != "python" or not parsed.is_test:
        return False
    return parsed.pure_path.name == PYTEST_CONFTEST or defines_tests(parsed)


def is_python_test_module(parsed: ParsedFile) -> bool:
    return parsed.shared(bool, _compute_is_python_test_module)
