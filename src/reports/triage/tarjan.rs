use rustc_hash::FxHashSet;

struct Tarjan {
    adjacency: Vec<Vec<usize>>,
    cursor: Vec<usize>,
    index: Vec<i64>,
    lowlink: Vec<i64>,
    on_stack: Vec<bool>,
    ranks: Vec<i64>,
    stack: Vec<usize>,
    next_index: i64,
}

impl Tarjan {
    fn new(adjacency: &[FxHashSet<usize>]) -> Self {
        let nodes = adjacency.len();
        Self {
            adjacency: adjacency
                .iter()
                .map(|targets| targets.iter().copied().collect())
                .collect(),
            cursor: vec![0; nodes],
            index: vec![-1; nodes],
            lowlink: vec![0; nodes],
            on_stack: vec![false; nodes],
            ranks: vec![-1; nodes],
            stack: Vec::new(),
            next_index: 0,
        }
    }

    fn open(&mut self, node: usize) {
        self.index[node] = self.next_index;
        self.lowlink[node] = self.next_index;
        self.on_stack[node] = true;
        self.stack.push(node);
        self.next_index += 1;
    }

    fn next_child(&mut self, node: usize) -> Option<usize> {
        let target = self.adjacency[node].get(self.cursor[node]).copied()?;
        self.cursor[node] += 1;
        Some(target)
    }

    fn visit(&mut self, node: usize, target: usize, frames: &mut Vec<usize>) {
        if self.index[target] == -1 {
            self.open(target);
            frames.push(target);
        } else if self.on_stack[target] && self.index[target] < self.lowlink[node] {
            self.lowlink[node] = self.index[target];
        }
    }

    fn drain(&mut self, node: usize) -> Vec<usize> {
        let mut members = Vec::new();
        while let Some(member) = self.stack.pop() {
            self.on_stack[member] = false;
            members.push(member);
            if member == node {
                break;
            }
        }
        members
    }

    fn rank(&self, members: &[usize]) -> i64 {
        members
            .iter()
            .flat_map(|member| self.adjacency[*member].iter())
            .filter(|&&target| self.ranks[target] >= 0)
            .map(|&target| self.ranks[target] + 1)
            .max()
            .unwrap_or(0)
    }

    fn close(&mut self, node: usize, parent: Option<usize>) {
        if let Some(parent) = parent {
            self.lowlink[parent] = self.lowlink[parent].min(self.lowlink[node]);
        }
        if self.lowlink[node] != self.index[node] {
            return;
        }
        let members = self.drain(node);
        let rank = self.rank(&members);
        for member in members {
            self.ranks[member] = rank;
        }
    }

    fn walk(&mut self, start: usize) {
        let mut frames = vec![start];
        self.open(start);
        while let Some(&node) = frames.last() {
            match self.next_child(node) {
                Some(target) => self.visit(node, target, &mut frames),
                None => {
                    frames.pop();
                    self.close(node, frames.last().copied());
                }
            }
        }
    }
}

pub(super) fn ranks(adjacency: &[FxHashSet<usize>]) -> Vec<i64> {
    let mut tarjan = Tarjan::new(adjacency);
    for start in 0..adjacency.len() {
        if tarjan.index[start] == -1 {
            tarjan.walk(start);
        }
    }
    tarjan.ranks
}
