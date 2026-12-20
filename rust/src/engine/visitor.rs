#[cfg(test)]
#[path = "visitor_tests.rs"]
mod tests;

use std::sync::LazyLock;

use tree_sitter::Node;

use crate::checks::definitions::{FileVisitor, NodeVisitor, VisitorFileCheck};
use crate::checks::registry::file_visitors_for;
use crate::reports::findings::Finding;
use crate::syntax::splat::advance;
use crate::syntax::{Language, ParsedFile, kind_id_for};

static PLANS_BY_LANG: LazyLock<[VisitorPlan; 5]> = LazyLock::new(|| {
    use Language::{JavaScript, Python, Rust, Tsx, TypeScript};
    [Python, TypeScript, Tsx, JavaScript, Rust]
        .map(|language| VisitorPlan::build(language, file_visitors_for(language).to_vec()))
});

#[derive(Default)]
enum ActiveVisitor<'a> {
    #[default]
    Inactive,
    Stateless(fn(&ParsedFile, Node<'_>, &mut Vec<Finding>)),
    Stateful(Box<dyn FileVisitor<'a> + 'a>),
}

#[derive(Default)]
pub(in crate::engine) struct VisitorPlan {
    visitors: Vec<&'static VisitorFileCheck>,
    requested_kinds: Vec<u16>,
    kind_ranges: Vec<(u32, u32)>,
    dispatch_indices: Vec<u32>,
}

impl VisitorPlan {
    pub(super) fn for_all(language: Language) -> &'static Self {
        &PLANS_BY_LANG[language as usize]
    }

    pub(super) fn build(language: Language, visitors: Vec<&'static VisitorFileCheck>) -> Self {
        if visitors.is_empty() {
            return Self::default();
        }
        let kind_count = language.ts_language().node_kind_count();
        let mut buckets: Vec<Vec<u32>> = vec![Vec::new(); kind_count];
        let mut requested = Vec::new();
        for (index, check) in visitors.iter().enumerate() {
            let kinds = check.visitor.kinds(language);
            register_kinds(language, index as u32, kinds, &mut buckets, &mut requested);
        }
        let (kind_ranges, dispatch_indices) = flatten_buckets(buckets);
        Self {
            visitors,
            requested_kinds: requested,
            kind_ranges,
            dispatch_indices,
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.visitors.len()
    }

    pub(in crate::engine) fn run(&self, parsed: &ParsedFile, findings: &mut Vec<Finding>) {
        if self.visitors.is_empty() {
            return;
        }
        let (mut active, active_count) = self.activate(parsed);
        if active_count == 0 {
            return;
        }
        self.dispatch(parsed, active_count, &mut active, findings);
        for slot in active {
            if let ActiveVisitor::Stateful(state) = slot {
                state.finish(parsed, findings);
            }
        }
    }

    fn active_kinds(&self, active: &[ActiveVisitor<'_>]) -> Vec<u16> {
        self.requested_kinds
            .iter()
            .filter_map(|&kind| {
                let &(start, len) = self.kind_ranges.get(usize::from(kind)).unwrap_or(&(0, 0));
                self.dispatch_indices[start as usize..(start + len) as usize]
                    .iter()
                    .any(|&idx| !matches!(active[idx as usize], ActiveVisitor::Inactive))
                    .then_some(kind)
            })
            .collect()
    }

    fn activate<'a>(&self, parsed: &'a ParsedFile) -> (Vec<ActiveVisitor<'a>>, usize) {
        let mut active = Vec::new();
        let mut count = 0usize;
        for (index, check) in self.visitors.iter().enumerate() {
            let slot = activate_one(parsed, check.visitor);
            if matches!(slot, ActiveVisitor::Inactive) {
                continue;
            }
            if active.is_empty() {
                active.resize_with(self.visitors.len(), ActiveVisitor::default);
            }
            active[index] = slot;
            count += 1;
        }
        (active, count)
    }

    fn dispatch<'a>(
        &self,
        parsed: &'a ParsedFile,
        active_count: usize,
        active: &mut [ActiveVisitor<'a>],
        findings: &mut Vec<Finding>,
    ) {
        if self.requested_kinds.is_empty() || parsed.tree.root_node().has_error() {
            return;
        }
        let table = (self.kind_ranges.as_slice(), self.dispatch_indices.as_slice());
        if active_count <= 2 && parsed.csr.get().is_some() {
            for node in parsed.nodes_for_ids(&self.active_kinds(active)) {
                dispatch_targets(table, parsed, node, (active, findings));
            }
            return;
        }
        let mut cursor = parsed.tree.walk();
        loop {
            let node = cursor.node();
            if node.is_named() {
                dispatch_targets(table, parsed, node, (active, findings));
            }
            if !advance(&mut cursor) {
                return;
            }
        }
    }
}

#[inline]
fn dispatch_targets<'a>(
    (ranges, indices): (&[(u32, u32)], &[u32]),
    parsed: &'a ParsedFile,
    node: Node<'a>,
    (active, findings): (&mut [ActiveVisitor<'a>], &mut Vec<Finding>),
) {
    let &(start, len) = ranges.get(node.kind_id() as usize).unwrap_or(&(0, 0));
    if len == 0 {
        return;
    }
    for &visitor_index in &indices[start as usize..(start + len) as usize] {
        match &mut active[visitor_index as usize] {
            ActiveVisitor::Inactive => {}
            ActiveVisitor::Stateless(visit) => visit(parsed, node, findings),
            ActiveVisitor::Stateful(state) => state.visit(parsed, node),
        }
    }
}

fn register_kinds(language: Language, idx: u32, kinds: &[&'static str], buckets: &mut [Vec<u32>], req: &mut Vec<u16>) {
    for &kind in kinds {
        let kind_id = kind_id_for(language, kind);
        let id = usize::from(kind_id);
        if id == 0 || id >= buckets.len() {
            continue;
        }
        if buckets[id].is_empty() {
            req.push(kind_id);
        }
        if !buckets[id].contains(&idx) {
            buckets[id].push(idx);
        }
    }
}

fn flatten_buckets(buckets: Vec<Vec<u32>>) -> (Vec<(u32, u32)>, Vec<u32>) {
    let mut ranges = Vec::with_capacity(buckets.len());
    let mut flat = Vec::with_capacity(buckets.iter().map(Vec::len).sum());
    for bucket in buckets {
        ranges.push((flat.len() as u32, bucket.len() as u32));
        flat.extend_from_slice(&bucket);
    }
    (ranges, flat)
}

fn activate_one<'a>(parsed: &'a ParsedFile, visitor: NodeVisitor) -> ActiveVisitor<'a> {
    match visitor {
        NodeVisitor::Stateless { prefilter, visit, .. } if prefilter(parsed) => ActiveVisitor::Stateless(visit),
        NodeVisitor::Stateless { .. } => ActiveVisitor::Inactive,
        NodeVisitor::Stateful { start, .. } => start(parsed).map_or(ActiveVisitor::Inactive, ActiveVisitor::Stateful),
    }
}
