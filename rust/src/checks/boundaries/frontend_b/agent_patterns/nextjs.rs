use super::{
    CLIENT_ROUTE_MSG, FETCH_CALLEES, Finding, FxHashSet, Node, ParsedFile, SCRIPT_FN_KINDS, SERVER_ACTION_MSG,
    SERVER_ONLY_MODULES, Severity, agent_finding, callee_text, children, directive_node, file_name, named_children,
    parent_has, subtree, tail, text, trim_quotes, unwrap_parens,
};
fn is_server_only_module(module: &str) -> bool {
    module.starts_with("node:")
        || SERVER_ONLY_MODULES.contains(module)
        || SERVER_ONLY_MODULES
            .iter()
            .any(|package| module.strip_prefix(package).is_some_and(|rest| rest.starts_with('/')))
}

fn server_import_finding(parsed: &ParsedFile, import: Node<'_>) -> Option<Finding> {
    if children(import).into_iter().any(|child| child.kind() == "type") {
        return None;
    }
    let module = trim_quotes(text(parsed, import.child_by_field_name("source")));
    if module.is_empty() || !is_server_only_module(module) {
        return None;
    }
    Some(agent_finding(
        parsed,
        import,
        Severity::Error,
        format!(
            "client component imports server-only module '{module}'; move server code to a Server Component or Server Action"
        ),
    ))
}

pub(super) fn client_boundary_findings(parsed: &ParsedFile, client_directive: Node<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    if parent_has(parsed.pure_path(), "app")
        && matches!(
            file_name(parsed.pure_path()),
            "page.tsx" | "page.jsx" | "page.ts" | "page.js" | "layout.tsx" | "layout.jsx" | "layout.ts" | "layout.js"
        )
    {
        findings.push(agent_finding(
            parsed,
            client_directive,
            Severity::Warning,
            CLIENT_ROUTE_MSG,
        ));
    }
    for import in parsed.nodes_of(&["import_statement"]) {
        if let Some(found) = server_import_finding(parsed, import) {
            findings.push(found);
        }
    }
    findings
}
fn nextjs_async(function: Node<'_>) -> bool {
    children(function).first().is_some_and(|child| child.kind() == "async")
}

fn has_params(function: Node<'_>) -> bool {
    function.child_by_field_name("parameter").is_some()
        || function.child_by_field_name("parameters").is_some_and(|parameters| {
            named_children(parameters)
                .into_iter()
                .any(|child| child.kind() != "comment")
        })
}

fn is_mutation_callee(callee: &str) -> bool {
    FETCH_CALLEES.contains(&callee)
        || matches!(
            callee,
            "revalidatePath" | "revalidateTag" | "db.insert" | "db.update" | "db.delete"
        )
        || callee.starts_with("prisma.")
        || callee.contains(".prisma.")
}

fn lexical_async_functions(declaration: Node<'_>) -> Vec<Node<'_>> {
    named_children(declaration)
        .into_iter()
        .filter(|node| node.kind() == "variable_declarator")
        .filter_map(|variable| {
            unwrap_parens(variable.child_by_field_name("value")).filter(|value| {
                matches!(value.kind(), "arrow_function" | "function_expression") && nextjs_async(*value)
            })
        })
        .collect()
}

fn exported_async_actions(parsed: &ParsedFile) -> Vec<Node<'_>> {
    let mut actions = Vec::new();
    for raw in named_children(parsed.root()) {
        if raw.kind() != "export_statement" {
            continue;
        }
        let Some(declaration) = raw.child_by_field_name("declaration") else {
            continue;
        };
        if declaration.kind() == "function_declaration" && nextjs_async(declaration) {
            actions.push(declaration);
        } else if declaration.kind() == "lexical_declaration" {
            actions.extend(lexical_async_functions(declaration));
        }
    }
    actions
}

fn inline_server_actions(parsed: &ParsedFile) -> Vec<Node<'_>> {
    parsed
        .nodes_of(SCRIPT_FN_KINDS)
        .into_iter()
        .filter(|function| {
            nextjs_async(*function)
                && function.child_by_field_name("body").is_some_and(|body| {
                    body.kind() == "statement_block" && directive_node(parsed, body, "use server").is_some()
                })
        })
        .collect()
}

fn is_schema_parse_call(callee: &str) -> bool {
    let (receiver, method) = callee.rsplit_once('.').unwrap_or(("", callee));
    if !matches!(method, "parse" | "safeParse" | "parseAsync" | "safeParseAsync") {
        return false;
    }
    if method == "parse" {
        let tail = tail(receiver);
        return callee.contains('.')
            && !matches!(
                tail,
                "JSON"
                    | "Date"
                    | "URL"
                    | "path"
                    | "querystring"
                    | "qs"
                    | "cookie"
                    | "toml"
                    | "yaml"
                    | "YAML"
                    | "ini"
                    | "Number"
            );
    }
    true
}

fn action_needs_validation(parsed: &ParsedFile, function: Node<'_>) -> bool {
    if !has_params(function) {
        return false;
    }
    let Some(body) = function.child_by_field_name("body") else {
        return false;
    };
    let mut has_mutation = false;
    for call in subtree(body)
        .into_iter()
        .filter(|node| node.kind() == "call_expression")
    {
        let callee = callee_text(parsed, call);
        if is_schema_parse_call(&callee) {
            return false;
        }
        if is_mutation_callee(&callee) {
            has_mutation = true;
        }
    }
    has_mutation
}

pub(super) fn server_action_findings(parsed: &ParsedFile, file_level: bool) -> Vec<Finding> {
    let mut candidates = if file_level {
        exported_async_actions(parsed)
    } else {
        Vec::new()
    };
    candidates.extend(inline_server_actions(parsed));
    let mut seen = FxHashSet::default();
    let mut findings = Vec::new();
    for function in candidates {
        if !seen.insert(function.id()) {
            continue;
        }
        if action_needs_validation(parsed, function) {
            findings.push(agent_finding(parsed, function, Severity::Warning, SERVER_ACTION_MSG));
        }
    }
    findings
}
