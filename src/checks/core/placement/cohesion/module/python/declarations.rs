use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::syntax::named_children;
use crate::syntax::parsing::unwrapped;

pub(super) type Declarations<'tree, 'text> = Vec<(Node<'tree>, Vec<&'text str>)>;

pub(super) struct Components<'a> {
    indices: FxHashMap<&'a str, usize>,
    parents: Vec<usize>,
    public_counts: Vec<usize>,
}

fn component_root(parents: &mut [usize], mut name: usize) -> usize {
    let mut root = name;
    while parents[root] != root {
        root = parents[root];
    }
    while parents[name] != name {
        let next = parents[name];
        parents[name] = root;
        name = next;
    }
    root
}

impl<'a> Components<'a> {
    pub(super) fn new(declared: &FxHashSet<&'a str>, public_names: &FxHashSet<&'a str>) -> Self {
        let mut indices = FxHashMap::default();
        let mut parents = Vec::with_capacity(declared.len());
        let mut public_counts = Vec::with_capacity(declared.len());
        for (index, name) in declared.iter().enumerate() {
            indices.insert(*name, index);
            parents.push(index);
            public_counts.push(usize::from(public_names.contains(*name)));
        }
        Self {
            indices,
            parents,
            public_counts,
        }
    }

    pub(super) fn reference(&self, name: &str) -> Option<usize> {
        self.indices.get(name).copied()
    }

    pub(super) fn index(&self, name: &str) -> usize {
        self.indices[name]
    }

    pub(super) fn root(&mut self, name: usize) -> usize {
        component_root(&mut self.parents, name)
    }

    pub(super) fn link(&mut self, first: usize, second: usize) -> usize {
        let first_root = component_root(&mut self.parents, first);
        let second_root = component_root(&mut self.parents, second);
        if first_root == second_root {
            return self.public_counts[first_root];
        }
        self.parents[second_root] = first_root;
        self.public_counts[first_root] += self.public_counts[second_root];
        self.public_counts[second_root] = 0;
        self.public_counts[first_root]
    }
}

fn declaration_name<'a>(text: &'a str, node: Node<'_>) -> Option<&'a str> {
    node.child_by_field_name("name")
        .filter(|name| name.kind() == "identifier")
        .map(|name| &text[name.byte_range()])
}

fn type_alias_name<'a>(text: &'a str, statement: Node<'_>) -> Option<&'a str> {
    let left = statement.child_by_field_name("left")?;
    let name = if left.kind() == "type" {
        if left.named_child_count() != 1 {
            return None;
        }
        left.named_child(0)?
    } else {
        left
    };
    (name.kind() == "identifier").then(|| &text[name.byte_range()])
}

fn assignment_target<'a>(text: &'a str, assignment: Node<'_>) -> Option<&'a str> {
    let target = assignment.child_by_field_name("left")?;
    (target.kind() == "identifier").then(|| &text[target.byte_range()])
}

fn assignment_names<'a>(text: &'a str, statement: Node<'_>) -> Vec<&'a str> {
    let annotated = statement.child_by_field_name("type").is_some();
    let mut names = Vec::new();
    let mut current = Some(statement);
    while let Some(assignment) = current {
        if let Some(name) = assignment_target(text, assignment) {
            names.push(name);
        }
        if annotated {
            break;
        }
        current = assignment
            .child_by_field_name("right")
            .filter(|right| right.kind() == "assignment");
    }
    names
}

fn assigned_names<'a>(text: &'a str, statement: Node<'_>) -> Vec<&'a str> {
    let statement = unwrapped(statement);
    match statement.kind() {
        "expression_statement" => named_children(statement)
            .into_iter()
            .flat_map(|child| assigned_names(text, child))
            .collect(),
        "function_definition" | "class_definition" => declaration_name(text, statement).into_iter().collect(),
        "assignment" => assignment_names(text, statement),
        "type_alias_statement" => type_alias_name(text, statement).into_iter().collect(),
        _ => Vec::new(),
    }
}

pub(super) fn public_names<'a>(text: &'a str, statements: &[Node<'_>]) -> FxHashSet<&'a str> {
    statements
        .iter()
        .copied()
        .filter(|statement| matches!(statement.kind(), "function_definition" | "class_definition"))
        .filter_map(|statement| declaration_name(text, statement))
        .filter(|name| !name.starts_with('_'))
        .collect()
}

pub(super) fn declarations<'tree, 'text>(text: &'text str, statements: Vec<Node<'tree>>) -> Declarations<'tree, 'text> {
    let mut declarations: Declarations<'tree, 'text> = statements
        .into_iter()
        .filter_map(|statement| {
            let names = assigned_names(text, statement);
            (!names.is_empty()).then_some((statement, names))
        })
        .collect();
    declarations.sort_unstable_by(|(first_node, first_names), (second_node, second_names)| {
        second_names
            .len()
            .cmp(&first_names.len())
            .then_with(|| second_node.byte_range().len().cmp(&first_node.byte_range().len()))
    });
    declarations
}
