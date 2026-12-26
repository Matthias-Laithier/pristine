use rustc_hash::{FxHashMap, FxHashSet};

use super::super::super::structural::{Binding, Scopes};
use super::ScriptEmitter;

pub(super) struct ScriptScopeData<'a> {
    pub(super) params: FxHashMap<&'a str, usize>,
    pub(super) locals_pool: FxHashSet<&'a str>,
    pub(super) parent: Option<usize>,
    pub(super) assigned: FxHashMap<&'a str, usize>,
}

impl<'a> Scopes<'a> for ScriptEmitter<'a> {
    fn binding(&self, scope: usize, name: &'a str) -> Option<Binding> {
        let data = self.scopes.get(scope)?;
        if let Some(index) = data.params.get(name) {
            return Some(Binding::Parameter(*index));
        }
        data.locals_pool.contains(name).then_some(Binding::Local)
    }

    fn local_index(&mut self, scope: usize, name: &'a str) -> Option<usize> {
        let entry = self.scopes.get_mut(scope)?;
        if let Some(index) = entry.assigned.get(name) {
            return Some(*index);
        }
        let index = entry.assigned.len();
        entry.assigned.insert(name, index);
        Some(index)
    }

    fn parent(&self, scope: usize) -> Option<usize> {
        self.scopes.get(scope)?.parent
    }
}

impl<'a> ScriptEmitter<'a> {
    pub(in super::super) fn enter_body(
        &mut self,
        function: tree_sitter::Node<'_>,
        body: tree_sitter::Node<'_>,
        fused: bool,
    ) -> usize {
        let (param_names, header) = super::super::patterns::extract_params(self.text, function, self.table);
        if fused {
            self.reset_fused(&header);
        } else {
            self.reset(&header);
        }
        let params: FxHashMap<&str, usize> = param_names
            .iter()
            .enumerate()
            .map(|(index, name)| (*name, index))
            .collect();
        let locals_pool = super::super::patterns::collect_function_locals(self.text, body, self.table)
            .into_iter()
            .filter(|name| !params.contains_key(name))
            .collect();
        self.push_scope(params, locals_pool, None)
    }
}
