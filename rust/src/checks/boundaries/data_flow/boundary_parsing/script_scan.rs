use super::zod::{annotated_variable_finding, assertion_finding, boundary_source};
use super::zod::{discarded_parse_finding, is_zod_chain};
use super::{Bindings, Names, ScriptScanFlags};
use crate::clients::script_calls::enclosing_function;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

type ScopeGroups<'a> = Vec<(usize, Vec<Node<'a>>)>;
struct ScanContext<'a, 'b> {
    parsed: &'a ParsedFile,
    raw_vars: &'b mut Bindings,
    zod_vars: &'b mut Names,
    aliases: &'a Names,
    flags: &'a ScriptScanFlags,
}
fn track_zod_var(ctx: &mut ScanContext<'_, '_>, value: Option<Node<'_>>, name: String) {
    if is_zod_chain(ctx.parsed, value, ctx.zod_vars, ctx.aliases) {
        ctx.zod_vars.insert(name);
    } else {
        ctx.zod_vars.retain(|variable| variable != &name);
    }
}
fn track_declarator(ctx: &mut ScanContext<'_, '_>, node: Node<'_>) {
    let value = node.child_by_field_name("value");
    let source = ctx
        .flags
        .has_assertions
        .then(|| boundary_source(ctx.parsed, value))
        .flatten();
    if ctx.flags.parse_callees.is_empty() && source.is_none() {
        return;
    }
    let Some(name_node) = node
        .child_by_field_name("name")
        .filter(|name| name.kind() == "identifier")
    else {
        return;
    };
    let name = ctx.parsed.node_text(name_node).to_string();
    if let Some(source) = source {
        ctx.raw_vars.insert(name.clone(), source);
    }
    if !ctx.flags.parse_callees.is_empty() {
        track_zod_var(ctx, value, name);
    }
}
fn declarator_finding(ctx: &mut ScanContext<'_, '_>, node: Node<'_>) -> Option<Finding> {
    track_declarator(ctx, node);
    ctx.flags
        .has_typed_json
        .then(|| annotated_variable_finding(ctx.parsed, node))
        .flatten()
}
fn scan_entry(ctx: &mut ScanContext<'_, '_>, node: Node<'_>) -> Option<Finding> {
    match node.kind() {
        "variable_declarator" => declarator_finding(ctx, node),
        "as_expression" | "type_assertion" => assertion_finding(ctx.parsed, node, ctx.raw_vars),
        _ => discarded_parse_finding(ctx.parsed, node, ctx.zod_vars, ctx.aliases),
    }
}
fn scan_scope_nodes(
    parsed: &ParsedFile,
    nodes: &[Node<'_>],
    zod_vars: &mut Names,
    aliases: &Names,
    flags: &ScriptScanFlags,
    findings: &mut Vec<Finding>,
) {
    let mut raw_vars: Bindings = FxHashMap::default();
    let mut ctx = ScanContext {
        parsed,
        raw_vars: &mut raw_vars,
        zod_vars,
        aliases,
        flags,
    };
    findings.extend(nodes.iter().filter_map(|node| scan_entry(&mut ctx, *node)));
}
fn parse_statement_nodes<'a>(parsed: &'a ParsedFile, flags: &ScriptScanFlags) -> Vec<Node<'a>> {
    let statements = parsed.nodes_of(&["expression_statement"]);
    flags
        .parse_callees
        .iter()
        .filter_map(|offset| statements.iter().find(|node| node.start_byte() == *offset).copied())
        .collect()
}
fn scan_entries<'a>(parsed: &'a ParsedFile, flags: &ScriptScanFlags) -> Vec<Node<'a>> {
    let mut kinds = vec!["variable_declarator"];
    if flags.has_assertions {
        kinds.extend(["as_expression", "type_assertion"]);
    }
    let mut entries = parsed.nodes_of(&kinds);
    entries.extend(parse_statement_nodes(parsed, flags));
    entries.sort_by_key(|node| (node.start_byte(), std::cmp::Reverse(node.end_byte())));
    entries
}
fn push_group<'a>(groups: &mut ScopeGroups<'a>, id: usize, node: Node<'a>) {
    if let Some(index) = groups.iter().position(|(group_id, _)| *group_id == id) {
        groups[index].1.push(node);
    } else {
        groups.push((id, vec![node]));
    }
}
fn group_by_scope<'a>(entries: Vec<Node<'a>>, root: Node<'a>) -> ScopeGroups<'a> {
    let mut groups: ScopeGroups<'a> = Vec::new();
    for node in entries {
        let id = enclosing_function(node).unwrap_or(root).id();
        push_group(&mut groups, id, node);
    }
    groups
}
pub(super) fn scoped_boundary_findings(
    parsed: &ParsedFile,
    aliases: &Names,
    flags: &ScriptScanFlags,
    findings: &mut Vec<Finding>,
) {
    let root = parsed.root();
    let mut groups = group_by_scope(scan_entries(parsed, flags), root);
    let mut module_zod = Names::default();
    if let Some(index) = groups.iter().position(|(id, _)| *id == root.id()) {
        let (_, nodes) = groups.remove(index);
        scan_scope_nodes(parsed, &nodes, &mut module_zod, aliases, flags, findings);
    }
    for (_, nodes) in groups {
        let mut scope_zod = module_zod.clone();
        scan_scope_nodes(parsed, &nodes, &mut scope_zod, aliases, flags, findings);
    }
}
