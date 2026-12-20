use std::hash::BuildHasher;

use rustc_hash::{FxBuildHasher, FxHashMap};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct StringArena {
    bytes: String,
    ends: Vec<u32>,
}

impl StringArena {
    pub(super) fn is_valid(&self) -> bool {
        let mut previous = 0usize;
        for &end in &self.ends {
            let end = end as usize;
            if end < previous || end > self.bytes.len() || !self.bytes.is_char_boundary(end) {
                return false;
            }
            previous = end;
        }
        true
    }

    #[inline]
    pub(super) fn value(&self, position: u32) -> Option<&str> {
        let index = position as usize;
        let end = *self.ends.get(index)? as usize;
        let start = index.checked_sub(1).map_or(0, |previous| self.ends[previous] as usize);
        self.bytes.get(start..end)
    }
}

#[derive(Default)]
pub(super) struct StringInterner {
    arena: StringArena,
    index: FxHashMap<u64, u32>,
    overflowed: bool,
}

impl StringInterner {
    pub(super) fn into_arena(self) -> Option<StringArena> {
        (!self.overflowed).then_some(self.arena)
    }

    pub(super) fn intern(&mut self, value: &str) -> u32 {
        let key = FxBuildHasher.hash_one(value);
        if let Some(&position) = self.index.get(&key)
            && self.arena.value(position) == Some(value)
        {
            return position;
        }
        let Ok(position) = u32::try_from(self.arena.ends.len()) else {
            self.overflowed = true;
            return u32::MAX;
        };
        self.arena.bytes.push_str(value);
        let Ok(end) = u32::try_from(self.arena.bytes.len()) else {
            self.overflowed = true;
            return u32::MAX;
        };
        self.arena.ends.push(end);
        self.index.entry(key).or_insert(position);
        position
    }
}
