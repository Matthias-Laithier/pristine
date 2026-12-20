use super::{FxHashSet, Names, Node, ParsedFile, enclosing_body_function, non_comment_children, text, unwrap_parens};

pub(super) fn ref_current_name<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> &'a str {
    let Some(node) = node.filter(|node| node.kind() == "member_expression") else {
        return "";
    };
    if !parsed.bytes()[node.start_byte()..node.end_byte()].ends_with(b"current") {
        return "";
    }
    let object = node
        .child_by_field_name("object")
        .filter(|node| node.kind() == "identifier");
    if text(parsed, node.child_by_field_name("property")) != "current" {
        return "";
    }
    text(parsed, object)
}

fn null_check_ref<'a>(parsed: &'a ParsedFile, condition: Option<Node<'a>>) -> Option<(&'a str, Node<'a>)> {
    let expression = unwrap_parens(condition)?;
    if expression.kind() == "unary_expression" && text(parsed, expression.child_by_field_name("operator")) == "!" {
        let argument = unwrap_parens(expression.child_by_field_name("argument"))?;
        let name = ref_current_name(parsed, Some(argument));
        return (!name.is_empty()).then_some((name, argument));
    }
    if expression.kind() != "binary_expression"
        || !matches!(text(parsed, expression.child_by_field_name("operator")), "==" | "===")
    {
        return None;
    }
    let left = unwrap_parens(expression.child_by_field_name("left"))?;
    let right = unwrap_parens(expression.child_by_field_name("right"))?;
    let (checked, other) = match ref_current_name(parsed, Some(left)) {
        "" => (right, left),
        _left_name => (left, right),
    };
    let name = ref_current_name(parsed, Some(checked));
    (!name.is_empty() && matches!(text(parsed, Some(other)), "null" | "undefined")).then_some((name, checked))
}

fn single_statement(node: Option<Node<'_>>) -> Option<Node<'_>> {
    let node = node?;
    if node.kind() != "statement_block" {
        return Some(node);
    }
    let statements = non_comment_children(node);
    (statements.len() == 1).then(|| statements[0])
}

fn assigned_lhs(inner: Option<Node<'_>>) -> Option<Node<'_>> {
    let node = inner.filter(|node| node.kind() == "expression_statement" && node.named_child_count() == 1)?;
    let expression = unwrap_parens(node.named_child(0)).filter(|node| node.kind() == "assignment_expression")?;
    expression.child_by_field_name("left")
}

fn lazy_init_statement<'a>(
    parsed: &'a ParsedFile,
    statement: Node<'a>,
    function: Node<'a>,
    refs: &Names<'a>,
    lo: usize,
    hi: usize,
) -> Option<(Node<'a>, Node<'a>)> {
    if statement.start_byte() < lo
        || statement.end_byte() > hi
        || statement.child_by_field_name("alternative").is_some()
        || enclosing_body_function(statement) != Some(function)
    {
        return None;
    }
    let (name, checked) = null_check_ref(parsed, statement.child_by_field_name("condition"))?;
    if !refs.contains(name) {
        return None;
    }
    let lhs = assigned_lhs(single_statement(statement.child_by_field_name("consequence")))?;
    (ref_current_name(parsed, Some(lhs)) == name).then_some((checked, lhs))
}

pub(super) fn lazy_init_ids<'a>(parsed: &'a ParsedFile, function: Node<'a>, refs: &Names<'a>) -> FxHashSet<usize> {
    let mut exempt = FxHashSet::default();
    let Some(body) = function.child_by_field_name("body") else {
        return exempt;
    };
    let (lo, hi) = (body.start_byte(), body.end_byte());
    for statement in parsed.nodes_of(&["if_statement"]) {
        if let Some((checked, lhs)) = lazy_init_statement(parsed, statement, function, refs, lo, hi) {
            exempt.insert(checked.id());
            exempt.insert(lhs.id());
        }
    }
    exempt
}
