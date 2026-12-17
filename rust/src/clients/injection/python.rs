//! Python injected-client detection (typed parameters, class attributes, and
//! receiver stores).

use std::sync::LazyLock;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::clients::injection::matching::{InjectedClient, RECEIVER, called_injections, dotted_path};
use crate::clients::libraries::PYTHON_ENTRY_POINTS;
use crate::clients::libraries::python_entry_prefixes;
use crate::clients::syntax::{
    CLASS_KIND, ancestors, enclosing_functions, import_bindings, is_method, named_children, node_text, own_nodes,
    qualified_callee, receiver_name, typed_nodes,
};
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of};

pub const PARAMETER_KINDS: &[&str] = &["typed_parameter", "typed_default_parameter"];
pub const WRAPPER_KINDS: &[&str] = &[
    "type",
    "binary_operator",
    "union_type",
    "parenthesized_expression",
    "type_parameter",
    "type_parameters",
];
pub const GENERIC_KIND: &str = "generic_type";
pub const OPTIONAL_OR_UNION: &[&str] = &["typing.Optional", "typing.Union"];
pub const CLASS_STOP: &[&str] = &[CLASS_KIND];

static NESTED_SCOPES: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut scopes: Vec<&'static str> = FUNCTION_KINDS.to_vec();
    scopes.push(CLASS_KIND);
    scopes
});

pub struct PythonInjections {
    bindings: FxHashMap<String, String>,
    has_candidates: bool,
}

impl PythonInjections {
    pub fn new(parsed: &ParsedFile) -> Self {
        let bindings = import_bindings(parsed);
        let prefixes = python_entry_prefixes();
        let has_candidates = bindings.values().any(|value| prefixes.contains(value));
        Self {
            bindings,
            has_candidates,
        }
    }

    fn generic_args<'t>(&self, parsed: &ParsedFile, node: Node<'t>) -> Option<Vec<Node<'t>>> {
        if node.kind() == GENERIC_KIND && node.named_child_count() > 0 {
            let mut children = named_children(node);
            let head = qualified_callee(node_text(parsed, children[0]), &self.bindings).unwrap_or_default();
            return OPTIONAL_OR_UNION
                .contains(&head.as_str())
                .then(|| children.split_off(1));
        }
        if node.kind() == "subscript" {
            let head = node
                .child_by_field_name("value")
                .map(|value| qualified_callee(node_text(parsed, value), &self.bindings).unwrap_or_default())
                .unwrap_or_default();
            if OPTIONAL_OR_UNION.contains(&head.as_str()) {
                let mut cursor = node.walk();
                return Some(node.children_by_field_name("subscript", &mut cursor).collect());
            }
        }
        None
    }

    pub fn members<'t>(&self, parsed: &ParsedFile, annotation: Node<'t>) -> Vec<Node<'t>> {
        let mut found = Vec::new();
        let mut pending = vec![annotation];
        while let Some(current) = pending.pop() {
            if WRAPPER_KINDS.contains(&current.kind()) {
                let mut children = named_children(current);
                children.reverse();
                pending.extend(children);
            } else if let Some(children) = self.generic_args(parsed, current) {
                pending.extend(children.into_iter().rev());
            } else {
                found.push(current);
            }
        }
        found
    }

    pub fn entry_point(&self, parsed: &ParsedFile, annotation: Option<Node<'_>>) -> Option<String> {
        let annotation = annotation?;
        let entry_points = &*PYTHON_ENTRY_POINTS;
        self.members(parsed, annotation)
            .into_iter()
            .filter_map(|member| qualified_callee(node_text(parsed, member), &self.bindings))
            .find(|name| entry_points.contains(name.as_str()))
    }

    pub fn parameters<'t>(&self, parsed: &'t ParsedFile, parameter: Node<'t>) -> Vec<InjectedClient<'t>> {
        let Some(entry_point) = self.entry_point(parsed, parameter.child_by_field_name("type")) else {
            return Vec::new();
        };
        let name = parameter
            .child_by_field_name("name")
            .or_else(|| named_children(parameter).into_iter().next());
        let Some(function) = parameter.parent().and_then(|parent| parent.parent()) else {
            return Vec::new();
        };
        let Some(name) = name else {
            return Vec::new();
        };
        if name.kind() != "identifier" {
            return Vec::new();
        }
        let parameter_name = node_text(parsed, name).to_string();
        let line = line_of(parameter);
        let mut found = vec![InjectedClient {
            scope: function,
            path: vec![parameter_name.clone()],
            entry_point: entry_point.clone(),
            line,
        }];
        for (owner, attribute, value) in receiver_stores(parsed, function) {
            if value.is_some_and(|value| node_text(parsed, value) == parameter_name) {
                found.push(InjectedClient {
                    scope: owner,
                    path: vec![RECEIVER.to_string(), attribute],
                    entry_point: entry_point.clone(),
                    line,
                });
            }
        }
        found
    }

    pub fn attributes<'t>(&self, parsed: &'t ParsedFile, assignment: Node<'t>) -> Vec<InjectedClient<'t>> {
        let Some(entry_point) = self.entry_point(parsed, assignment.child_by_field_name("type")) else {
            return Vec::new();
        };
        match attribute_target(parsed, assignment) {
            Some((owner, attribute)) => vec![InjectedClient {
                scope: owner,
                path: vec![RECEIVER.to_string(), attribute],
                entry_point,
                line: line_of(assignment),
            }],
            None => Vec::new(),
        }
    }

    pub fn injections<'t>(&self, parsed: &'t ParsedFile) -> Vec<InjectedClient<'t>> {
        if !self.has_candidates {
            return Vec::new();
        }
        let mut kinds: Vec<&str> = PARAMETER_KINDS.to_vec();
        kinds.push("assignment");
        let mut found = Vec::new();
        for node in typed_nodes(parsed, &kinds) {
            if PARAMETER_KINDS.contains(&node.kind()) {
                found.extend(self.parameters(parsed, node));
            } else {
                found.extend(self.attributes(parsed, node));
            }
        }
        found
    }
}

pub fn owning_class(node: Node<'_>) -> Option<Node<'_>> {
    ancestors(node)
        .into_iter()
        .find(|ancestor| ancestor.kind() == CLASS_KIND)
}

pub fn receiver_attribute(parsed: &ParsedFile, target: Option<Node<'_>>, function: Node<'_>) -> Option<String> {
    let target = target?;
    let receiver = target.child_by_field_name("object");
    if target.kind() != "attribute" || receiver.is_none() {
        return None;
    }
    let receiver = receiver?;
    if node_text(parsed, receiver) != receiver_name(parsed, function).unwrap_or_default() {
        return None;
    }
    target
        .child_by_field_name("attribute")
        .map(|attribute| node_text(parsed, attribute).to_string())
}

pub fn receiver_stores<'t>(parsed: &'t ParsedFile, function: Node<'t>) -> Vec<(Node<'t>, String, Option<Node<'t>>)> {
    let owner = if is_method(function) {
        owning_class(function)
    } else {
        None
    };
    let Some(owner) = owner else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for assignment in own_nodes(parsed, function, &NESTED_SCOPES) {
        if assignment.kind() != "assignment" {
            continue;
        }
        let attribute = receiver_attribute(parsed, assignment.child_by_field_name("left"), function);
        if let Some(attribute) = attribute {
            out.push((owner, attribute, assignment.child_by_field_name("right")));
        }
    }
    out
}

pub fn attribute_target<'t>(parsed: &ParsedFile, assignment: Node<'t>) -> Option<(Node<'t>, String)> {
    let left = assignment.child_by_field_name("left");
    if let Some(function) = enclosing_functions(assignment).into_iter().next() {
        let attribute = receiver_attribute(parsed, left, function)?;
        let owner = if is_method(function) {
            owning_class(function)
        } else {
            None
        }?;
        return Some((owner, attribute));
    }
    let mut block = assignment.parent()?;
    if block.kind() == "expression_statement" {
        block = block.parent()?;
    }
    let owner = if block.kind() == "block" { block.parent() } else { None };
    let is_field =
        owner.is_some_and(|owner| owner.kind() == CLASS_KIND) && left.is_some_and(|left| left.kind() == "identifier");
    if is_field {
        Some((owner?, left.map(|left| node_text(parsed, left).to_string())?))
    } else {
        None
    }
}

fn memoized_receiver(
    parsed: &ParsedFile,
    function: Option<Node<'_>>,
    cache: &mut FxHashMap<usize, Option<String>>,
) -> Option<String> {
    let function = function?;
    if let Some(cached) = cache.get(&function.id()) {
        return cached.clone();
    }
    let receiver = receiver_name(parsed, function);
    cache.insert(function.id(), receiver.clone());
    receiver
}

pub fn callee_paths(parsed: &ParsedFile, scope: Node<'_>) -> FxHashSet<Vec<String>> {
    let mut paths = FxHashSet::default();
    let mut receivers: FxHashMap<usize, Option<String>> = FxHashMap::default();
    for node in own_nodes(parsed, scope, CLASS_STOP) {
        if node.kind() != "call" {
            continue;
        }
        let Some(mut path) = dotted_path(parsed, node.child_by_field_name("function")) else {
            continue;
        };
        let function = enclosing_functions(node).into_iter().next();
        if path.first().map(String::as_str) == memoized_receiver(parsed, function, &mut receivers).as_deref() {
            path[0] = RECEIVER.to_string();
        }
        paths.insert(path);
    }
    paths
}

pub fn python_injected_clients(parsed: &ParsedFile) -> Vec<(String, usize)> {
    let injections = PythonInjections::new(parsed);
    let candidates = injections.injections(parsed);
    called_injections(candidates, |scope| callee_paths(parsed, scope))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::Language;

    fn parse(name: &str, text: &str) -> ParsedFile {
        ParsedFile::parse(name.to_string(), Language::Python, text.to_string(), false).expect("parse")
    }

    #[test]
    fn unwraps_optional_and_union_annotations() {
        let source = "import typing\nfrom typing import Optional, Union\nimport httpx\nasync def a(c: Optional[httpx.AsyncClient]) -> None:\n    await c.get('/a')\nasync def b(c: Union[httpx.AsyncClient, None]) -> None:\n    await c.get('/b')\nasync def c(client: typing.Optional[httpx.AsyncClient]) -> None:\n    await client.get('/c')\n";
        let parsed = parse("a.py", source);
        assert_eq!(
            python_injected_clients(&parsed),
            vec![
                ("httpx.AsyncClient".to_string(), 4),
                ("httpx.AsyncClient".to_string(), 6),
                ("httpx.AsyncClient".to_string(), 8),
            ]
        );
    }

    #[test]
    fn class_attribute_annotations_inject_receiver_paths() {
        let source = "import httpx\nclass Client:\n    session: httpx.Client\n    def run(self) -> None:\n        self.session.get('/x')\n";
        let parsed = parse("a.py", source);
        assert_eq!(python_injected_clients(&parsed), vec![("httpx.Client".to_string(), 3)]);
    }

    #[test]
    fn receiver_store_parameters_inject_class_scope() {
        let source = "import httpx\nclass Client:\n    def __init__(self, client: httpx.Client) -> None:\n        self.client = client\n    def run(self) -> None:\n        self.client.get('/x')\n";
        let parsed = parse("a.py", source);
        let found = python_injected_clients(&parsed);
        assert!(found.contains(&("httpx.Client".to_string(), 3)));
    }

    #[test]
    fn nested_functions_do_not_store_class_attributes() {
        let source = "import httpx\nclass Outer:\n    def __init__(self, c: httpx.AsyncClient) -> None:\n        def nested() -> None:\n            self.c = c\n        class Inner:\n            def run(self) -> None:\n                self.c.get('/inner')\n";
        let parsed = parse("a.py", source);
        assert!(python_injected_clients(&parsed).is_empty());
    }

    #[test]
    fn deep_union_annotations_are_iterative() {
        let depth = 500;
        let union = std::iter::repeat_n("int", depth)
            .chain(std::iter::once("httpx.AsyncClient"))
            .collect::<Vec<_>>()
            .join(" | ");
        let source = format!("import httpx\nasync def f(c: {union}) -> None:\n    await c.get('/x')\n");
        let parsed = parse("a.py", &source);
        assert_eq!(
            python_injected_clients(&parsed),
            vec![("httpx.AsyncClient".to_string(), 2)]
        );
    }

    #[test]
    fn python_fixture_with_optional_union_and_nested_boundaries() {
        let source = "import typing\nfrom typing import Optional, Union\nimport httpx\nasync def a(c: Optional[httpx.AsyncClient]) -> None:\n    await c.get('/a')\nasync def b(c: Union[httpx.AsyncClient, None]) -> None:\n    await c.get('/b')\nasync def c(client: typing.Optional[httpx.AsyncClient]) -> None:\n    await client.get('/c')\nasync def d(client: typing.Union[httpx.AsyncClient, None]) -> None:\n    await client.get('/d')\nclass Outer:\n    def __init__(self, c: httpx.AsyncClient) -> None:\n        def nested() -> None:\n            self.c = c\n        class Inner:\n            def run(self) -> None:\n                self.c.get('/inner')\n";
        let parsed = parse("injected.py", source);
        assert_eq!(
            python_injected_clients(&parsed),
            vec![
                ("httpx.AsyncClient".to_string(), 4),
                ("httpx.AsyncClient".to_string(), 6),
                ("httpx.AsyncClient".to_string(), 8),
                ("httpx.AsyncClient".to_string(), 10),
            ]
        );
    }

    #[test]
    fn non_client_annotations_are_ignored() {
        let parsed = parse("a.py", "def f(value: int) -> None:\n    pass\n");
        assert!(python_injected_clients(&parsed).is_empty());
    }
}
