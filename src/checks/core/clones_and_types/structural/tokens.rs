use std::fmt::Write as _;

use sha2::{Digest, Sha256};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Slot {
    scope: usize,
    index: usize,
    parameter: bool,
}

impl Slot {
    pub fn new(scope: usize, index: usize, parameter: bool) -> Self {
        Self {
            scope,
            index,
            parameter,
        }
    }

    pub fn write_into(self, text: &mut String) {
        let marker = if self.parameter { 'p' } else { 'v' };
        let _ = write!(text, "V:S{}:{}{}", self.scope, marker, self.index);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Binding {
    Parameter(usize),
    Local,
    Verbatim,
}

pub trait Scopes<'a> {
    fn binding(&self, scope: usize, name: &'a str) -> Option<Binding>;
    fn local_index(&mut self, scope: usize, name: &'a str) -> Option<usize>;
    fn parent(&self, scope: usize) -> Option<usize>;
}

pub fn slot_for<'a>(scopes: &mut impl Scopes<'a>, scope: Option<usize>, name: &'a str) -> Option<Slot> {
    let mut current = scope;
    while let Some(id) = current {
        match scopes.binding(id, name) {
            Some(Binding::Verbatim) => return None,
            Some(Binding::Parameter(index)) => return Some(Slot::new(id, index, true)),
            Some(Binding::Local) => return local_slot(scopes, id, name),
            None => current = scopes.parent(id),
        }
    }
    None
}

fn local_slot<'a>(scopes: &mut impl Scopes<'a>, scope: usize, name: &'a str) -> Option<Slot> {
    let index = scopes.local_index(scope, name)?;
    Some(Slot::new(scope, index, false))
}

#[derive(Default)]
pub struct Tokens {
    text: String,
    parts: usize,
}

impl Tokens {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            text: String::with_capacity(capacity),
            parts: 0,
        }
    }

    pub fn reset(&mut self) {
        self.text.clear();
        self.parts = 0;
    }

    fn start(&mut self) {
        if self.parts > 0 {
            self.text.push('\0');
        }
        self.parts += 1;
    }

    pub fn push(&mut self, token: &str) {
        self.start();
        self.text.push_str(token);
    }

    pub fn pieces(&mut self, pieces: &[&str]) {
        self.start();
        for piece in pieces {
            self.text.push_str(piece);
        }
    }

    pub fn slot(&mut self, slot: Slot) {
        self.start();
        slot.write_into(&mut self.text);
    }

    pub fn mark(&self) -> (usize, usize) {
        (self.text.len(), self.parts)
    }

    pub fn rollback(&mut self, mark: (usize, usize)) {
        self.text.truncate(mark.0);
        self.parts = mark.1;
    }

    pub fn hash(&self) -> String {
        sha256_hex(self.text.as_bytes())
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_digest(&Sha256::digest(bytes))
}

pub fn hex_digest(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    out
}
