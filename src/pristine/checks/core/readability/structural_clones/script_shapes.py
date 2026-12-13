import hashlib

from pristine.checks.core.readability.function_clones.bodies import long_script_bodies
from pristine.checks.core.readability.function_clones.script_shapes import (
    IGNORED,
    SCRIPT_FUNCTIONS,
    ShapeTable,
    serialize_body,
    table_for,
)
from pristine.checks.core.readability.structural_clones.records import ScopeCounter, encode_record
from pristine.checks.core.readability.structural_clones.script_scope import (
    NESTED_FUNCTIONS,
    ScriptScope,
    collect_block_lexical_locals,
    collect_for_loop_locals,
    collect_function_locals,
    collect_pattern_names,
    extract_params,
    node_bytes,
    qualifies_script_complexity,
)
from pristine.syntax.nodes import ParsedFile, SyntaxNode
from pristine.syntax.parsing import function_name, line_of

JSX_ELEMENT_KINDS = frozenset({"jsx_opening_element", "jsx_closing_element", "jsx_self_closing_element"})
FOR_LOOP_KINDS = frozenset({"for_statement", "for_in_statement"})


class _Emitter:
    __slots__ = ("content", "counter", "out", "seen", "used")

    def __init__(self, content: bytes, header: str) -> None:
        self.content = content
        self.counter = ScopeCounter()
        self.out = [header]
        self.used: list[str] = []
        self.seen: set[str] = set()

    def _emit_identifier(self, node: SyntaxNode, scope: ScriptScope | None) -> None:
        raw = node_bytes(node, self.content)
        slot = None if scope is None else scope.resolve(raw, self.used, self.seen)
        self.out.append(f"V:{slot}" if slot is not None else f"F:{raw}")

    def _emit_shorthand(self, node: SyntaxNode, pair_kind: str, scope: ScriptScope | None) -> None:
        raw = node_bytes(node, self.content)
        slot = None if scope is None else scope.resolve(raw, self.used, self.seen)
        val = f"V:{slot}" if slot is not None else f"F:{raw}"
        self.out.extend((f"({pair_kind}", f"(property_identifier:{raw})", "(:::)", val, ")"))

    def _emit_children(self, node: SyntaxNode, scope: ScriptScope | None) -> None:
        for child in node.children:
            if child.type not in IGNORED:
                self.emit(child, scope)

    def _emit_jsx(self, node: SyntaxNode, scope: ScriptScope | None) -> None:
        name_node = node.child_by_field_name("name")
        self.out.append(f"({node.type}")
        for child in node.children:
            if child.type in IGNORED:
                continue
            if name_node is not None and child.id == name_node.id:
                self.out.append(f"(jsx_tag:{node_bytes(child, self.content)})")
            else:
                self.emit(child, scope)
        self.out.append(")")

    def _emit_catch(self, node: SyntaxNode, scope: ScriptScope | None) -> None:
        bound = frozenset(collect_pattern_names(node.child_by_field_name("parameter"), self.content))
        child_scope = ScriptScope(self.counter.next_id(), {}, bound, scope)
        self.out.append("(catch_clause")
        self._emit_children(node, child_scope)
        self.out.append(")")

    def _emit_for_loop(self, node: SyntaxNode, scope: ScriptScope | None) -> None:
        bound = collect_for_loop_locals(node, self.content)
        loop_scope = ScriptScope(self.counter.next_id(), {}, bound, scope) if bound else scope
        self.out.append(f"({node.type}")
        self._emit_children(node, loop_scope)
        self.out.append(")")

    def _emit_nested_function(self, node: SyntaxNode, scope: ScriptScope | None) -> None:
        param_names, header = extract_params(node, self.content)
        body = node.child_by_field_name("body")
        scope_id = self.counter.next_id()
        params = {name: f"S{scope_id}:p{idx}" for idx, name in enumerate(param_names)}
        locals_pool: frozenset[str] = collect_function_locals(body, self.content) if body is not None else frozenset()
        child_scope = ScriptScope(scope_id, params, frozenset(locals_pool - params.keys()), scope)
        self.out.append(f"({node.type}:{header}")
        if (name := node.child_by_field_name("name")) is not None and name.type == "identifier":
            self._emit_identifier(name, scope)
        if body is not None:
            self.emit(body, child_scope, is_root_block=True)
        self.out.append(")")

    def _emit_class(self, node: SyntaxNode, scope: ScriptScope | None) -> None:
        self.out.append(f"({node.type}")
        name = node.child_by_field_name("name")
        if name is not None and name.type == "identifier":
            self._emit_identifier(name, scope)
        for child in node.children:
            if child.type not in IGNORED and (name is None or child.id != name.id):
                self.emit(child, None)
        self.out.append(")")

    def _emit_block(self, node: SyntaxNode, scope: ScriptScope) -> None:
        block_locals = collect_block_lexical_locals(node, self.content)
        block_scope = ScriptScope(self.counter.next_id(), {}, block_locals, scope) if block_locals else scope
        self.out.append("(statement_block")
        self._emit_children(node, block_scope)
        self.out.append(")")

    def _emit_special(self, node: SyntaxNode, scope: ScriptScope | None, *, is_root_block: bool) -> bool:
        kind = node.type
        if kind == "identifier":
            self._emit_identifier(node, scope)
        elif kind in {"shorthand_property_identifier", "shorthand_property_identifier_pattern"}:
            self._emit_shorthand(node, "pair" if kind == "shorthand_property_identifier" else "pair_pattern", scope)
        elif kind in JSX_ELEMENT_KINDS:
            self._emit_jsx(node, scope)
        elif kind == "catch_clause":
            self._emit_catch(node, scope)
        elif kind in FOR_LOOP_KINDS:
            self._emit_for_loop(node, scope)
        elif kind in NESTED_FUNCTIONS:
            self._emit_nested_function(node, scope)
        elif kind in {"class_declaration", "class"}:
            self._emit_class(node, scope)
        elif kind == "statement_block" and not is_root_block and scope is not None:
            self._emit_block(node, scope)
        else:
            return False
        return True

    def emit(self, node: SyntaxNode, scope: ScriptScope | None, *, is_root_block: bool = False) -> None:
        if self._emit_special(node, scope, is_root_block=is_root_block):
            return
        children = [child for child in node.children if child.type not in IGNORED] if node.child_count else []
        if not children:
            self.out.append(f"({node.type}:{node_bytes(node, self.content)})")
            return
        self.out.append(f"({node.type}")
        for child in children:
            self.emit(child, scope)
        self.out.append(")")


def _record_for(
    fn: SyntaxNode, body: SyntaxNode, content: bytes, table: ShapeTable, memo: dict[int, bytes]
) -> tuple[int, str] | None:
    if not qualifies_script_complexity(body):
        return None
    param_names, header = extract_params(fn, content)
    emitter = _Emitter(content, header)
    scope_id = emitter.counter.next_id()
    params = {name: f"S{scope_id}:p{idx}" for idx, name in enumerate(param_names)}
    locals_pool = frozenset(collect_function_locals(body, content) - params.keys())
    scope = ScriptScope(scope_id, params, locals_pool, None)
    try:
        emitter.emit(body, scope, is_root_block=True)
    except RecursionError:
        return None
    structural_hash = hashlib.sha256("\x00".join(emitter.out).encode()).hexdigest()
    exact_hash = hashlib.sha256(serialize_body(body, content, table, memo)).hexdigest()
    return encode_record(line_of(fn), structural_hash, exact_hash, function_name(fn), tuple(emitter.used))


def script_structural_from_functions(
    functions: list[SyntaxNode], language: str, content: bytes, *, full_count: bool = False
) -> tuple[tuple[int, str], ...]:
    table = table_for(language)
    longs = long_script_bodies(functions, table, full_count=full_count)
    if not longs:
        return ()
    if len(longs) > 1:
        longs.sort(key=lambda pair: (pair[0].start_byte, -pair[0].end_byte))
    memo: dict[int, bytes] = {}
    records = [_record_for(fn, body, content, table, memo) for fn, body in longs]
    return tuple(record for record in records if record is not None)


def script_structural_records(parsed: ParsedFile, source_bytes: bytes | None = None) -> tuple[tuple[int, str], ...]:
    by_type = parsed.nodes_by_type
    groups = [found for kind in SCRIPT_FUNCTIONS if (found := by_type.get(kind)) is not None]
    if not groups:
        return ()
    functions = groups[0] if len(groups) == 1 else [fn for group in groups for fn in group]
    content = parsed.text.encode() if source_bytes is None else source_bytes
    return script_structural_from_functions(
        functions, parsed.language, content, full_count="generator_function" in by_type
    )
