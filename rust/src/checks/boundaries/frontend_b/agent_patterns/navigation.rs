use super::{
    CLIENT_ENV_EXPOSURE_MSG, CLIENT_SECRET_ENV_RE, FUNCTION_KINDS, Finding, FxHashSet, Node, ParsedFile,
    REDIRECT_TRY_MSG, Severity, agent_finding, callee_text, line_of, text, trim_quotes,
};
fn imports_next_navigation(parsed: &ParsedFile) -> bool {
    parsed.text.contains("next/navigation")
        && parsed
            .nodes_of(&["import_statement"])
            .into_iter()
            .any(|import| trim_quotes(text(parsed, import.child_by_field_name("source"))) == "next/navigation")
}

fn inside_try_with_catch(node: Node<'_>) -> bool {
    let mut child = node;
    let mut holder = node.parent();
    while let Some(parent) = holder {
        if FUNCTION_KINDS.contains(&parent.kind()) {
            return false;
        }
        if parent.kind() == "try_statement" {
            return parent.child_by_field_name("handler").is_some()
                && parent.child_by_field_name("body") == Some(child);
        }
        child = parent;
        holder = parent.parent();
    }
    false
}

fn redirect_in_try_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !imports_next_navigation(parsed) || !parsed.text.contains("try") {
        return findings;
    }
    for call in parsed.nodes_of(&["call_expression"]) {
        let callee = callee_text(parsed, call);
        if matches!(callee.as_ref(), "redirect" | "permanentRedirect" | "notFound") && inside_try_with_catch(call) {
            findings.push(agent_finding(
                parsed,
                call,
                Severity::Error,
                REDIRECT_TRY_MSG.replace("{}", &callee),
            ));
        }
    }
    findings
}

fn is_exposed_secret_prop(property: &str) -> bool {
    const SAFE_WORDS: &str = "PUBLISHABLE PUBLIC_KEY ANON_KEY TURNSTILE RECAPTCHA POSTHOG SENTRY";
    (property.starts_with("NEXT_PUBLIC_") || property.starts_with("VITE_"))
        && !SAFE_WORDS.split_whitespace().any(|safe| property.contains(safe))
        && CLIENT_SECRET_ENV_RE
            .as_ref()
            .is_some_and(|regex| regex.is_match(property))
}

fn client_secret_env_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !parsed.text.contains("NEXT_PUBLIC_") && !parsed.text.contains("VITE_") {
        return findings;
    }
    let mut reported = FxHashSet::default();
    for node in parsed.nodes_of(&["member_expression"]) {
        let property = text(parsed, node.child_by_field_name("property"));
        if !is_exposed_secret_prop(property) {
            continue;
        }
        let key = (line_of(node), property);
        if reported.insert(key) {
            findings.push(agent_finding(
                parsed,
                node,
                Severity::Error,
                CLIENT_ENV_EXPOSURE_MSG.replace("{}", property),
            ));
        }
    }
    findings
}

pub(super) fn nextjs_trap_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = redirect_in_try_findings(parsed);
    findings.extend(client_secret_env_findings(parsed));
    findings
}
