use std::collections::{HashMap, HashSet};

use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::script_calls::bound_names as script_bound_names;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::top_level_statements;
use crate::syntax::python_scopes::{enclosing_scope, named_parameters, own_nodes};
use crate::syntax::{Language, NESTED_SCOPE_KINDS, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "SAFE-11";
const RECEIVER_NAMES: &[&str] = &["self", "cls"];
const IN_PLACE_METHODS: &[&str] = &[
    "append",
    "extend",
    "insert",
    "pop",
    "remove",
    "clear",
    "update",
    "setdefault",
    "add",
    "discard",
    "sort",
    "reverse",
];
const MUTABLE_COLLECTIONS: &[&str] = &[
    "list",
    "dict",
    "set",
    "bytearray",
    "defaultdict",
    "OrderedDict",
    "deque",
    "List",
    "Dict",
    "Set",
    "DefaultDict",
    "Deque",
    "MutableMapping",
    "MutableSequence",
    "MutableSet",
];
const WRITE_KINDS: &[&str] = &["assignment", "augmented_assignment"];
const WRITE_AND_DELETE_KINDS: &[&str] = &["assignment", "augmented_assignment", "delete_statement"];
const MUTATION_KINDS: &[&str] = &["assignment", "augmented_assignment", "delete_statement", "call"];
const BINDING_NODE_KINDS: &[&str] = &[
    "global_statement",
    "nonlocal_statement",
    "assignment",
    "augmented_assignment",
    "for_statement",
    "for_in_clause",
    "named_expression",
    "as_pattern",
];
const PATTERN_KINDS: &[&str] = &[
    "pattern_list",
    "tuple_pattern",
    "list_pattern",
    "list_splat_pattern",
    "as_pattern_target",
    "tuple",
    "list",
    "parenthesized_expression",
];
const MESSAGE: &str = "function '{function}' mutates its parameter '{parameter}' in place; return a new value, or move the change into a method of the object that owns this state";

fn mutation_finding(path: &str, node: Node<'_>, function: &str, parameter: &str) -> Finding {
    Finding::code(
        path,
        line_of(node),
        CHECK_ID,
        Severity::Warning,
        MESSAGE
            .replace("{function}", function)
            .replace("{parameter}", parameter),
    )
}

fn subscript_root(parsed: &ParsedFile, target: Node<'_>) -> Option<String> {
    let mut holder = target;
    while holder.kind() == "subscript" && parsed.child_nodes_by_field(holder, "subscript").len() == 1 {
        holder = holder.child_by_field_name("value").unwrap_or(holder);
        if holder.kind() == "identifier" {
            return Some(parsed.node_text(holder).to_string());
        }
    }
    None
}

fn write_targets<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let target = if WRITE_KINDS.contains(&node.kind()) {
        node.child_by_field_name("left")
    } else if node.kind() == "delete_statement" {
        named_children(node).first().copied()
    } else {
        None
    };
    let Some(target) = target else {
        return Vec::new();
    };
    std::iter::once(target).chain(named_children(target)).collect()
}

fn python_mutated_name(parsed: &ParsedFile, node: Node<'_>, collections: &HashSet<String>) -> Option<String> {
    if node.kind() != "call" {
        return write_targets(node)
            .into_iter()
            .find_map(|target| subscript_root(parsed, target));
    }
    let callee = node.child_by_field_name("function")?;
    if callee.kind() != "attribute" {
        return None;
    }
    let receiver = callee.child_by_field_name("object")?;
    let attribute = callee.child_by_field_name("attribute")?;
    if receiver.kind() != "identifier" || !IN_PLACE_METHODS.contains(&parsed.node_text(attribute)) {
        return None;
    }
    let name = parsed.node_text(receiver).to_string();
    collections.contains(&name).then_some(name)
}

fn python_binding_field(kind: &str) -> &'static str {
    match kind {
        "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => "left",
        "named_expression" => "name",
        "as_pattern" => "alias",
        _ => "",
    }
}

fn python_bound_names(parsed: &ParsedFile, node: Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    if matches!(node.kind(), "global_statement" | "nonlocal_statement") {
        names.extend(
            named_children(node)
                .into_iter()
                .map(|name| parsed.node_text(name).to_string()),
        );
    }
    let mut pending: Vec<_> = node
        .child_by_field_name(python_binding_field(node.kind()))
        .into_iter()
        .collect();
    while let Some(current) = pending.pop() {
        if current.kind() == "identifier" {
            names.insert(parsed.node_text(current).to_string());
        } else if PATTERN_KINDS.contains(&current.kind()) {
            pending.extend(named_children(current));
        }
    }
    names
}

fn type_name(parsed: &ParsedFile, annotation: Node<'_>) -> Option<String> {
    if annotation.kind() == "type" && annotation.named_child_count() > 0 {
        return type_name(parsed, annotation.named_child(0)?);
    }
    if matches!(annotation.kind(), "generic_type" | "subscript") && annotation.named_child_count() > 0 {
        let outer = type_name(parsed, annotation.named_child(0)?)?;
        return if outer == "Optional" {
            type_name(parsed, named_children(annotation).last().copied()?)
        } else {
            Some(outer)
        };
    }
    if annotation.kind() == "union_type" {
        let mut names: HashSet<Option<String>> = named_children(annotation)
            .into_iter()
            .map(|member| type_name(parsed, member))
            .collect();
        names.remove(&Some("None".to_string()));
        return if names.len() == 1 {
            names.into_iter().next().expect("one union member")
        } else {
            None
        };
    }
    if matches!(annotation.kind(), "identifier" | "attribute" | "none") {
        let raw = parsed.node_text(annotation);
        return Some(raw.rsplit_once('.').map_or(raw, |(_, name)| name).to_string());
    }
    None
}

fn record_first<'a>(first: &mut Vec<(String, Node<'a>)>, name: String, node: Node<'a>) {
    if !first.iter().any(|(existing, _)| existing == &name) {
        first.push((name, node));
    }
}

fn first_python_mutations<'a>(
    parsed: &'a ParsedFile,
    definition: Node<'a>,
    indexed: &[Node<'a>],
) -> Vec<(String, Node<'a>)> {
    let declared: HashMap<_, _> = named_parameters(&parsed.text, definition)
        .into_iter()
        .filter(|(name, _)| !RECEIVER_NAMES.contains(&name.as_str()))
        .collect();
    if declared.is_empty() {
        return Vec::new();
    }
    let collections: HashSet<String> = declared
        .iter()
        .filter(|(_, group)| {
            group
                .child_by_field_name("type")
                .and_then(|annotation| type_name(parsed, annotation))
                .is_some_and(|name| MUTABLE_COLLECTIONS.contains(&name.as_str()))
        })
        .map(|(name, _)| name.clone())
        .collect();
    let mut first = Vec::new();
    let start = indexed.partition_point(|node| node.start_byte() < definition.start_byte());
    let end = indexed.partition_point(|node| node.start_byte() < definition.end_byte());
    for node in &indexed[start..end] {
        if node.kind() == "call" && collections.is_empty() {
            continue;
        }
        let Some(name) = python_mutated_name(parsed, *node, &collections) else {
            continue;
        };
        if declared.contains_key(&name) && enclosing_scope(*node) == definition {
            record_first(&mut first, name, *node);
        }
    }
    if first.is_empty() {
        return first;
    }
    let mut rebound = HashSet::new();
    for node in own_nodes(definition, NESTED_SCOPE_KINDS, Some(BINDING_NODE_KINDS)) {
        rebound.extend(python_bound_names(parsed, node));
    }
    first.retain(|(name, _)| !rebound.contains(name));
    first
}

fn callback_names(parsed: &ParsedFile) -> HashSet<String> {
    parsed
        .nodes_of(&["identifier"])
        .into_iter()
        .filter(|name| {
            name.parent().is_some_and(|holder| {
                holder.kind() != "function_definition"
                    && !(holder.kind() == "call" && holder.child_by_field_name("function") == Some(*name))
            })
        })
        .map(|name| parsed.node_text(name).to_string())
        .collect()
}

fn python_check(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python || parsed.is_test {
        return Vec::new();
    }
    let functions: Vec<_> = named_children(parsed.root())
        .into_iter()
        .filter(|node| node.kind() == "function_definition")
        .filter_map(|node| {
            let name = node
                .child_by_field_name("name")
                .map(|found| parsed.node_text(found))
                .unwrap_or("");
            (!name.starts_with("test_") && !name.starts_with('_')).then_some((node, name))
        })
        .collect();
    if functions.is_empty() {
        return Vec::new();
    }
    let kinds = if IN_PLACE_METHODS.iter().any(|token| parsed.text.contains(token)) {
        MUTATION_KINDS
    } else {
        WRITE_AND_DELETE_KINDS
    };
    let mut indexed = parsed.nodes_of(kinds);
    indexed.sort_by_key(|node| node.start_byte());
    let candidates: Vec<_> = functions
        .into_iter()
        .filter_map(|(node, name)| {
            let mutations = first_python_mutations(parsed, node, &indexed);
            (!mutations.is_empty()).then_some((name, mutations))
        })
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let callbacks = callback_names(parsed);
    let mut findings = Vec::new();
    for (function, mut mutations) in candidates {
        if callbacks.contains(function) {
            continue;
        }
        mutations.sort_by_key(|(_, node)| node.start_byte());
        for (parameter, node) in mutations {
            findings.push(mutation_finding(&parsed.path, node, function, &parameter));
        }
    }
    findings
}

const ARRAY_MUTATORS: &[&str] = &[
    "push",
    "pop",
    "shift",
    "unshift",
    "splice",
    "sort",
    "reverse",
    "fill",
    "copyWithin",
];
const MAP_MUTATORS: &[&str] = &["set", "delete", "clear"];
const SCRIPT_MUTATION_KINDS: &[&str] = &[
    "assignment_expression",
    "augmented_assignment_expression",
    "update_expression",
    "unary_expression",
    "call_expression",
];
const SCRIPT_BINDING_KINDS: &[&str] = &[
    "variable_declarator",
    "for_in_statement",
    "catch_clause",
    "assignment_expression",
    "augmented_assignment_expression",
    "update_expression",
];
const SCRIPT_SCAN_KINDS: &[&str] = &[
    "assignment_expression",
    "augmented_assignment_expression",
    "update_expression",
    "unary_expression",
    "call_expression",
    "variable_declarator",
    "for_in_statement",
    "catch_clause",
];
const SCRIPT_SCOPES: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "class_declaration",
    "class",
    "abstract_class_declaration",
];
const DECLARATION_KINDS: &[&str] = &[
    "variable_declarator",
    "function_declaration",
    "class_declaration",
    "enum_declaration",
    "abstract_class_declaration",
    "type_alias_declaration",
    "interface_declaration",
    "type_parameter",
    "required_parameter",
    "optional_parameter",
    "import_specifier",
];

fn collection_kind(parsed: &ParsedFile, node: Node<'_>, shadowed: &HashSet<String>) -> Option<String> {
    if matches!(node.kind(), "type_annotation" | "parenthesized_type") && node.named_child_count() == 1 {
        return collection_kind(parsed, node.named_child(0)?, shadowed);
    }
    if node.kind() == "union_type" {
        let members: Vec<_> = named_children(node)
            .into_iter()
            .filter(|child| !matches!(parsed.node_text(*child), "null" | "undefined"))
            .collect();
        return (members.len() == 1)
            .then(|| collection_kind(parsed, members[0], shadowed))
            .flatten();
    }
    match node.kind() {
        "array_type" | "tuple_type" => Some("array".to_string()),
        "object_type" => Some("object".to_string()),
        "generic_type" => {
            let name = node
                .child_by_field_name("name")
                .map(|found| parsed.node_text(found))
                .unwrap_or("");
            let kind = match name {
                "Array" => "array",
                "Map" => "map",
                "Record" => "object",
                _ => return None,
            };
            (!shadowed.contains(name)).then(|| kind.to_string())
        }
        _ => None,
    }
}

fn typed_parameters(parsed: &ParsedFile, function: Node<'_>, shadowed: &HashSet<String>) -> HashMap<String, String> {
    let Some(parameters) = function.child_by_field_name("parameters") else {
        return HashMap::new();
    };
    named_children(parameters)
        .into_iter()
        .filter_map(|group| {
            let name = group.child_by_field_name("pattern")?;
            if name.kind() != "identifier" {
                return None;
            }
            let annotation = group.child_by_field_name("type")?;
            let kind = collection_kind(parsed, annotation, shadowed)?;
            Some((parsed.node_text(name).to_string(), kind))
        })
        .collect()
}

fn assigned_functions<'a>(declaration: Node<'a>) -> Vec<Node<'a>> {
    named_children(declaration)
        .into_iter()
        .filter_map(|member| {
            let value = member.child_by_field_name("value")?;
            let name = member.child_by_field_name("name")?;
            (matches!(value.kind(), "arrow_function" | "function_expression") && name.kind() == "identifier")
                .then_some(value)
        })
        .collect()
}

fn module_functions<'a>(parsed: &'a ParsedFile) -> Vec<Node<'a>> {
    let mut functions = Vec::new();
    for declaration in top_level_statements(parsed) {
        if declaration.kind() == "function_declaration" {
            functions.push(declaration);
        } else if matches!(declaration.kind(), "lexical_declaration" | "variable_declaration") {
            functions.extend(assigned_functions(declaration));
        }
    }
    functions
}

fn declaration_field(kind: &str) -> &'static str {
    match kind {
        "variable_declarator"
        | "function_declaration"
        | "class_declaration"
        | "enum_declaration"
        | "abstract_class_declaration"
        | "type_alias_declaration"
        | "interface_declaration"
        | "type_parameter" => "name",
        "required_parameter" | "optional_parameter" => "pattern",
        "import_specifier" => "alias",
        _ => "",
    }
}

fn declaration_names(parsed: &ParsedFile, node: Node<'_>) -> HashSet<String> {
    let mut target = node.child_by_field_name(declaration_field(node.kind()));
    if node.kind() == "import_specifier" && target.is_none() {
        target = node.child_by_field_name("name");
    }
    if matches!(node.kind(), "import_clause" | "namespace_import") {
        return named_children(node)
            .into_iter()
            .filter(|child| child.kind() == "identifier")
            .map(|child| parsed.node_text(child).to_string())
            .collect();
    }
    if target.is_some_and(|target| target.kind() == "type_identifier") {
        return target
            .map(|target| parsed.node_text(target).to_string())
            .into_iter()
            .collect();
    }
    script_bound_names(parsed, target).into_iter().collect()
}

fn script_mutation(parsed: &ParsedFile, node: Node<'_>, parameters: &HashMap<String, String>) -> Option<String> {
    if node.kind() == "call_expression" {
        let callee = node.child_by_field_name("function")?;
        if callee.kind() != "member_expression" {
            return None;
        }
        let receiver = callee.child_by_field_name("object")?;
        if receiver.kind() != "identifier" {
            return None;
        }
        let name = parsed.node_text(receiver).to_string();
        let property = callee
            .child_by_field_name("property")
            .map(|found| parsed.node_text(found))
            .unwrap_or("");
        let mutates = match parameters.get(&name).map(String::as_str) {
            Some("array") => ARRAY_MUTATORS.contains(&property),
            Some("map") => MAP_MUTATORS.contains(&property),
            _ => false,
        };
        return mutates.then_some(name);
    }
    let mut target = match node.kind() {
        "assignment_expression" | "augmented_assignment_expression" => node.child_by_field_name("left"),
        "update_expression" => node.child_by_field_name("argument"),
        _ => None,
    };
    if node.kind() == "unary_expression"
        && node
            .child_by_field_name("operator")
            .map(|operator| parsed.node_text(operator))
            == Some("delete")
    {
        target = node.child_by_field_name("argument");
    }
    let target = target?;
    if !matches!(target.kind(), "member_expression" | "subscript_expression") {
        return None;
    }
    let receiver = target.child_by_field_name("object")?;
    if receiver.kind() != "identifier" {
        return None;
    }
    let name = parsed.node_text(receiver).to_string();
    matches!(parameters.get(&name).map(String::as_str), Some("array" | "object")).then_some(name)
}

fn identifier_uses<'a>(parsed: &'a ParsedFile) -> HashMap<String, Vec<Node<'a>>> {
    let mut uses: HashMap<String, Vec<Node<'a>>> = HashMap::new();
    for node in parsed.nodes_of(&["identifier", "shorthand_property_identifier"]) {
        uses.entry(parsed.node_text(node).to_string()).or_default().push(node);
    }
    uses
}

fn shadowed_collections(parsed: &ParsedFile) -> HashSet<String> {
    if !["Array", "Map", "Record"].iter().any(|name| parsed.text.contains(name)) {
        return HashSet::new();
    }
    parsed
        .nodes_of(DECLARATION_KINDS)
        .into_iter()
        .chain(parsed.nodes_of(&["import_clause", "namespace_import"]))
        .flat_map(|node| declaration_names(parsed, node))
        .filter(|name| matches!(name.as_str(), "Array" | "Map" | "Record"))
        .collect()
}

fn callback_use(uses: &HashMap<String, Vec<Node<'_>>>, function: Node<'_>, name: &str) -> bool {
    let declaration = if function
        .parent()
        .is_some_and(|parent| parent.kind() == "variable_declarator")
    {
        function.parent().and_then(|parent| parent.child_by_field_name("name"))
    } else {
        function.child_by_field_name("name")
    };
    uses.get(name).is_some_and(|nodes| {
        nodes.iter().any(|node| {
            Some(*node) != declaration
                && node.parent().is_none_or(|parent| {
                    parent.kind() != "call_expression" || parent.child_by_field_name("function") != Some(*node)
                })
        })
    })
}

fn script_binding_field(kind: &str) -> &'static str {
    match kind {
        "variable_declarator" => "name",
        "for_in_statement" => "left",
        "catch_clause" => "parameter",
        "assignment_expression" | "augmented_assignment_expression" => "left",
        "update_expression" => "argument",
        _ => "",
    }
}

fn candidate_script_mutations<'a>(
    parsed: &'a ParsedFile,
    function: Node<'a>,
    parameters: &HashMap<String, String>,
) -> Vec<(String, Node<'a>)> {
    let mut first = Vec::new();
    let mut binding_nodes = Vec::new();
    let methods = parameters.values().any(|kind| matches!(kind.as_str(), "array" | "map"));
    for node in own_nodes(function, SCRIPT_SCOPES, Some(SCRIPT_SCAN_KINDS)) {
        if SCRIPT_BINDING_KINDS.contains(&node.kind()) {
            binding_nodes.push(node);
        }
        if (methods || node.kind() != "call_expression")
            && SCRIPT_MUTATION_KINDS.contains(&node.kind())
            && let Some(parameter) = script_mutation(parsed, node, parameters)
        {
            record_first(&mut first, parameter, node);
        }
    }
    if first.is_empty() {
        return first;
    }
    let mut rebound = HashSet::new();
    for node in binding_nodes {
        rebound.extend(script_bound_names(
            parsed,
            node.child_by_field_name(script_binding_field(node.kind())),
        ));
    }
    first.retain(|(parameter, _)| !rebound.contains(parameter));
    first
}

fn script_check(parsed: &ParsedFile) -> Vec<Finding> {
    if !matches!(parsed.language, Language::TypeScript | Language::Tsx)
        || parsed.is_test
        || !["array_type", "tuple_type", "object_type", "generic_type"]
            .iter()
            .any(|kind| parsed.has_kind(kind))
        || !SCRIPT_MUTATION_KINDS.iter().any(|kind| parsed.has_kind(kind))
    {
        return Vec::new();
    }
    let empty = HashSet::new();
    let mut candidates = Vec::new();
    for function in module_functions(parsed) {
        let parameters = typed_parameters(parsed, function, &empty);
        let name = parsed.function_name(function);
        if parameters.is_empty() || name.starts_with('_') || name.starts_with("test") {
            continue;
        }
        let first = candidate_script_mutations(parsed, function, &parameters);
        if !first.is_empty() {
            candidates.push((function, name.to_string(), first));
        }
    }
    if candidates.is_empty() {
        return Vec::new();
    }
    let shadowed = shadowed_collections(parsed);
    let uses = identifier_uses(parsed);
    let mut findings = Vec::new();
    for (function, name, first) in candidates {
        if callback_use(&uses, function, &name) {
            continue;
        }
        let allowed = (!shadowed.is_empty()).then(|| typed_parameters(parsed, function, &shadowed));
        for (parameter, node) in first {
            if allowed.as_ref().is_none_or(|allowed| allowed.contains_key(&parameter)) {
                findings.push(mutation_finding(&parsed.path, node, &name, &parameter));
            }
        }
    }
    findings
}

pub fn check_parameter_mutation(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => {
            let candidate = parsed.text.contains("def ")
                && (parsed.text.contains('[') || IN_PLACE_METHODS.iter().any(|token| parsed.text.contains(token)));
            candidate.then(|| python_check(parsed)).unwrap_or_default()
        }
        Language::TypeScript | Language::Tsx => {
            let tokens = ["=", "++", "--", "delete"];
            let candidate = tokens.iter().any(|token| parsed.text.contains(token))
                || ARRAY_MUTATORS
                    .iter()
                    .chain(MAP_MUTATORS)
                    .any(|token| parsed.text.contains(token));
            candidate.then(|| script_check(parsed)).unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Parameter Mutation",
    summary: "Public, undecorated Python module-level functions outside tests, never passed as a callback in their module, that write or delete an item of one of their parameters, or call an in-place method on a parameter annotated as a builtin mutable collection, without rebinding it first. TS: public module-level functions and assigned arrows writing typed array, Map, Record, or inline object parameters, or calling known array/Map mutators, with no rebinding or callback use.",
    languages: CheckLanguages::All,
    run: check_parameter_mutation,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn findings(path: &str, source: &str, language: Language) -> Vec<Finding> {
        let parsed = ParsedFile::parse(
            path.to_string(),
            language,
            source.to_string(),
            path.starts_with("tests/"),
        )
        .expect("parse fixture");
        check_parameter_mutation(&parsed)
    }

    #[test]
    fn reports_python_item_and_collection_mutations() {
        for source in [
            "def mark_paid(order, paid_at):\n    order['paid_at'] = paid_at\n",
            "def apply_discount(order, cents):\n    order['total'] -= cents\n",
            "def tag(spec, name):\n    spec['tags'][name] = True\n",
            "def drop(order, key):\n    del order[key]\n",
            "def queue(pending: list[str], name: str) -> None:\n    pending.append(name)\n",
            "def queue(pending: dict[str, int] | None, name):\n    pending.pop(name)\n",
        ] {
            let found = findings("orders.py", source, Language::Python);
            assert_eq!(
                found.iter().map(|finding| finding.line).collect::<Vec<_>>(),
                [2],
                "{source}"
            );
            assert_eq!(found[0].severity, Severity::Warning);
        }
    }

    #[test]
    fn keeps_rebound_callback_and_unproven_python_mutations() {
        for source in [
            "def mark(order):\n    order = dict(order)\n    order['paid'] = True\n    return order\n",
            "def stamp(headers):\n    headers['at'] = 1\n\n\nsignal.connect(stamp)\n",
            "def queue(pending, name):\n    pending.append(name)\n",
            "def save(session: Session, row):\n    session.add(row)\n",
            "def cache(blocks, slots, values):\n    blocks[slots // 16, :, slots % 16] = values\n",
        ] {
            assert!(findings("orders.py", source, Language::Python).is_empty(), "{source}");
        }
    }

    #[test]
    fn reports_each_python_parameter_once() {
        let source =
            "def merge(target, issues: list):\n    target['a'] = 1\n    target['b'] = 2\n    issues.append(3)\n";
        let found = findings("orders.py", source, Language::Python);
        assert_eq!(found.iter().map(|finding| finding.line).collect::<Vec<_>>(), [2, 4]);
    }

    #[test]
    fn reports_typed_script_mutations() {
        for source in [
            "export function mark(order: {paid: boolean}) {\n  order.paid = true;\n}",
            "const queue = (items: number[]) => {\n  items.push(1);\n};",
            "function queue(items: Array<number>) {\n  items[0] += 1;\n}",
            "function index(items: Map<string, number>) {\n  items.set('a', 1);\n}",
            "function remove(items: Record<string, number>) {\n  delete items.a;\n}",
            "function clear(items: number[] | null) {\n  items?.pop();\n}",
        ] {
            let found = findings("orders.ts", source, Language::TypeScript);
            assert_eq!(found.len(), 1, "{source}: {found:?}");
            assert_eq!(found[0].line, 2, "{source}");
        }
    }

    #[test]
    fn keeps_script_callbacks_rebinding_and_shadowed_types() {
        for source in [
            "export function mark(order: {paid: boolean}) {\n  order.paid = true;\n}\nsubscribe(mark);",
            "export function mark(order: {paid: boolean}) {\n  order = {paid: false}; order.paid = true;\n}",
            "function queue(items: ReadonlyArray<number>) { items.push(1); }",
            "type Array<T> = Custom<T>; function queue(items: Array<number>) { items.push(1); }",
            "function queue(items: number[] | Service) { items.push(1); }",
        ] {
            assert!(
                findings("orders.ts", source, Language::TypeScript).is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn builtin_array_reference_does_not_shadow_type() {
        let source = "function queue(items: Array<number>) { items.push(1); } const empty = Array.from([]);";
        assert_eq!(findings("orders.ts", source, Language::TypeScript).len(), 1);
    }
}
