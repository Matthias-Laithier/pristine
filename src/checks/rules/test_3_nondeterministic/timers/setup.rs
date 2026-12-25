use super::{HOOKS, SUITES, needs_setup};
use super::{direct_setup, real_timers_before, scan_state};
use crate::checks::testing::suite_a::script_scopes::{ScriptResolution, callback, framework_call};
use crate::syntax::ParsedFile;
use crate::syntax::python_scopes::ancestors;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;
pub(super) struct TimerProbe<'a> {
    enabled: bool,
    hooks: Vec<(Node<'a>, Node<'a>)>,
    suites: FxHashMap<usize, Node<'a>>,
    states: FxHashMap<(usize, bool), (bool, bool)>,
    settled: FxHashMap<(usize, bool), bool>,
}
impl<'a> TimerProbe<'a> {
    pub(super) fn new(
        parsed: &'a ParsedFile,
        candidates: &[(Node<'a>, &'static str)],
        hook_calls: &[Node<'a>],
        resolution: &mut ScriptResolution,
    ) -> Self {
        let enabled = needs_setup(parsed, candidates);
        let mut probe = Self {
            enabled,
            hooks: Vec::new(),
            suites: FxHashMap::default(),
            states: FxHashMap::default(),
            settled: FxHashMap::default(),
        };
        if enabled {
            probe.collect_hooks(parsed, hook_calls, resolution);
        }
        probe
    }
    fn collect_hooks(&mut self, parsed: &'a ParsedFile, hook_calls: &[Node<'a>], resolution: &mut ScriptResolution) {
        for &call in hook_calls {
            let Some(body) = callback(call) else {
                continue;
            };
            if !framework_call(parsed, resolution, call, HOOKS) {
                continue;
            }
            let suite = Self::suite(parsed, resolution, call);
            let owner = callback(suite).unwrap_or(suite);
            if direct_setup(parsed, call, owner) {
                self.hooks.push((suite, body));
            }
        }
    }
    fn suite(parsed: &ParsedFile, resolution: &mut ScriptResolution, node: Node<'a>) -> Node<'a> {
        ancestors(node)
            .into_iter()
            .find(|holder| is_suite(parsed, resolution, *holder))
            .unwrap_or(node)
    }
    fn state(
        &mut self,
        parsed: &ParsedFile,
        resolution: &mut ScriptResolution,
        body: Node<'a>,
        clock: bool,
    ) -> (bool, bool) {
        let key = (body.id(), clock);
        if let Some(found) = self.states.get(&key) {
            return *found;
        }
        let value = (
            scan_state(parsed, resolution, body, None, clock),
            real_timers_before(parsed, resolution, body, None),
        );
        self.states.insert(key, value);
        value
    }
    pub(super) fn settles(
        &mut self,
        parsed: &ParsedFile,
        resolution: &mut ScriptResolution,
        call: Node<'a>,
        test: Node<'a>,
        clock: bool,
    ) -> bool {
        if !self.enabled {
            return false;
        }
        let key = (test.id(), clock);
        let hooks = match self.settled.get(&key) {
            Some(found) => *found,
            None => {
                let found = self.hooks_fake(parsed, resolution, test, clock);
                self.settled.insert(key, found);
                found
            }
        };
        let restored = real_timers_before(parsed, resolution, test, Some(call.start_byte()));
        scan_state(parsed, resolution, test, Some(call.start_byte()), clock) || (hooks && !restored)
    }
    fn hook_owners(
        &mut self,
        parsed: &ParsedFile,
        resolution: &mut ScriptResolution,
        test: Node<'a>,
    ) -> FxHashSet<usize> {
        let mut owners: FxHashSet<usize> = FxHashSet::default();
        let suite = if let Some(found) = self.suites.get(&test.id()) {
            *found
        } else {
            let found = Self::suite(parsed, resolution, test);
            self.suites.insert(test.id(), found);
            found
        };
        owners.insert(suite.id());
        owners.extend(
            ancestors(test)
                .into_iter()
                .filter(|holder| is_suite(parsed, resolution, *holder))
                .map(|holder| holder.id()),
        );
        owners
    }
    fn hooks_fake(
        &mut self,
        parsed: &ParsedFile,
        resolution: &mut ScriptResolution,
        test: Node<'a>,
        clock: bool,
    ) -> bool {
        let owners = self.hook_owners(parsed, resolution, test);
        let bodies: Vec<Node<'a>> = self
            .hooks
            .iter()
            .filter(|(suite, _)| owners.contains(&suite.id()))
            .map(|(_, body)| *body)
            .collect();
        if bodies.is_empty() {
            return false;
        }
        let (fake, real) = bodies.into_iter().fold((false, false), |(fake, real), body| {
            let (new_fake, new_real) = self.state(parsed, resolution, body, clock);
            (fake || new_fake, real || new_real)
        });
        fake && !real
    }
}
fn is_suite(parsed: &ParsedFile, resolution: &mut ScriptResolution, holder: Node<'_>) -> bool {
    parsed.kind_of(holder) == "program"
        || (parsed.kind_of(holder) == "call_expression" && framework_call(parsed, resolution, holder, SUITES))
}
