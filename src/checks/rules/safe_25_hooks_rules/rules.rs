use super::{
    BRANCH_OR_LOOP_KINDS, BUILTIN_HOOKS, CHECK, CHECK_ID, Cow, FUNCTION_KINDS, FieldIds, FileVisitor, Finding,
    FxHashMap, HOOK_FIX, HooksVisitor, Language, Node, ParsedFile, SCRIPT_FN_KINDS, SCRIPT_LANGUAGES_SET,
    SHORT_CIRCUIT_OPERATORS, ScriptContext, Severity, callee_text, check_finding, child_by_field_id, field_ids,
    handler_field_id, has_hook_token, is_eligible, is_hook_name, kind_name, named_children,
};
pub(super) type ExitCache = FxHashMap<usize, (usize, Option<usize>)>;

fn exit_children<'a>(node: Node<'a>, in_caught_try: bool, lang: Language, fields: &FieldIds) -> Vec<(Node<'a>, bool)> {
    let mut children = named_children(node);
    children.reverse();
    if kind_name(lang, node.kind_id()) != "try_statement" {
        return children.into_iter().map(|child| (child, in_caught_try)).collect();
    }
    let has_catch = child_by_field_id(node, handler_field_id(lang)).is_some();
    let try_body = child_by_field_id(node, fields.body);
    children
        .into_iter()
        .map(|child| {
            let caught = in_caught_try || (has_catch && Some(child) == try_body);
            (child, caught)
        })
        .collect()
}

fn statement_exits(statement: Node<'_>, lang: Language, fields: &FieldIds) -> bool {
    let mut pending: Vec<(Node<'_>, bool)> = vec![(statement, false)];
    while let Some((current, in_caught_try)) = pending.pop() {
        let kind = kind_name(lang, current.kind_id());
        if FUNCTION_KINDS.contains(&kind) {
            continue;
        }
        if kind == "return_statement" || (kind == "throw_statement" && !in_caught_try) {
            return true;
        }
        if current.named_child_count() > 0 {
            pending.extend(exit_children(current, in_caught_try, lang, fields));
        }
    }
    false
}

fn is_after_exit(
    function: Node<'_>,
    body: Node<'_>,
    call: Node<'_>,
    lang: Language,
    fields: &FieldIds,
    exit_cache: &mut ExitCache,
) -> bool {
    if kind_name(lang, body.kind_id()) != "statement_block" {
        return false;
    }
    let (checked, exit_byte) = exit_cache.get(&function.id()).copied().unwrap_or((0, None));
    if let Some(exit_byte) = exit_byte {
        return call.start_byte() > exit_byte;
    }
    let statements = named_children(body);
    for (index, statement) in statements.iter().enumerate().skip(checked) {
        if statement.end_byte() >= call.start_byte() {
            exit_cache.insert(function.id(), (index, None));
            return false;
        }
        if statement_exits(*statement, lang, fields) {
            exit_cache.insert(function.id(), (index + 1, Some(statement.end_byte())));
            return true;
        }
    }
    exit_cache.insert(function.id(), (statements.len(), None));
    false
}
pub(super) fn hook_callee<'a>(parsed: &'a ParsedFile, call: Node<'_>, fields: &FieldIds) -> Option<Cow<'a, str>> {
    if let Some(function) = child_by_field_id(call, fields.function)
        && parsed.kind_of(function) == "identifier"
    {
        let name = parsed.node_text(function);
        return (name.starts_with("use") && is_hook_name(name)).then_some(Cow::Borrowed(name));
    }
    let callee = callee_text(parsed, call);
    if !callee.contains('.') {
        return is_hook_name(&callee).then_some(callee);
    }
    let tail = callee.rsplit('.').next().unwrap_or("");
    (BUILTIN_HOOKS.contains(tail) && callee.starts_with("React.")).then_some(callee)
}

fn is_branch_holder(parsed: &ParsedFile, holder: Node<'_>, call: Node<'_>, fields: &FieldIds) -> bool {
    let kind = parsed.kind_of(holder);
    let head = match kind {
        "ternary_expression" | "if_statement" => child_by_field_id(holder, fields.condition),
        "switch_statement" => child_by_field_id(holder, fields.value),
        _ => None,
    };
    if BRANCH_OR_LOOP_KINDS.contains(kind)
        && !head.is_some_and(|head| head.start_byte() <= call.start_byte() && call.end_byte() <= head.end_byte())
    {
        return true;
    }
    if kind != "binary_expression" {
        return false;
    }
    let operator = parsed.text_of(child_by_field_id(holder, fields.operator));
    let right = child_by_field_id(holder, fields.right);
    operator.is_some_and(|operator| SHORT_CIRCUIT_OPERATORS.contains(&operator))
        && right.is_some_and(|right| call.start_byte() >= right.start_byte())
}

fn hook_reason(
    parsed: &ParsedFile,
    current: Node<'_>,
    previous: Node<'_>,
    call: Node<'_>,
    in_nested: bool,
    in_branch: bool,
    exit_cache: &mut ExitCache,
) -> Option<&'static str> {
    let fields = field_ids(parsed.language);
    if child_by_field_id(current, fields.body) != Some(previous) {
        return None;
    }
    if in_nested {
        Some("inside a nested callback or helper")
    } else if in_branch {
        Some("conditionally or in a loop")
    } else if is_after_exit(current, previous, call, parsed.language, fields, exit_cache) {
        Some("after an early return or throw")
    } else {
        None
    }
}

fn hook_finding(parsed: &ParsedFile, call: Node<'_>, hook: &str, reason: &str) -> Finding {
    check_finding!(
        parsed,
        call,
        Severity::Error,
        format!("hook '{hook}' called {reason}; {HOOK_FIX}")
    )
}

pub(super) fn classify_hook_call<'a>(
    context: &ScriptContext<'a>,
    parsed: &'a ParsedFile,
    call: Node<'a>,
    hook: &str,
    fields: &FieldIds,
    exit_cache: &mut ExitCache,
) -> Option<Finding> {
    let mut in_nested = false;
    let mut in_branch = false;
    let mut previous = call;
    let mut holder = call.parent();
    while let Some(current) = holder {
        let kind = parsed.kind_of(current);
        if SCRIPT_FN_KINDS.contains(&kind) && context.scope_role(current, false).label.is_some() {
            let reason = hook_reason(parsed, current, previous, call, in_nested, in_branch, exit_cache)?;
            return Some(hook_finding(parsed, call, hook, reason));
        }
        if FUNCTION_KINDS.contains(&kind) {
            in_nested = true;
        } else if !in_nested && is_branch_holder(parsed, current, call, fields) {
            in_branch = true;
        }
        previous = current;
        holder = current.parent();
    }
    None
}

pub(super) fn visitor_kinds(language: Language) -> &'static [&'static str] {
    if language.is_script() {
        &["call_expression"]
    } else {
        &[]
    }
}

pub(super) fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    (is_eligible(parsed, SCRIPT_LANGUAGES_SET, false) && has_hook_token(parsed)).then(|| {
        Box::new(HooksVisitor {
            fields: field_ids(parsed.language),
            candidates: Vec::new(),
        }) as _
    })
}

pub fn check_hooks_rules(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
