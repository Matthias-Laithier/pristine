pub(super) struct Components {
    parents: Vec<usize>,
    public_counts: Vec<usize>,
}

impl Components {
    pub(super) fn new(len: usize, public_flags: &[bool]) -> Self {
        Self {
            parents: (0..len).collect(),
            public_counts: public_flags.iter().map(|&flag| usize::from(flag)).collect(),
        }
    }

    pub(super) fn root(&mut self, mut node: usize) -> usize {
        let mut root = node;
        while self.parents[root] != root {
            root = self.parents[root];
        }
        while self.parents[node] != node {
            let next = self.parents[node];
            self.parents[node] = root;
            node = next;
        }
        root
    }

    pub(super) fn link(&mut self, first: usize, second: usize) -> usize {
        let a = self.root(first);
        let b = self.root(second);
        if a == b {
            return self.public_counts[a];
        }
        self.parents[b] = a;
        self.public_counts[a] += self.public_counts[b];
        self.public_counts[b] = 0;
        self.public_counts[a]
    }
}
