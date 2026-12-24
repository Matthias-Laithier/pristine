#[derive(Clone, Copy)]
pub(super) struct CallHints {
    pub(super) storage: bool,
    pub(super) listener: bool,
    pub(super) hash: bool,
    pub(super) algorithms: bool,
}

impl CallHints {
    pub(super) fn from_text(text: &str) -> Self {
        Self {
            storage: text.contains("Storage.setItem"),
            listener: text.contains("addEventListener"),
            hash: text.contains("createHash"),
            algorithms: text.contains("algorithms"),
        }
    }

    pub(super) fn any(&self) -> bool {
        self.storage || self.listener || self.hash || self.algorithms
    }
}
