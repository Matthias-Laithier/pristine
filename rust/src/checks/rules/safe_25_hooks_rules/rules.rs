use super::{
    BRANCH_OR_LOOP_KINDS, BUILTIN_HOOKS, CHECK, CHECK_ID, Cow, FUNCTION_KINDS, FileVisitor, Finding, FxHashMap,
    HOOK_FIX, Language, Node, ParsedFile, SCRIPT_FN_KINDS, SCRIPT_LANGUAGES_SET, SHORT_CIRCUIT_OPERATORS,
    ScriptContext, Severity, callee_text, check_finding, has_hook_token, is_eligible, is_hook_name, named_children,
};
type ExitCache = FxHashMap<usize, (usize, Option<usize>)>;

fn exit_children(node: Node<'_>, in_caught_try: bool) -> Vec<(Node<'_>, bool)> {
    let mut children = named_children(node);
    children.reverse();
    if node.kind() != "try_statement" {
        return children.into_iter().map(|child| (child, in_caught_try)).collect();
    }
    let has_catch = node.child_by_field_name("handler").is_some();
    let try_body = node.child_by_field_name("body");
    children
        .into_iter()
        .map(|child| {
            let caught = in_caught_try || (has_catch && Some(child) == try_body);
            (child, caught)
        })
        .collect()
}

fn statement_exits(statement: Node<'_>) -> bool {
    let mut pending: Vec<(Node<'_>, bool)> = vec![(statement, false)];
    while let Some((current, in_caught_try)) = pending.pop() {
        if FUNCTION_KINDS.contains(&current.kind()) {
            continue;
        }
        if current.kind() == "return_statement" || (current.kind() == "throw_statement" && !in_caught_try) {
            return true;
        }
        if current.named_child_count() > 0 {
            pending.extend(exit_children(current, in_caught_try));
        }
    }
    false
}

fn is_after_exit(function: Node<'_>, body: Node<'_>, call: Node<'_>, exit_cache: &mut ExitCache) -> bool {
    if body.kind() != "statement_block" {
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
        if statement_exits(*statement) {
            exit_cache.insert(function.id(), (index + 1, Some(statement.end_byte())));
            return true;
        }
    }
    exit_cache.insert(function.id(), (statements.len(), None));
    false
}
fn hook_callee<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<Cow<'a, str>> {
    if let Some(function) = call.child_by_field_name("function")
        && function.kind() == "identifier"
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

fn is_branch_holder(parsed: &ParsedFile, holder: Node<'_>, call: Node<'_>) -> bool {
    let head = match holder.kind() {
        "ternary_expression" | "if_statement" => holder.child_by_field_name("condition"),
        "switch_statement" => holder.child_by_field_name("value"),
        _ => None,
    };
    if BRANCH_OR_LOOP_KINDS.contains(holder.kind())
        && !head.is_some_and(|head| head.start_byte() <= call.start_byte() && call.end_byte() <= head.end_byte())
    {
        return true;
    }
    if holder.kind() != "binary_expression" {
        return false;
    }
    let operator = parsed.text_of(holder.child_by_field_name("operator"));
    let right = holder.child_by_field_name("right");
    operator.is_some_and(|operator| SHORT_CIRCUIT_OPERATORS.contains(&operator))
        && right.is_some_and(|right| call.start_byte() >= right.start_byte())
}

fn hook_reason(
    current: Node<'_>,
    previous: Node<'_>,
    call: Node<'_>,
    in_nested: bool,
    in_branch: bool,
    exit_cache: &mut ExitCache,
) -> Option<&'static str> {
    if current.child_by_field_name("body") != Some(previous) {
        return None;
    }
    if in_nested {
        Some("inside a nested callback or helper")
    } else if in_branch {
        Some("conditionally or in a loop")
    } else if is_after_exit(current, previous, call, exit_cache) {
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

fn classify_hook_call<'a>(
    context: &ScriptContext<'a>,
    parsed: &'a ParsedFile,
    call: Node<'a>,
    hook: &str,
    exit_cache: &mut ExitCache,
) -> Option<Finding> {
    let mut in_nested = false;
    let mut in_branch = false;
    let mut previous = call;
    let mut holder = call.parent();
    while let Some(current) = holder {
        if SCRIPT_FN_KINDS.contains(&current.kind()) && context.scope_role(current, false).label.is_some() {
            let reason = hook_reason(current, previous, call, in_nested, in_branch, exit_cache)?;
            return Some(hook_finding(parsed, call, hook, reason));
        }
        if FUNCTION_KINDS.contains(&current.kind()) {
            in_nested = true;
        } else if !in_nested && is_branch_holder(parsed, current, call) {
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

struct HooksVisitor<'a> {
    context: Option<ScriptContext<'a>>,
    exit_cache: ExitCache,
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for HooksVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let Some(hook) = hook_callee(parsed, node) else {
            return;
        };
        let context = self.context.get_or_insert_with(|| ScriptContext::new(parsed));
        if let Some(finding) = classify_hook_call(context, parsed, node, &hook, &mut self.exit_cache) {
            self.findings.push(finding);
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.findings);
    }
}

pub(super) fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    (is_eligible(parsed, SCRIPT_LANGUAGES_SET, false) && has_hook_token(parsed)).then(|| {
        Box::new(HooksVisitor {
            context: None,
            exit_cache: FxHashMap::default(),
            findings: Vec::new(),
        }) as _
    })
}

pub fn check_hooks_rules(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
