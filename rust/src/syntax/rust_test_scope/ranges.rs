use std::cmp::Reverse;

use tree_sitter::{Node, TreeCursor};

use super::attributes::{is_rust_cfg_test_attribute, is_rust_test_attribute, may_mention_test};
use super::node_attrs::{RustScopeKinds, attributes_group_matches_id, is_test_macro_invocation};
use crate::syntax::ParsedFile;

pub(super) type TestScopeRange = (usize, usize, usize);

struct Frame {
    range: TestScopeRange,
    pushed_start: usize,
    parent_kind: u16,
    is_inner: bool,
    in_leading: bool,
    pending_cfg: bool,
    pending_fn: bool,
}

impl Frame {
    fn new(node: Node<'_>, pushed_start: usize, kinds: &RustScopeKinds) -> Self {
        let parent_kind = node.kind_id();
        Self {
            range: range_of(node),
            pushed_start,
            parent_kind,
            is_inner: kinds.is_inner_container(parent_kind),
            in_leading: true,
            pending_cfg: false,
            pending_fn: false,
        }
    }

    fn leading_marks_parent(&mut self, parsed: &ParsedFile, kinds: &RustScopeKinds, child: Node<'_>, ck: u16) -> bool {
        if !self.in_leading {
            return false;
        }
        if self.is_inner {
            if ck == kinds.inner_attribute_item {
                return is_rust_cfg_test_attribute(parsed.node_text(child));
            }
            self.in_leading = kinds.is_comment(ck);
            return false;
        }
        if ck == kinds.attribute_item {
            return kinds.attr_matches(self.parent_kind, parsed.node_text(child));
        }
        if ck == kinds.attributes {
            return attributes_group_matches_id(parsed, kinds, self.parent_kind, child);
        }
        self.in_leading = kinds.is_comment(ck);
        false
    }

    fn check_sibling(&mut self, parsed: &ParsedFile, kinds: &RustScopeKinds, child: Node<'_>, ck: u16) -> bool {
        let marked = if ck == kinds.function_item {
            self.pending_fn
        } else {
            self.pending_cfg
        };
        if ck == kinds.attribute_item {
            self.record_attr(parsed.node_text(child));
        } else if !kinds.is_comment(ck) {
            self.pending_cfg = false;
            self.pending_fn = false;
        }
        marked
    }

    fn record_attr(&mut self, text: &str) {
        if self.pending_cfg {
            return;
        }
        if is_rust_cfg_test_attribute(text) {
            self.pending_cfg = true;
            self.pending_fn = true;
        } else if !self.pending_fn && is_rust_test_attribute(text) {
            self.pending_fn = true;
        }
    }
}

enum Step {
    Next,
    Descend,
    MarkedParent,
}

fn range_of(node: Node<'_>) -> TestScopeRange {
    (node.start_byte(), node.end_byte(), node.id())
}

fn inspect_child(
    parsed: &ParsedFile,
    kinds: &RustScopeKinds,
    frame: &mut Frame,
    child: Node<'_>,
    top_level: bool,
    ranges: &mut Vec<TestScopeRange>,
) -> Step {
    if !child.is_named() {
        return Step::Next;
    }
    let ck = child.kind_id();
    if frame.leading_marks_parent(parsed, kinds, child, ck) {
        return Step::MarkedParent;
    }
    if frame.check_sibling(parsed, kinds, child, ck)
        || (ck == kinds.macro_invocation && is_test_macro_invocation(parsed, child))
    {
        ranges.push(range_of(child));
        return Step::Next;
    }
    if top_level && !may_mention_test(parsed.node_text(child)) {
        return Step::Next;
    }
    Step::Descend
}

fn advance_sibling_or_pop(cursor: &mut TreeCursor<'_>, stack: &mut Vec<Frame>) -> bool {
    while !cursor.goto_next_sibling() {
        stack.pop();
        if stack.is_empty() || !cursor.goto_parent() {
            return false;
        }
    }
    true
}

fn finish_marked_parent(cursor: &mut TreeCursor<'_>, stack: &mut Vec<Frame>, ranges: &mut Vec<TestScopeRange>) -> bool {
    if let Some(done) = stack.pop() {
        ranges.truncate(done.pushed_start);
        ranges.push(done.range);
    }
    !stack.is_empty() && cursor.goto_parent() && advance_sibling_or_pop(cursor, stack)
}

fn walk_scopes(parsed: &ParsedFile, kinds: &RustScopeKinds, ranges: &mut Vec<TestScopeRange>) {
    let mut cursor = parsed.tree.walk();
    if !cursor.goto_first_child() {
        return;
    }
    let mut stack = Vec::with_capacity(32);
    stack.push(Frame::new(parsed.tree.root_node(), 0, kinds));
    loop {
        let (top_level, child) = (stack.len() == 1, cursor.node());
        let Some(frame) = stack.last_mut() else {
            return;
        };
        let keep_going = match inspect_child(parsed, kinds, frame, child, top_level, ranges) {
            Step::MarkedParent => finish_marked_parent(&mut cursor, &mut stack, ranges),
            Step::Descend if cursor.goto_first_child() => {
                stack.push(Frame::new(child, ranges.len(), kinds));
                true
            }
            Step::Descend | Step::Next => advance_sibling_or_pop(&mut cursor, &mut stack),
        };
        if !keep_going {
            return;
        }
    }
}

fn should_keep_range(prev: Option<&TestScopeRange>, range: TestScopeRange) -> bool {
    let Some(&prev) = prev else {
        return true;
    };
    if range.0 == prev.0 && range.1 == prev.1 {
        return range.2 != prev.2;
    }
    range.1 > prev.1
}

fn normalize_ranges(mut ranges: Vec<TestScopeRange>) -> Vec<TestScopeRange> {
    if ranges.len() <= 1 {
        return ranges;
    }
    ranges.sort_unstable_by_key(|&(start, end, id)| (start, Reverse(end), id));
    let mut compact: Vec<TestScopeRange> = Vec::with_capacity(ranges.len());
    for range in ranges {
        if should_keep_range(compact.last(), range) {
            compact.push(range);
        }
    }
    compact
}

pub(super) fn collect_ranges(parsed: &ParsedFile) -> Vec<TestScopeRange> {
    if !may_mention_test(&parsed.text) {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    walk_scopes(parsed, RustScopeKinds::get(), &mut ranges);
    normalize_ranges(ranges)
}
