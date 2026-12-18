use super::{
    BodyFindings, Finding, FnMap, FxHashMap, FxHashSet, Names, Node, ParsedFile, REF_FIX, ScriptContext, callee_text,
    enclosing_body_function, err, fn_role, line_of, non_comment_children, text, unwrap_parens,
};
fn ref_current_name<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> &'a str {
    let Some(node) = node.filter(|node| node.kind() == "member_expression") else {
        return "";
    };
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

fn lazy_init_ids<'a>(parsed: &'a ParsedFile, function: Node<'a>, refs: &Names<'a>) -> FxHashSet<usize> {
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

fn is_write(node: Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    let assignment = matches!(
        parent.kind(),
        "assignment_expression" | "augmented_assignment_expression"
    ) && parent.child_by_field_name("left") == Some(node);
    assignment || parent.kind() == "update_expression"
}
type RefsByFunction<'a> = FxHashMap<usize, Names<'a>>;

#[derive(Default)]
struct AccessCache<'a> {
    exempt: FxHashMap<usize, FxHashSet<usize>>,
    seen: FxHashSet<(usize, usize, &'a str)>,
}

impl<'a> AccessCache<'a> {
    fn first_sighting(
        &mut self,
        parsed: &'a ParsedFile,
        function: Node<'a>,
        node: Node<'a>,
        name: &'a str,
        refs: &Names<'a>,
    ) -> bool {
        let exempt = self
            .exempt
            .entry(function.id())
            .or_insert_with(|| lazy_init_ids(parsed, function, refs));
        !exempt.contains(&node.id()) && self.seen.insert((function.id(), line_of(node), name))
    }
}

fn ref_declaration<'a>(cx: &ScriptContext<'a>, declarator: Node<'a>) -> Option<(Node<'a>, &'a str)> {
    let parsed = cx.parsed;
    let target = declarator
        .child_by_field_name("name")
        .filter(|node| node.kind() == "identifier")?;
    let value = unwrap_parens(declarator.child_by_field_name("value"))?;
    if value.kind() != "call_expression" || !matches!(callee_text(parsed, value).as_ref(), "useRef" | "React.useRef") {
        return None;
    }
    let name = text(parsed, Some(target));
    let function = enclosing_body_function(declarator)?;
    (!name.is_empty() && fn_role(cx, function).identified()).then_some((function, name))
}

fn ref_functions<'a>(cx: &ScriptContext<'a>) -> (FnMap<'a>, RefsByFunction<'a>) {
    let mut functions = FxHashMap::default();
    let mut refs = RefsByFunction::default();
    for declarator in cx.parsed.nodes_of(&["variable_declarator"]) {
        if let Some((function, name)) = ref_declaration(cx, declarator) {
            refs.entry(function.id()).or_default().insert(name);
            functions.insert(function.id(), function);
        }
    }
    (functions, refs)
}

fn ref_access_hit<'a>(
    cx: &ScriptContext<'a>,
    node: Node<'a>,
    refs_by_function: &RefsByFunction<'a>,
    cache: &mut AccessCache<'a>,
) -> Option<(usize, usize, Finding)> {
    let parsed = cx.parsed;
    let name = ref_current_name(parsed, Some(node));
    if name.is_empty() {
        return None;
    }
    let function = enclosing_body_function(node)?;
    let refs = refs_by_function.get(&function.id())?;
    if !refs.contains(name) {
        return None;
    }
    if !cache.first_sighting(parsed, function, node, name, refs) {
        return None;
    }
    let verb = if is_write(node) { "writes" } else { "reads" };
    let finding = err(
        parsed,
        node,
        format!("{verb} '{name}.current' during render; {REF_FIX}"),
    );
    Some((function.id(), node.start_byte(), finding))
}

pub(super) fn collect_ref_accesses<'a>(cx: &ScriptContext<'a>) -> (FnMap<'a>, BodyFindings) {
    let parsed = cx.parsed;
    if !parsed.text.contains("useRef") || !parsed.text.contains(".current") {
        return (FxHashMap::default(), FxHashMap::default());
    }
    let (functions, refs_by_function) = ref_functions(cx);
    if refs_by_function.is_empty() {
        return (FxHashMap::default(), FxHashMap::default());
    }
    let mut cache = AccessCache::default();
    let mut hits: BodyFindings = FxHashMap::default();
    for node in parsed.nodes_of(&["member_expression"]) {
        if let Some((id, start, finding)) = ref_access_hit(cx, node, &refs_by_function, &mut cache) {
            hits.entry(id).or_default().push((start, finding));
        }
    }
    (functions, hits)
}
