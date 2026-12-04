from pristine.imports.barrels import is_pure_barrel
from pristine.syntax.calls import calls_of
from pristine.syntax.parsing import all_nodes, parse_file
from pristine.syntax.python_calls import import_bindings


def test_native_lazy_imports_parse_without_rewriting_literals() -> None:
    source = (
        "lazy import json as data\n"
        "lazy from pathlib import Path as InputPath\n"
        'literal = """lazy import os\n'
        'lazy from os import path"""\n'
    )
    parsed = parse_file("orders.py", source, "python")
    statements = [
        node for node in parsed.root.named_children if node.type in {"import_statement", "import_from_statement"}
    ]
    literal = next(node for node in parsed.root.named_children if node.type == "assignment")
    assert parsed.root.has_error is False
    assert [(node.type, node.start_point) for node in statements] == [
        ("import_statement", (0, 5)),
        ("import_from_statement", (1, 5)),
    ]
    assert parsed.comments == []
    assert literal.text == b'literal = """lazy import os\nlazy from os import path"""'
    assert parsed.text == source


def test_traversal_helpers_accept_parsed_files_and_subtrees() -> None:
    parsed = parse_file("orders.py", "def send_order(order):\n    return print(order)\n", "python")
    expected_nodes = [
        "module",
        "function_definition",
        "identifier",
        "parameters",
        "identifier",
        "block",
        "return_statement",
        "call",
        "identifier",
        "argument_list",
        "identifier",
    ]
    assert [node.type for node in parsed.nodes] == expected_nodes
    assert [node.type for node in all_nodes(parsed)] == expected_nodes
    assert [node.type for node in all_nodes(parsed.nodes[1])] == expected_nodes[1:]
    assert [
        (node.type, callee, [argument.type for argument in arguments])
        for node, callee, arguments in calls_of(parsed, "call")
    ] == [("call", "print", ["identifier"])]


def test_import_bindings_limit_subtrees_and_preserve_import_order() -> None:
    source = (
        "import os as outside\n"
        "def load():\n"
        "    import requests as net\n"
        "    from subprocess import run as launch\n"
        "    import json as collision\n"
        "    import socket as collision\n"
        "    if enabled:\n"
        "        import pathlib as nested\n"
        "    import urllib.request\n"
        "import pathlib as outside\n"
    )
    parsed = parse_file("orders.py", source, "python")
    subtree = next(node for node in parsed.root.named_children if node.type == "function_definition")
    assert import_bindings(subtree) == {
        "net": "requests",
        "launch": "subprocess.run",
        "collision": "socket",
        "nested": "pathlib",
        "urllib": "urllib",
    }


def test_raise_lazy_from_is_not_corrupted_and_semicolon_lazy_import_parses() -> None:
    source = "def fail(lazy, err):\n    raise lazy from err\nx = 1; lazy import json\n"
    parsed = parse_file("orders.py", source, "python")
    assert parsed.root.has_error is False
    assert "raise lazy from err" in parsed.text
    assert import_bindings(parsed) == {"json": "json"}
    first = import_bindings(parsed)
    first["mutated"] = "bad"
    assert import_bindings(parsed) == {"json": "json"}


def test_is_pure_barrel_handles_empty_and_invalid_sources() -> None:
    assert is_pure_barrel("pkg/__init__.py", "   \n\t\n") is True
    assert is_pure_barrel("pkg/__init__.py", "def broken(:\n") is False
    assert is_pure_barrel("pkg/__init__.py", "x = '\x00'\n") is False
