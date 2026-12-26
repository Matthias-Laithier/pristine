use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use crate::reports::outcomes::Outcome;

use super::worker::{DEADLINE, Fresh, UNSTARTABLE_WORKER_REASON, Worker, inspect};

const BATCH_SIZE: usize = 32;

pub(super) struct WorkQueue<'a, F> {
    pub(super) paths: &'a [String],
    pub(super) single_prefix: usize,
    pub(super) next: AtomicUsize,
    pub(super) only: &'a [String],
    pub(super) edges: bool,
    pub(super) start_worker: F,
}

struct Consumer<'q, 'a, F> {
    q: &'q WorkQueue<'a, F>,
    worker: Option<Worker>,
    pending: Option<&'a [String]>,
    out: Vec<Fresh>,
}

pub(super) fn unstartable_results(paths: &[String]) -> Vec<Fresh> {
    paths
        .iter()
        .map(|p| (p.clone(), Outcome::Unchecked(UNSTARTABLE_WORKER_REASON.into()), None))
        .collect()
}

impl<'a, F: Fn() -> io::Result<Worker> + Sync> Consumer<'_, 'a, F> {
    fn ensure(&mut self) -> bool {
        if self.worker.is_none() {
            self.worker = (self.q.start_worker)().ok();
        }
        self.worker.is_some()
    }

    fn retry(&mut self, batch: &[String]) {
        for path in batch {
            self.ensure();
            let (outcome, digest) = inspect(&mut self.worker, path, self.q.only, self.q.edges);
            self.out.push((path.clone(), outcome, digest));
        }
    }

    fn recv_batch(&mut self, batch: &'a [String]) {
        if let Some(Ok(replies)) = self.worker.as_mut().map(|w| w.recv_batch(batch.len(), DEADLINE)) {
            self.out
                .extend(batch.iter().zip(replies).map(|(p, (o, d))| (p.clone(), o, d)));
            return;
        }
        self.worker = None;
        self.retry(batch);
        if let Some(second) = self.pending.take() {
            self.retry(second);
        }
    }

    fn recv_pending(&mut self) {
        if let Some(batch) = self.pending.take() {
            self.recv_batch(batch);
        }
    }

    fn step(&mut self, batch: &'a [String]) {
        let ok = self
            .worker
            .as_mut()
            .is_some_and(|w| w.submit_batch(batch, self.q.only, self.q.edges).is_ok());
        if !ok {
            self.worker = None;
            if let Some(prev) = self.pending.take() {
                self.retry(prev);
            }
            return self.retry(batch);
        }
        if let Some(prev) = self.pending.replace(batch) {
            self.recv_batch(prev);
        }
    }
}

impl<'a, F: Fn() -> io::Result<Worker> + Sync> WorkQueue<'a, F> {
    fn claim(&self, is_binary: bool) -> Option<&'a [String]> {
        let start = self.next.load(Ordering::Relaxed);
        if start >= self.paths.len() {
            return None;
        }
        let size = if !is_binary || start < self.single_prefix {
            1
        } else {
            ((self.paths.len() - start) / self.single_prefix.saturating_mul(4).max(1)).clamp(1, BATCH_SIZE)
        };
        let claimed = self.next.fetch_add(size, Ordering::Relaxed);
        (claimed < self.paths.len()).then(|| &self.paths[claimed..(claimed + size).min(self.paths.len())])
    }

    pub(super) fn consume(&self, worker: Option<Worker>) -> Vec<Fresh> {
        let mut c = Consumer {
            q: self,
            worker,
            pending: None,
            out: Vec::new(),
        };
        while self.next.load(Ordering::Relaxed) < self.paths.len() && c.ensure() {
            let is_binary = c.worker.as_ref().is_some_and(Worker::is_binary);
            let Some(batch) = self.claim(is_binary) else { break };
            if is_binary && batch.len() > 1 {
                c.step(batch);
                continue;
            }
            c.recv_pending();
            c.retry(batch);
        }
        c.recv_pending();
        c.out
    }

    fn spawn_consumer<'s, 'e>(
        &'e self,
        scope: &'s thread::Scope<'s, 'e>,
        worker: Worker,
    ) -> Option<thread::ScopedJoinHandle<'s, Vec<Fresh>>> {
        thread::Builder::new()
            .spawn_scoped(scope, move || self.consume(Some(worker)))
            .ok()
    }

    pub(super) fn run(&self, mut workers: Vec<Worker>) -> Vec<Fresh> {
        let first = workers.swap_remove(0);
        let mut results = thread::scope(|scope| {
            let handles: Vec<_> = workers
                .into_iter()
                .map_while(|w| self.spawn_consumer(scope, w))
                .collect();
            let mut local = self.consume(Some(first));
            local.extend(handles.into_iter().flat_map(|h| h.join().unwrap_or_default()));
            local
        });
        let claimed = self.next.load(Ordering::Relaxed).min(self.paths.len());
        results.extend(unstartable_results(&self.paths[claimed..]));
        results
    }
}
