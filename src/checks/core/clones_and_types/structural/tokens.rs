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
        text.push_str("V:S");
        push_usize(text, self.scope);
        text.push(':');
        text.push(marker);
        push_usize(text, self.index);
    }
}

fn push_usize(text: &mut String, mut value: usize) {
    if value == 0 {
        text.push('0');
        return;
    }
    let mut buf = [0u8; 20];
    let mut start = buf.len();
    while value > 0 {
        start -= 1;
        buf[start] = b'0' + (value % 10) as u8;
        value /= 10;
    }
    if let Ok(digits) = std::str::from_utf8(&buf[start..]) {
        text.push_str(digits);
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

#[cfg(test)]
mod tests {
    use super::Slot;

    #[test]
    fn slot_write_into_formats_scope_marker_and_index() {
        for value in [0, 1, 9, 10, 42, 12345] {
            let mut param = String::new();
            Slot::new(value, value, true).write_into(&mut param);
            assert_eq!(param, format!("V:S{value}:p{value}"));

            let mut local = String::new();
            Slot::new(value, value + 1, false).write_into(&mut local);
            assert_eq!(local, format!("V:S{value}:v{}", value + 1));
        }
    }
}
