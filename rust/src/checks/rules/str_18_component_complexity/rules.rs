use memchr::memmem;

use super::{
    BOOL_PROPS_ERROR_THRESHOLD, BOOL_PROPS_FIX, BOOL_PROPS_WARNING_THRESHOLD, BOOL_UNION_PARTS, CHECK_ID, Finding,
    FxHashMap, Node, NodeMap, ParsedFile, SCRIPT_FN_KINDS, STATE_ERROR_THRESHOLD, STATE_FIX, STATE_WARNING_THRESHOLD,
    ScriptContext, Severity, USE_STATE_CALLEES, callee_text, check_finding, enclosing_body_function, named_children,
    non_comment_children, text_of,
};

#[derive(Default)]
pub(super) struct StateTracker<'a> {
    counts: FxHashMap<usize, usize>,
    functions: NodeMap<'a>,
    order: Vec<usize>,
}

impl<'a> StateTracker<'a> {
    pub(super) fn record_call(&mut self, parsed: &'a ParsedFile, call: Node<'a>) {
        let slice = &parsed.bytes()[call.start_byte()..call.end_byte()];
        if memmem::find(slice, b"useState").is_none() || !USE_STATE_CALLEES.contains(callee_text(parsed, call).as_ref())
        {
            return;
        }
        let Some(function) = enclosing_body_function(call) else {
            return;
        };
        if !SCRIPT_FN_KINDS.contains(&function.kind()) {
            return;
        }
        let id = function.id();
        let count = self.counts.entry(id).or_insert_with(|| {
            self.order.push(id);
            0
        });
        *count += 1;
        self.functions.insert(id, function);
    }

    pub(super) fn finish(self, parsed: &'a ParsedFile) -> Vec<Finding> {
        let has_over = self.counts.values().any(|&count| count >= STATE_WARNING_THRESHOLD);
        if !has_over {
            return Vec::new();
        }
        let context = ScriptContext::new(parsed);
        self.order
            .into_iter()
            .filter_map(|id| {
                let count = *self.counts.get(&id)?;
                if count < STATE_WARNING_THRESHOLD {
                    return None;
                }
                let function = *self.functions.get(&id)?;
                let label = context.scope_role(function, false).label?;
                let severity = if count >= STATE_ERROR_THRESHOLD {
                    Severity::Error
                } else {
                    Severity::Warning
                };
                Some(check_finding!(
                    parsed,
                    function,
                    severity,
                    format!("component or hook '{label}' has {count} useState calls; {STATE_FIX}")
                ))
            })
            .collect()
    }
}

fn is_optional_boolean_prop(parsed: &ParsedFile, prop: Node<'_>) -> bool {
    let mut cursor = prop.walk();
    if !prop.children(&mut cursor).any(|child| child.kind() == "?") {
        return false;
    }
    let Some(annotation) = prop.child_by_field_name("type") else {
        return false;
    };
    if annotation.named_child_count() != 1 {
        return false;
    }
    let Some(ty) = annotation.named_child(0) else {
        return false;
    };
    if ty.kind() == "predefined_type" {
        return parsed.node_text(ty) == "boolean";
    }
    if ty.kind() != "union_type" {
        return false;
    }
    let parts: Vec<&str> = non_comment_children(ty)
        .into_iter()
        .map(|child| parsed.node_text(child))
        .collect();
    parts.contains(&"boolean") && parts.iter().all(|part| BOOL_UNION_PARTS.contains(*part))
}

pub(super) fn boolean_props_finding(parsed: &ParsedFile, decl: Node<'_>, is_interface: bool) -> Option<Finding> {
    let name = text_of(parsed, decl.child_by_field_name("name"));
    if !name.ends_with("Props") {
        return None;
    }
    let body = if is_interface {
        decl.child_by_field_name("body")?
    } else {
        decl.child_by_field_name("value")
            .filter(|value| value.kind() == "object_type")?
    };
    let count = named_children(body)
        .into_iter()
        .filter(|child| child.kind() == "property_signature" && is_optional_boolean_prop(parsed, *child))
        .count();
    if count < BOOL_PROPS_WARNING_THRESHOLD {
        return None;
    }
    let severity = if count >= BOOL_PROPS_ERROR_THRESHOLD {
        Severity::Error
    } else {
        Severity::Warning
    };
    Some(check_finding!(
        parsed,
        decl,
        severity,
        format!("'{name}' declares {count} optional boolean props; {BOOL_PROPS_FIX}")
    ))
}
