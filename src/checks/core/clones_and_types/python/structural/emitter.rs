use std::borrow::Cow;
use std::num::NonZeroU16;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::reports::outcomes::CloneBlockRecord;

use super::super::super::python_dump::{
    dump_statements, dump_statements_into, parameter_names, signature_header, text_of,
};
use super::super::super::structural::{Binding, Scopes, Slot, Tokens, encode_record, sha256_hex, slot_for};
use super::qualify::{collect_statements, qualifies_complexity};
use super::scope::collect_scope_bindings;
use super::shapes::{PyShapeTable, python_shapes};

pub use super::names::{Symbols, python_symbols};

pub const MAX_DEPTH: usize = 2000;

pub struct Scope<'a> {
    bindings: FxHashMap<Cow<'a, str>, Binding>,
    assigned: FxHashMap<Cow<'a, str>, usize>,
    parent: Option<usize>,
}

pub struct PyEmitter<'a> {
    pub text: &'a str,
    pub symbols: Symbols,
    pub table: &'static PyShapeTable,
    pub scopes: Vec<Scope<'a>>,
    pub out: Tokens,
    pub str_buf: String,
    pub used: Vec<&'a str>,
    pub seen: FxHashSet<Slot>,
}

impl<'a> Scopes<'a> for PyEmitter<'a> {
    fn binding(&self, scope: usize, name: &'a str) -> Option<Binding> {
        self.scopes.get(scope)?.bindings.get(name).copied()
    }

    fn local_index(&mut self, scope: usize, name: &'a str) -> Option<usize> {
        let entry = self.scopes.get_mut(scope)?;
        if let Some(index) = entry.assigned.get(name) {
            return Some(*index);
        }
        let index = entry.assigned.len();
        entry.assigned.insert(Cow::Borrowed(name), index);
        Some(index)
    }

    fn parent(&self, scope: usize) -> Option<usize> {
        self.scopes.get(scope)?.parent
    }
}

impl<'a> PyEmitter<'a> {
    pub fn new(text: &'a str, symbols: Symbols) -> Self {
        Self {
            text,
            symbols,
            table: python_shapes(),
            scopes: Vec::new(),
            out: Tokens::default(),
            str_buf: String::new(),
            used: Vec::new(),
            seen: FxHashSet::default(),
        }
    }

    pub fn lookup(&mut self, scope: Option<usize>, name: &'a str) -> Option<Slot> {
        let slot = slot_for(self, scope, name)?;
        if self.seen.insert(slot) {
            self.used.push(name);
        }
        Some(slot)
    }

    pub fn bound(&mut self, scope: Option<usize>, name: &'a str) {
        match self.lookup(scope, name) {
            Some(slot) => self.out.slot(slot),
            None => self.out.pieces(&["F:", name]),
        }
    }

    pub fn emit_field(&mut self, node: Node<'_>, field: Option<NonZeroU16>, scope: Option<usize>, depth: usize) {
        if let Some(child) = self.table.child(node, field) {
            self.emit(child, scope, depth + 1);
        }
    }

    pub fn push_scope(
        &mut self,
        parameters: &[String],
        locals: FxHashSet<&'a str>,
        verbatim: FxHashSet<&'a str>,
        parent: Option<usize>,
    ) -> usize {
        let mut bindings: FxHashMap<Cow<'a, str>, Binding> =
            FxHashMap::with_capacity_and_hasher(locals.len() + verbatim.len() + parameters.len(), Default::default());
        for name in locals {
            if !is_parameter(parameters, name) {
                bindings.insert(Cow::Borrowed(name), Binding::Local);
            }
        }
        for (index, name) in parameters.iter().enumerate() {
            bindings.insert(Cow::Owned(name.clone()), Binding::Parameter(index));
        }
        for name in verbatim {
            if !is_parameter(parameters, name) {
                bindings.insert(Cow::Borrowed(name), Binding::Verbatim);
            }
        }
        let id = self.scopes.len();
        self.scopes.push(Scope {
            bindings,
            assigned: FxHashMap::default(),
            parent,
        });
        id
    }

    pub fn function_scope(&mut self, function: Node<'_>, statements: &[Node<'_>], parent: Option<usize>) -> usize {
        let parameters = parameter_names(self.text, function);
        let (locals, verbatim) = collect_scope_bindings(self.text, statements);
        self.push_scope(&parameters, locals, verbatim, parent)
    }

    fn begin_body(&mut self, definition: Node<'_>, statements: &[Node<'_>]) -> usize {
        self.scopes.clear();
        self.out.reset();
        self.used.clear();
        self.seen.clear();
        self.out.push(&signature_header(definition));
        self.function_scope(definition, statements, None)
    }

    pub fn record<'d>(
        &mut self,
        definition: Node<'d>,
        wrapper: Option<Node<'d>>,
        statements: &mut Vec<Node<'d>>,
    ) -> Option<CloneBlockRecord> {
        if super::super::exempt_decorator(self.text, wrapper) {
            return None;
        }
        statements.clear();
        collect_statements(self.text, definition, statements, self.symbols);
        if !qualifies_complexity(statements) {
            return None;
        }
        let name = text_of(self.text, self.table.child(definition, self.table.fields.name)?);
        let scope = self.begin_body(definition, statements);
        for statement in statements.iter() {
            self.emit(*statement, Some(scope), 0);
        }
        let exact = dump_statements(self.text, statements);
        Some(encode_record(
            definition.start_position().row + 1,
            &self.out.hash(),
            &sha256_hex(exact.as_bytes()),
            name,
            &self.used,
        ))
    }

    pub fn record_prepared(
        &mut self,
        definition: Node<'_>,
        name: &str,
        line: usize,
        statements: &[Node<'_>],
        exact_hash: Option<&str>,
        dump_buf: &mut String,
    ) -> CloneBlockRecord {
        let scope = self.begin_body(definition, statements);
        for statement in statements {
            self.emit(*statement, Some(scope), 0);
        }
        let owned_exact;
        let exact = match exact_hash {
            Some(hash) => hash,
            None => {
                dump_buf.clear();
                dump_statements_into(self.text, statements, dump_buf);
                owned_exact = sha256_hex(dump_buf.as_bytes());
                &owned_exact
            }
        };
        encode_record(line, &self.out.hash(), exact, name, &self.used)
    }
}

fn is_parameter(parameters: &[String], name: &str) -> bool {
    parameters.iter().any(|parameter| parameter == name)
}
