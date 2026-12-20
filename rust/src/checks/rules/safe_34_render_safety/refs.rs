use super::lazy_init::{lazy_init_ids, ref_current_name};
use super::{
    BodyFindings, Finding, FnMap, FxHashMap, FxHashSet, Names, Node, ParsedFile, REF_FIX, ScriptContext, callee_text,
    enclosing_body_function, err, fn_role, line_of, text, unwrap_parens,
};

type RefsByFunction<'a> = FxHashMap<usize, Names<'a>>;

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
    memchr::memmem::find(
        &parsed.bytes()[declarator.start_byte()..declarator.end_byte()],
        b"useRef",
    )?;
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
    if !refs.contains(name) || !cache.first_sighting(parsed, function, node, name, refs) {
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
