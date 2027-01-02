#[cfg(test)]
#[path = "visitor_csr_tests.rs"]
mod csr_tests;
#[cfg(test)]
#[path = "visitor_tests.rs"]
mod tests;

use std::sync::LazyLock;

use tree_sitter::Node;

use crate::checks::definitions::{FileVisitor, NodeVisitor, VisitorFileCheck};
use crate::checks::registry::file_visitors_for;
use crate::reports::findings::Finding;
use crate::syntax::index::{CsrIndex, walk_named_nodes, with_csr_builder};
use crate::syntax::{Language, ParsedFile, kind_id_for, kinds::kind_table};

static PLANS_BY_LANG: LazyLock<[VisitorPlan; 5]> = LazyLock::new(|| {
    use Language::{JavaScript, Python, Rust, Tsx, TypeScript};
    [Python, TypeScript, Tsx, JavaScript, Rust].map(|l| VisitorPlan::build(l, file_visitors_for(l).to_vec()))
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
    pub(in crate::engine) fn for_all(language: Language) -> &'static Self {
        &PLANS_BY_LANG[language as usize]
    }

    pub(super) fn build(lang: Language, visitors: Vec<&'static VisitorFileCheck>) -> Self {
        if visitors.is_empty() {
            return Self::default();
        }
        let mut b: Vec<Vec<u32>> = vec![Vec::new(); lang.ts_language().node_kind_count()];
        let mut req = Vec::new();
        for (i, check) in visitors.iter().enumerate() {
            register_kinds(lang, i as u32, check.visitor.kinds(lang), &mut b, &mut req);
        }
        let cap = b.iter().map(Vec::len).sum();
        let (mut kind_ranges, mut dispatch_indices) = (Vec::with_capacity(b.len()), Vec::with_capacity(cap));
        for bucket in b {
            kind_ranges.push((dispatch_indices.len() as u32, bucket.len() as u32));
            dispatch_indices.extend_from_slice(&bucket);
        }
        Self {
            visitors,
            requested_kinds: req,
            kind_ranges,
            dispatch_indices,
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.visitors.len()
    }

    pub(in crate::engine) fn run(&self, parsed: &ParsedFile, findings: &mut Vec<Finding>) {
        if self.visitors.is_empty() || parsed.tree.root_node().has_error() {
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
        let on = |&idx: &u32| !matches!(active[idx as usize], ActiveVisitor::Inactive);
        self.requested_kinds
            .iter()
            .copied()
            .filter(|&k| self.targets(k).iter().any(on))
            .collect()
    }

    #[inline]
    fn targets(&self, kind: u16) -> &[u32] {
        let &(start, len) = self.kind_ranges.get(kind as usize).unwrap_or(&(0, 0));
        &self.dispatch_indices[start as usize..(start + len) as usize]
    }

    fn activate<'a>(&self, parsed: &'a ParsedFile) -> (Vec<ActiveVisitor<'a>>, usize) {
        let mut active = Vec::new();
        let mut count = 0usize;
        for (index, check) in self.visitors.iter().enumerate() {
            let slot = match check.visitor {
                NodeVisitor::Stateless { prefilter, visit, .. } if prefilter(parsed) => ActiveVisitor::Stateless(visit),
                NodeVisitor::Stateful { start, .. } => {
                    start(parsed).map_or(ActiveVisitor::Inactive, ActiveVisitor::Stateful)
                }
                NodeVisitor::Stateless { .. } => ActiveVisitor::Inactive,
            };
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
        count: usize,
        active: &mut [ActiveVisitor<'a>],
        out: &mut Vec<Finding>,
    ) {
        if self.requested_kinds.is_empty() {
            return;
        }
        if count <= 2 && parsed.has_csr() {
            for node in parsed.nodes_for_ids(&self.active_kinds(active)) {
                self.dispatch_at(node.kind_id(), parsed, node, active, out);
            }
            return;
        }
        self.dispatch_walk(parsed, active, out);
    }

    fn dispatch_walk<'a>(&self, parsed: &'a ParsedFile, active: &mut [ActiveVisitor<'a>], findings: &mut Vec<Finding>) {
        let (table, mut cursor) = (Some(kind_table(parsed.language)), parsed.tree.walk());
        if parsed.has_csr() || self.visitors.is_empty() {
            return walk_named_nodes(&mut cursor, table, |n, k| {
                self.dispatch_at(k, parsed, n, active, findings)
            });
        }
        let kind_count = parsed.tree.language().node_kind_count();
        let (_, (kind_offsets, flat_refs)) = with_csr_builder(kind_count, |b| {
            walk_named_nodes(&mut cursor, table, |n, k| {
                b.push(n, k);
                self.dispatch_at(k, parsed, n, active, findings);
            });
        });
        let csr = CsrIndex {
            kind_offsets,
            flat_refs,
        };
        parsed.install_csr(csr);
    }

    #[inline]
    fn dispatch_at<'a>(
        &self,
        k: u16,
        p: &'a ParsedFile,
        n: Node<'a>,
        a: &mut [ActiveVisitor<'a>],
        o: &mut Vec<Finding>,
    ) {
        for &visitor_index in self.targets(k) {
            match &mut a[visitor_index as usize] {
                ActiveVisitor::Inactive => {}
                ActiveVisitor::Stateless(visit) => visit(p, n, o),
                ActiveVisitor::Stateful(state) => state.visit(p, n),
            }
        }
    }
}

fn register_kinds(language: Language, idx: u32, kinds: &[&'static str], buckets: &mut [Vec<u32>], req: &mut Vec<u16>) {
    for &kind in kinds {
        let kind_id = kind_id_for(language, kind);
        let Some(bucket) = (kind_id != 0).then(|| buckets.get_mut(kind_id as usize)).flatten() else {
            continue;
        };
        if bucket.is_empty() {
            req.push(kind_id);
        }
        if !bucket.contains(&idx) {
            bucket.push(idx);
        }
    }
}
